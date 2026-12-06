//! End-to-end tests of `withings sync`: the built binary against wiremock,
//! with the clock pinned by `WITHINGS_NOW` (today is 2026-12-06 in Tokyo
//! unless a test says otherwise) and the output in a tempdir.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

const LOCK: &str = ".withings-sync.lock";
const TOKYO_OFFSET: i64 = 9 * 3600;
const HALF_DAY: i64 = 12 * 3600;
const DAY: i64 = 24 * 3600;

struct Setup {
    server: MockServer,
    sandbox: Sandbox,
    _out_root: tempfile::TempDir,
    out: PathBuf,
}

impl Setup {
    async fn new() -> Self {
        Self::at(NOW).await
    }

    /// With "now" at `now` instead of [`NOW`].
    async fn at(now: &str) -> Self {
        let server = MockServer::start().await;
        let sandbox = Sandbox::new(&server.uri())
            .with_app()
            .env("WITHINGS_NOW", now);
        sandbox.store_valid_tokens();
        let out_root = tempfile::tempdir().unwrap();
        let out = out_root.path().join("withings");
        Self {
            server,
            sandbox,
            _out_root: out_root,
            out,
        }
    }

    fn sync(&self, extra: &[&str]) -> Output {
        let mut args = vec!["sync", "--out", self.out.to_str().unwrap()];
        args.extend_from_slice(extra);
        let output = self.sandbox.run(&args);
        assert_eq!(output.stdout, "", "sync printed on stdout: {output:#?}");
        output
    }

    /// The stdout of a data command, which must succeed.
    fn command(&self, args: &[&str]) -> String {
        let output = self.sandbox.run(args);
        output.assert_success();
        assert_eq!(output.stderr, "", "{output:#?}");
        output.stdout
    }

    fn file(&self, relative: &str) -> PathBuf {
        self.out.join(relative)
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.file(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.file(relative)).unwrap()
    }

    /// Every file under the output directory but the lock, by relative path.
    fn snapshot(&self) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        if self.out.exists() {
            collect(&self.out, &self.out, &mut files);
        }
        files.remove(LOCK);
        files
    }

    /// The forms of the requests to `service` with `action`, in order.
    async fn forms(&self, service: &str, action: &str) -> Vec<Vec<(String, String)>> {
        received_forms(&self.server)
            .await
            .into_iter()
            .filter(|(path, form)| {
                path == &format!("/{service}") && form.first().is_some_and(|(_, a)| a == action)
            })
            .map(|(_, form)| form)
            .collect()
    }

    async fn request_count(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }

    async fn mount(&self, service: &str, form: Vec<(String, String)>, body: Value) {
        Mock::given(method("POST"))
            .and(path(format!("/{service}")))
            .and(bearer(STORED_ACCESS))
            .and(FormIs(form))
            .respond_with(ok(body))
            .mount(&self.server)
            .await;
    }

    /// Answers every request not mounted otherwise with no data: an empty
    /// day for `v2/sleep get` and `getintradayactivity`, an empty page for
    /// `getactivity` and `getworkouts`. `measure` is never answered here.
    async fn mount_empty_fallback(&self) {
        for (service, action, body) in [
            ("v2/sleep", "get", json!({"series": []})),
            ("v2/measure", "getintradayactivity", json!({"series": []})),
            (
                "v2/measure",
                "getactivity",
                json!({"activities": [], "more": false, "offset": 0}),
            ),
            (
                "v2/measure",
                "getworkouts",
                json!({"series": [], "more": false, "offset": 0}),
            ),
        ] {
            Mock::given(method("POST"))
                .and(path(format!("/{service}")))
                .and(form_has("action", action))
                .respond_with(ok(body))
                .with_priority(u8::MAX)
                .mount(&self.server)
                .await;
        }
    }
}

fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            files.insert(relative, fs::read_to_string(&path).unwrap());
        }
    }
}

/// The file's inode, which changes when a file is replaced by a rename.
fn inode(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        fs::metadata(path).unwrap().ino()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        0
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// 00:00 of `day` in Tokyo, as Unix seconds.
fn midnight(day: &str) -> i64 {
    let day: Date = day.parse().unwrap();
    day.to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .timestamp()
        .as_second()
        - TOKYO_OFFSET
}

/// The form of `v2/sleep get` for a sleep day: noon before to noon.
fn sleep_form(day: &str) -> Vec<(String, String)> {
    let start = midnight(day) - HALF_DAY;
    pairs(&[
        ("action", "get"),
        ("startdate", &start.to_string()),
        ("enddate", &(start + DAY - 1).to_string()),
    ])
}

/// The form of `getintradayactivity` for a calendar day.
fn intraday_form(day: &str) -> Vec<(String, String)> {
    let start = midnight(day);
    pairs(&[
        ("action", "getintradayactivity"),
        ("startdate", &start.to_string()),
        ("enddate", &(start + DAY - 1).to_string()),
    ])
}

fn ymd_form(action: &str, start: &str, end: &str) -> Vec<(String, String)> {
    pairs(&[
        ("action", action),
        ("startdateymd", start),
        ("enddateymd", end),
    ])
}

const MEASURE_FORM: [(&str, &str); 1] = [("action", "getmeas")];

// ---- Golden inputs ----

struct Golden {
    bodies: Vec<Value>,
    /// `(service, form)` of each request the old CLI sent.
    requests: Vec<(String, Vec<(String, String)>)>,
    jsonl: String,
}

fn golden(name: &str) -> Golden {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    let read = |file: &str| fs::read_to_string(dir.join(file)).unwrap();
    let input: Value = serde_json::from_str(&read("input.json")).unwrap();
    let requests: Value = serde_json::from_str(&read("requests.json")).unwrap();
    let requests = requests
        .as_array()
        .unwrap()
        .iter()
        .map(|request| {
            let form = request["form"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    (
                        pair[0].as_str().unwrap().to_owned(),
                        pair[1].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            (request["service"].as_str().unwrap().to_owned(), form)
        })
        .collect();
    Golden {
        bodies: input["bodies"].as_array().unwrap().clone(),
        requests,
        jsonl: read("jsonl.out"),
    }
}

/// The golden's forms without `data_fields`, which `sync` never sends (the
/// `withings-pull` script did not either); the bodies, and so the output,
/// do not depend on it.
fn without_data_fields(form: &[(String, String)]) -> Vec<(String, String)> {
    form.iter()
        .filter(|(key, _)| key != "data_fields")
        .cloned()
        .collect()
}

// ---- Byte identity with the commands ----

/// `measurements.jsonl` is the stdout of `measure --all --category all -f
/// jsonl` (the old CLI's golden output), from the same requests.
#[tokio::test]
async fn the_measurements_file_is_what_measure_all_prints() {
    let setup = Setup::new().await;
    let golden = golden("measure-all");
    for ((service, form), body) in golden.requests.iter().zip(&golden.bodies) {
        setup.mount(service, form.clone(), body.clone()).await;
    }

    let output = setup.sync(&["--only", "measurements"]);

    output.assert_success();
    assert_eq!(setup.read("measurements.jsonl"), golden.jsonl);
    let synced = received_forms(&setup.server).await;
    setup.server.reset().await;
    for ((service, form), body) in golden.requests.iter().zip(&golden.bodies) {
        setup.mount(service, form.clone(), body.clone()).await;
    }
    let printed = setup.command(&["measure", "--all", "--category", "all", "-f", "jsonl"]);
    assert_eq!(setup.read("measurements.jsonl"), printed);
    assert_eq!(received_forms(&setup.server).await, synced);
    assert_eq!(
        synced
            .iter()
            .map(|(path, form)| (path.trim_start_matches('/').to_owned(), form.clone()))
            .collect::<Vec<_>>(),
        golden.requests
    );
}

/// `sleep/D.jsonl` is the stdout of `sleep-detail --since D --until D -f
/// jsonl`, for the old CLI's one-day golden and for each day of its
/// two-day golden (a segment returned for both days is in both files, as
/// the command prints it for each day).
#[tokio::test]
async fn a_sleep_day_file_is_what_sleep_detail_prints_for_that_day() {
    let setup = Setup::at("2026-11-18T03:00:00Z").await;
    let one_day = golden("sleep-detail-one-day");
    let two_days = golden("sleep-detail");
    // 2026-11-17 from the one-day golden, 2026-11-18 from the two-day one.
    setup
        .mount(
            "v2/sleep",
            one_day.requests[0].1.clone(),
            one_day.bodies[0].clone(),
        )
        .await;
    setup
        .mount(
            "v2/sleep",
            without_data_fields(&two_days.requests[1].1),
            two_days.bodies[1].clone(),
        )
        .await;

    let output = setup.sync(&["--only", "sleep", "--days", "2"]);

    output.assert_success();
    assert_eq!(setup.read("sleep/2026-11-17.jsonl"), one_day.jsonl);
    let synced = setup.forms("v2/sleep", "get").await;
    assert_eq!(
        synced,
        [one_day.requests[0].1.clone(), sleep_form("2026-11-18")]
    );
    for (index, day) in ["2026-11-17", "2026-11-18"].into_iter().enumerate() {
        setup.server.reset().await;
        setup
            .mount(
                "v2/sleep",
                one_day.requests[0].1.clone(),
                one_day.bodies[0].clone(),
            )
            .await;
        setup
            .mount(
                "v2/sleep",
                without_data_fields(&two_days.requests[1].1),
                two_days.bodies[1].clone(),
            )
            .await;
        let printed = setup.command(&[
            "sleep-detail",
            "--since",
            day,
            "--until",
            day,
            "-f",
            "jsonl",
        ]);
        assert!(!printed.is_empty());
        assert_eq!(setup.read(&format!("sleep/{day}.jsonl")), printed, "{day}");
        assert_eq!(
            setup.forms("v2/sleep", "get").await,
            [synced[index].clone()]
        );
    }
}

/// `intraday/D.jsonl` is the stdout of `intraday --since D --until D -f
/// jsonl`; the golden's empty middle day writes no file, and the day files
/// together are the golden's three-day output.
#[tokio::test]
async fn an_intraday_day_file_is_what_intraday_prints_for_that_day() {
    let setup = Setup::at("2026-11-19T03:00:00Z").await;
    let three_days = golden("intraday");
    let mount = || async {
        for ((service, form), body) in three_days.requests.iter().zip(&three_days.bodies) {
            setup.mount(service, form.clone(), body.clone()).await;
        }
    };
    mount().await;

    let output = setup.sync(&["--only", "intraday"]);

    output.assert_success();
    assert!(
        output
            .stderr
            .contains("intraday: 3 days fetched, 2 written, 0 unchanged, 1 without data"),
        "{output:#?}"
    );
    let synced = setup.forms("v2/measure", "getintradayactivity").await;
    let golden_forms: Vec<_> = three_days.requests.iter().map(|(_, f)| f.clone()).collect();
    assert_eq!(synced, golden_forms);
    assert!(!setup.file("intraday/2026-11-18.jsonl").exists());
    assert_eq!(
        setup.read("intraday/2026-11-17.jsonl") + &setup.read("intraday/2026-11-19.jsonl"),
        three_days.jsonl
    );
    for (index, day) in ["2026-11-17", "2026-11-19"].into_iter().enumerate() {
        setup.server.reset().await;
        mount().await;
        let printed = setup.command(&["intraday", "--since", day, "--until", day, "-f", "jsonl"]);
        assert_eq!(
            setup.read(&format!("intraday/{day}.jsonl")),
            printed,
            "{day}"
        );
        assert_eq!(
            setup.forms("v2/measure", "getintradayactivity").await,
            [synced[index * 2].clone()]
        );
    }
}

#[tokio::test]
async fn the_intraday_one_day_golden_is_stored_unchanged() {
    let setup = Setup::at("2026-11-17T03:00:00Z").await;
    let golden = golden("intraday-one-day");
    setup
        .mount(
            "v2/measure",
            without_data_fields(&golden.requests[0].1),
            golden.bodies[0].clone(),
        )
        .await;

    setup
        .sync(&["--only", "intraday", "--days", "1"])
        .assert_success();

    assert_eq!(setup.read("intraday/2026-11-17.jsonl"), golden.jsonl);
}

// ---- A whole account ----

fn measure_body() -> Value {
    json!({
        "updatetime": 1796500000,
        "timezone": "Asia/Tokyo",
        "measuregrps": [
            {"grpid": 9002, "attrib": 0, "date": 1796500000, "category": 1,
             "measures": [{"value": 68450, "type": 1, "unit": -3}, {"value": 1850, "type": 6, "unit": -2}]},
            {"grpid": 9001, "attrib": 0, "date": 1796400000, "category": 1,
             "measures": [{"value": 6900, "type": 1, "unit": -2}]}
        ],
        "more": 0,
        "offset": 0
    })
}

fn sleep_body() -> Value {
    json!({"series": [
        {"startdate": 1796410000, "state": 1, "enddate": 1796411000, "model": "HealthKit step Apple Watch tracker", "model_id": 1058, "hash_deviceid": null},
        {"startdate": 1796405000, "enddate": 1796410000, "state": 2, "model": "HealthKit step Apple Watch tracker", "model_id": 1058}
    ], "model": 32})
}

fn intraday_body() -> Value {
    json!({"series": {
        "1796482860": {"heart_rate": 63, "model": "HealthKit other step tracker", "model_id": 1059, "deviceid": null},
        "1796482800": {"steps": 12, "distance": 9.5, "calories": 0.61, "duration": 60, "model": "HealthKit other step tracker", "model_id": 1059}
    }})
}

fn activity_item(day: &str, steps: i64) -> Value {
    json!({
        "steps": steps, "distance": 4321.5, "calories": 250.25, "totalcalories": 2100.0,
        "deviceid": "fake0device0id", "hash_deviceid": "fake0device0id", "timezone": "Asia/Tokyo",
        "date": day, "modified": 1796300000, "brand": 18, "modelid": 93, "model": "ScanWatch",
        "is_tracker": true
    })
}

fn workout_item(id: i64, day: &str, start: i64) -> Value {
    json!({
        "id": id, "category": 1, "timezone": "Asia/Tokyo", "model": 1058, "attrib": 7,
        "startdate": start, "enddate": start + 3600, "date": day, "deviceid": null,
        "data": {"calories": 500, "hr_average": 120, "steps": 4000, "distance": 2800.5},
        "modified": start + 3700
    })
}

fn line(value: &Value) -> String {
    format!("{}\n", serde_json::to_string(value).unwrap())
}

fn activity_page(items: Vec<Value>) -> Value {
    json!({"activities": items, "more": false, "offset": 0})
}

fn workout_page(items: Vec<Value>) -> Value {
    json!({"series": items, "more": false, "offset": 0})
}

/// Data on 2026-12-05 for sleep and 2026-12-06 for intraday; activity and
/// workouts answer whatever days are asked.
async fn mount_account(setup: &Setup) {
    setup
        .mount("measure", pairs(&MEASURE_FORM), measure_body())
        .await;
    setup
        .mount("v2/sleep", sleep_form("2026-12-05"), sleep_body())
        .await;
    setup
        .mount("v2/measure", intraday_form("2026-12-06"), intraday_body())
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(form_has("action", "getactivity"))
        .respond_with(ok(activity_page(vec![
            activity_item("2026-12-04", 6200),
            activity_item("2026-12-05", 8000),
        ])))
        .mount(&setup.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(form_has("action", "getworkouts"))
        .respond_with(ok(workout_page(vec![
            workout_item(7002, "2026-12-05", 1796450000),
            workout_item(7001, "2026-12-03", 1796280000),
        ])))
        .mount(&setup.server)
        .await;
    setup.mount_empty_fallback().await;
}

#[tokio::test]
async fn a_first_sync_writes_every_part() {
    let setup = Setup::new().await;
    mount_account(&setup).await;

    let output = setup.sync(&["--since", "2026-12-01"]);

    output.assert_success();
    let dir = setup.out.display();
    assert_eq!(
        output.stderr,
        format!(
            "withings: measurements: 2 groups, file written\n\
             withings: sleep: 6 days fetched, 1 written, 0 unchanged, 5 without data\n\
             withings: intraday: 6 days fetched, 1 written, 0 unchanged, 5 without data\n\
             withings: activity: 2 fetched, 2 new, 0 updated, 0 removed, 2 total\n\
             withings: workouts: 2 fetched, 2 new, 0 updated, 2 total\n\
             withings: synced 5 parts into {dir}\n"
        )
    );
    let files: Vec<String> = setup.snapshot().into_keys().collect();
    assert_eq!(
        files,
        [
            "activity.jsonl",
            "intraday/2026-12-06.jsonl",
            "measurements.jsonl",
            "sleep/2026-12-05.jsonl",
            "workouts.jsonl"
        ]
    );
    // Items exactly as received, keys in Withings' order, sorted by date.
    assert_eq!(
        setup.read("activity.jsonl"),
        line(&activity_item("2026-12-04", 6200)) + &line(&activity_item("2026-12-05", 8000))
    );
    assert!(
        setup
            .read("activity.jsonl")
            .starts_with("{\"steps\":6200,\"distance\":4321.5,")
    );
    assert_eq!(
        setup.read("workouts.jsonl"),
        line(&workout_item(7001, "2026-12-03", 1796280000))
            + &line(&workout_item(7002, "2026-12-05", 1796450000))
    );
    // --since reaches back for sleep and intraday too: one request per day.
    let days = [
        "2026-12-01",
        "2026-12-02",
        "2026-12-03",
        "2026-12-04",
        "2026-12-05",
        "2026-12-06",
    ];
    assert_eq!(
        setup.forms("v2/sleep", "get").await,
        days.map(sleep_form).to_vec()
    );
    assert_eq!(
        setup.forms("v2/measure", "getintradayactivity").await,
        days.map(intraday_form).to_vec()
    );
    assert_eq!(
        setup.forms("v2/measure", "getactivity").await,
        [ymd_form("getactivity", "2026-12-01", "2026-12-06")]
    );
    assert_eq!(
        setup.forms("v2/measure", "getworkouts").await,
        [ymd_form("getworkouts", "2026-12-01", "2026-12-06")]
    );
    assert_eq!(
        setup.forms("measure", "getmeas").await,
        [pairs(&MEASURE_FORM)]
    );
    // The other files are what the commands print.
    assert_eq!(
        setup.read("measurements.jsonl"),
        setup.command(&["measure", "--all", "--category", "all"])
    );
    assert_eq!(
        setup.read("sleep/2026-12-05.jsonl"),
        setup.command(&[
            "sleep-detail",
            "--since",
            "2026-12-05",
            "--until",
            "2026-12-05"
        ])
    );
    assert_eq!(
        setup.read("intraday/2026-12-06.jsonl"),
        setup.command(&["intraday", "--since", "2026-12-06", "--until", "2026-12-06"])
    );
}

#[tokio::test]
async fn new_files_and_directories_are_private() {
    let setup = Setup::new().await;
    mount_account(&setup).await;

    setup.sync(&["--since", "2026-12-01"]).assert_success();

    assert_eq!(file_mode(&setup.out), 0o700);
    assert_eq!(file_mode(&setup.file("sleep")), 0o700);
    assert_eq!(file_mode(&setup.file("intraday")), 0o700);
    for file in setup.snapshot().keys() {
        assert_eq!(file_mode(&setup.file(file)), 0o600, "{file}");
    }
    assert_eq!(file_mode(&setup.file(LOCK)), 0o600);
}

/// The directory `withings-pull` filled is 0775 with 0664 files and read by
/// another program. Its directories keep their mode; a file left unchanged
/// keeps its mode too; a replaced or new file is 0600.
#[cfg(unix)]
#[tokio::test]
async fn an_existing_directory_keeps_its_mode() {
    let setup = Setup::new().await;
    mount_account(&setup).await;
    setup.sync(&["--since", "2026-12-01"]).assert_success();
    for dir in [
        setup.out.clone(),
        setup.file("sleep"),
        setup.file("intraday"),
    ] {
        set_mode(&dir, 0o775);
    }
    for file in setup.snapshot().keys() {
        set_mode(&setup.file(file), 0o664);
    }
    setup.write("measurements.jsonl", "{\"old\":true}\n");
    set_mode(&setup.file("measurements.jsonl"), 0o664);
    fs::remove_file(setup.file("intraday/2026-12-06.jsonl")).unwrap();

    setup.sync(&[]).assert_success();

    for dir in [
        setup.out.clone(),
        setup.file("sleep"),
        setup.file("intraday"),
    ] {
        assert_eq!(file_mode(&dir), 0o775, "{}", dir.display());
    }
    for unchanged in ["sleep/2026-12-05.jsonl", "activity.jsonl", "workouts.jsonl"] {
        assert_eq!(file_mode(&setup.file(unchanged)), 0o664, "{unchanged}");
    }
    assert_eq!(file_mode(&setup.file("measurements.jsonl")), 0o600);
    assert_eq!(file_mode(&setup.file("intraday/2026-12-06.jsonl")), 0o600);
}

#[tokio::test]
async fn a_second_run_requests_only_the_overlap_and_rewrites_nothing() {
    let setup = Setup::new().await;
    mount_account(&setup).await;
    setup.sync(&["--since", "2026-11-01"]).assert_success();
    let before = setup.snapshot();
    let inodes_before: Vec<u64> = before.keys().map(|f| inode(&setup.file(f))).collect();
    setup.server.reset().await;
    mount_account(&setup).await;

    let output = setup.sync(&[]);

    output.assert_success();
    assert_eq!(setup.snapshot(), before);
    // Not even rewritten with the same bytes: a rewrite is a rename, which
    // gives the path a new inode.
    let inodes_after: Vec<u64> = before.keys().map(|f| inode(&setup.file(f))).collect();
    assert_eq!(inodes_after, inodes_before);
    for expected in [
        "measurements: 2 groups, file unchanged",
        "sleep: 3 days fetched, 0 written, 1 unchanged, 2 without data",
        "intraday: 3 days fetched, 0 written, 1 unchanged, 2 without data",
        "activity: 2 fetched, 0 new, 0 updated, 0 removed, 2 total",
        "workouts: 2 fetched, 0 new, 0 updated, 2 total",
    ] {
        assert!(output.stderr.contains(expected), "{expected}: {output:#?}");
    }
    // The last 3 days for sleep and intraday; 7 days before the newest
    // stored date (2026-12-05) for activity and workouts.
    let days = ["2026-12-04", "2026-12-05", "2026-12-06"];
    assert_eq!(
        setup.forms("v2/sleep", "get").await,
        days.map(sleep_form).to_vec()
    );
    assert_eq!(
        setup.forms("v2/measure", "getintradayactivity").await,
        days.map(intraday_form).to_vec()
    );
    assert_eq!(
        setup.forms("v2/measure", "getactivity").await,
        [ymd_form("getactivity", "2026-11-28", "2026-12-06")]
    );
    assert_eq!(
        setup.forms("v2/measure", "getworkouts").await,
        [ymd_form("getworkouts", "2026-11-28", "2026-12-06")]
    );
}

#[tokio::test]
async fn since_on_a_later_run_backfills_but_never_starts_later() {
    let setup = Setup::new().await;
    mount_account(&setup).await;
    setup.sync(&["--since", "2026-12-01"]).assert_success();
    setup.server.reset().await;
    mount_account(&setup).await;

    setup
        .sync(&["--only", "sleep,activity", "--since", "2026-11-20"])
        .assert_success();
    setup
        .sync(&["--only", "sleep,activity", "--since", "2026-12-06"])
        .assert_success();

    let sleep = setup.forms("v2/sleep", "get").await;
    assert_eq!(sleep.len(), 17 + 3);
    assert_eq!(sleep[0], sleep_form("2026-11-20"));
    assert_eq!(sleep[17], sleep_form("2026-12-04"));
    assert_eq!(
        setup.forms("v2/measure", "getactivity").await,
        [
            ymd_form("getactivity", "2026-11-20", "2026-12-06"),
            ymd_form("getactivity", "2026-11-28", "2026-12-06"),
        ]
    );
    assert!(setup.forms("measure", "getmeas").await.is_empty());
}

#[tokio::test]
async fn only_and_days_choose_the_parts_and_the_days() {
    let setup = Setup::new().await;
    mount_account(&setup).await;

    let output = setup.sync(&["--only", "intraday,sleep", "--days", "1"]);

    output.assert_success();
    assert!(
        output
            .stderr
            .ends_with(&format!("synced 2 parts into {}\n", setup.out.display()))
    );
    assert_eq!(
        setup.forms("v2/sleep", "get").await,
        [sleep_form("2026-12-06")]
    );
    assert_eq!(
        setup.forms("v2/measure", "getintradayactivity").await,
        [intraday_form("2026-12-06")]
    );
    assert_eq!(setup.request_count().await, 2);
    assert_eq!(
        setup.snapshot().into_keys().collect::<Vec<_>>(),
        ["intraday/2026-12-06.jsonl"]
    );
}

#[tokio::test]
async fn an_interrupted_backfill_keeps_the_days_it_finished() {
    let setup = Setup::new().await;
    setup
        .mount("v2/sleep", sleep_form("2026-12-03"), sleep_body())
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/sleep"))
        .and(FormIs(sleep_form("2026-12-04")))
        .respond_with(failed(503, "Invalid params"))
        .mount(&setup.server)
        .await;
    setup.mount_empty_fallback().await;

    let output = setup.sync(&["--only", "sleep,intraday", "--since", "2026-12-03"]);

    output.assert_failure(1, "1 of 2 parts failed (sleep)");
    assert!(
        output
            .stderr
            .contains("withings: sleep: failed on 2026-12-04, after storing 1 earlier days: "),
        "{output:#?}"
    );
    assert!(setup.file("sleep/2026-12-03.jsonl").exists());
    // The days after the failure were not requested; intraday still synced.
    assert_eq!(setup.forms("v2/sleep", "get").await.len(), 2);
    assert_eq!(
        setup.forms("v2/measure", "getintradayactivity").await.len(),
        4
    );
}

// ---- Keeping what is stored ----

#[tokio::test]
async fn an_empty_measure_history_keeps_the_file_and_fails_the_part() {
    let setup = Setup::new().await;
    setup.write("measurements.jsonl", "{\"date\":\"old\"}\n");
    setup
        .mount(
            "measure",
            pairs(&MEASURE_FORM),
            json!({"measuregrps": [], "more": 0, "offset": 0}),
        )
        .await;
    setup.mount_empty_fallback().await;

    let output = setup.sync(&["--only", "measurements,sleep"]);

    output.assert_failure(1, "1 of 2 parts failed (measurements)");
    assert!(
        output.stderr.contains(&format!(
            "withings: measurements: failed: Withings returned no measure group at all, so {} \
             was kept as it was;",
            setup.file("measurements.jsonl").display()
        )),
        "{output:#?}"
    );
    assert_eq!(setup.read("measurements.jsonl"), "{\"date\":\"old\"}\n");
    assert!(
        output.stderr.contains("withings: sleep: 3 days fetched"),
        "{output:#?}"
    );
}

#[tokio::test]
async fn a_day_without_data_leaves_its_file_alone() {
    let setup = Setup::new().await;
    setup.write("sleep/2026-12-05.jsonl", "stored\n");
    setup.write("intraday/2026-12-05.jsonl", "stored\n");
    setup.mount_empty_fallback().await;

    let output = setup.sync(&["--only", "sleep,intraday"]);

    output.assert_success();
    assert!(
        output
            .stderr
            .contains("sleep: 3 days fetched, 0 written, 0 unchanged, 3 without data"),
        "{output:#?}"
    );
    assert_eq!(setup.read("sleep/2026-12-05.jsonl"), "stored\n");
    assert_eq!(setup.read("intraday/2026-12-05.jsonl"), "stored\n");
    assert_eq!(setup.snapshot().len(), 2);
}

/// Inside the requested days the response replaces what is stored: a line
/// Withings no longer returns disappears; lines of other days stay byte for
/// byte, key order and spacing included.
#[tokio::test]
async fn activity_is_replaced_inside_the_requested_days_only() {
    let setup = Setup::new().await;
    let outside = "{\"date\":\"2026-11-20\", \"steps\":1,\"a\":2}\n";
    let gone = "{\"steps\":5,\"date\":\"2026-12-01\",\"deviceid\":\"old\"}\n";
    let stale = "{\"steps\":7,\"date\":\"2026-12-04\"}\n";
    setup.write("activity.jsonl", &format!("{outside}{gone}{stale}"));
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(FormIs(ymd_form("getactivity", "2026-11-27", "2026-12-06")))
        .respond_with(ok(activity_page(vec![
            activity_item("2026-12-05", 8000),
            activity_item("2026-12-04", 6200),
            activity_item("2026-11-01", 1),
        ])))
        .mount(&setup.server)
        .await;

    let output = setup.sync(&["--only", "activity"]);

    output.assert_success();
    assert!(
        output
            .stderr
            .contains("activity: 2 fetched, 1 new, 1 updated, 1 removed, 3 total"),
        "{output:#?}"
    );
    assert_eq!(
        setup.read("activity.jsonl"),
        outside.to_owned()
            + &line(&activity_item("2026-12-04", 6200))
            + &line(&activity_item("2026-12-05", 8000))
    );
}

/// Withings answers a very long `getactivity` range with two differing items
/// per day, so a backfill asks 180 days at a time, oldest first, and merges
/// the windows into one file in date order.
#[tokio::test]
async fn an_activity_backfill_is_fetched_180_days_at_a_time() {
    let setup = Setup::new().await;
    let windows = [
        (
            "2025-12-06",
            "2026-06-03",
            vec![
                activity_item("2026-06-03", 3),
                activity_item("2025-12-06", 1),
            ],
        ),
        (
            "2026-06-04",
            "2026-11-30",
            vec![activity_item("2026-06-04", 4)],
        ),
        (
            "2026-12-01",
            "2026-12-06",
            vec![activity_item("2026-12-06", 6)],
        ),
    ];
    for (first, last, items) in &windows {
        Mock::given(method("POST"))
            .and(path("/v2/measure"))
            .and(FormIs(ymd_form("getactivity", first, last)))
            .respond_with(ok(activity_page(items.clone())))
            .expect(1)
            .mount(&setup.server)
            .await;
    }

    let output = setup.sync(&["--only", "activity", "--since", "2025-12-06"]);

    output.assert_success();
    assert_eq!(
        setup.forms("v2/measure", "getactivity").await,
        windows
            .map(|(first, last, _)| ymd_form("getactivity", first, last))
            .to_vec()
    );
    assert_eq!(
        setup.read("activity.jsonl"),
        [
            ("2025-12-06", 1),
            ("2026-06-03", 3),
            ("2026-06-04", 4),
            ("2026-12-06", 6)
        ]
        .map(|(day, steps)| line(&activity_item(day, steps)))
        .concat()
    );
    assert!(
        output
            .stderr
            .contains("activity: 4 fetched, 4 new, 0 updated, 0 removed, 4 total"),
        "{output:#?}"
    );
}

/// A window that fails leaves the file as it was: nothing of the windows
/// fetched before it is written, and the later ones are not requested.
#[tokio::test]
async fn a_failing_activity_window_leaves_the_file_as_it_was() {
    let setup = Setup::new().await;
    let stored = line(&activity_item("2026-12-05", 5));
    setup.write("activity.jsonl", &stored);
    setup
        .mount(
            "v2/measure",
            ymd_form("getactivity", "2025-12-06", "2026-06-03"),
            activity_page(vec![activity_item("2026-01-01", 1)]),
        )
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(FormIs(ymd_form("getactivity", "2026-06-04", "2026-11-30")))
        .respond_with(failed(503, "Invalid params"))
        .mount(&setup.server)
        .await;

    let output = setup.sync(&["--only", "activity", "--since", "2025-12-06"]);

    output.assert_failure(1, "1 of 1 parts failed (activity)");
    assert!(
        output
            .stderr
            .contains("withings: activity: failed on 2026-06-04..2026-11-30: "),
        "{output:#?}"
    );
    assert_eq!(setup.read("activity.jsonl"), stored);
    assert_eq!(setup.forms("v2/measure", "getactivity").await.len(), 2);
}

#[tokio::test]
async fn workouts_merge_by_id_and_keep_stored_lines_byte_for_byte() {
    let setup = Setup::new().await;
    let kept = "{\"id\":1, \"date\":\"2026-10-01\",\"startdate\":5}\n";
    let revised = "{\"id\":7002,\"date\":\"2026-12-05\",\"startdate\":1796450000}\n";
    setup.write("workouts.jsonl", &format!("{kept}{revised}"));
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(FormIs(ymd_form("getworkouts", "2026-11-28", "2026-12-06")))
        .respond_with(ok(workout_page(vec![
            workout_item(7002, "2026-12-05", 1796450000),
            workout_item(7003, "2026-12-05", 1796440000),
        ])))
        .mount(&setup.server)
        .await;

    let output = setup.sync(&["--only", "workouts"]);

    output.assert_success();
    assert!(
        output
            .stderr
            .contains("workouts: 2 fetched, 1 new, 1 updated, 3 total"),
        "{output:#?}"
    );
    assert_eq!(
        setup.read("workouts.jsonl"),
        kept.to_owned()
            + &line(&workout_item(7003, "2026-12-05", 1796440000))
            + &line(&workout_item(7002, "2026-12-05", 1796450000))
    );
}

#[tokio::test]
async fn a_corrupt_stored_line_fails_that_part_without_touching_the_file() {
    let setup = Setup::new().await;
    let corrupt = "{\"date\":\"2026-12-01\"}\n{\"date\":\"2026-12-02\", \"steps\":12345,\n";
    setup.write("activity.jsonl", corrupt);
    let no_id = "{\"id\":1,\"date\":\"2026-12-01\"}\n{\"date\":\"2026-12-02\"}\n";
    setup.write("workouts.jsonl", no_id);
    mount_account(&setup).await;

    let output = setup.sync(&["--only", "sleep,activity,workouts"]);

    output.assert_failure(1, "2 of 3 parts failed (activity, workouts)");
    assert!(
        output.stderr.contains(&format!(
            "withings: activity: failed: {} line 2: not valid JSON",
            setup.file("activity.jsonl").display()
        )),
        "{output:#?}"
    );
    assert!(
        output.stderr.contains(&format!(
            "{} line 2: a workout without an integer `id`",
            setup.file("workouts.jsonl").display()
        )),
        "{output:#?}"
    );
    assert!(!output.stderr.contains("12345"), "{output:#?}");
    assert_eq!(setup.read("activity.jsonl"), corrupt);
    assert_eq!(setup.read("workouts.jsonl"), no_id);
    // A corrupt file is found before anything is fetched for it.
    assert!(setup.forms("v2/measure", "getactivity").await.is_empty());
    assert!(setup.file("sleep/2026-12-05.jsonl").exists());
}

#[tokio::test]
async fn a_failing_part_is_left_untouched_while_the_others_complete() {
    let setup = Setup::new().await;
    let stored = line(&activity_item("2026-12-01", 1));
    setup.write("activity.jsonl", &stored);
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(form_has("action", "getactivity"))
        .respond_with(failed(503, "Invalid params"))
        .mount(&setup.server)
        .await;
    mount_account(&setup).await;

    let output = setup.sync(&["--since", "2026-12-01"]);

    output.assert_failure(
        1,
        "1 of 5 parts failed (activity); their files were left as they were",
    );
    assert!(
        output
            .stderr
            .contains("withings: activity: failed on 2026-11-24..2026-12-06: "),
        "{output:#?}"
    );
    assert_eq!(setup.read("activity.jsonl"), stored);
    // The parts after it still synced.
    assert!(setup.file("workouts.jsonl").exists());
    assert!(setup.file("measurements.jsonl").exists());
}

// ---- Stopping the run ----

#[tokio::test]
async fn the_rate_limit_stops_the_run() {
    let setup = Setup::new().await;
    setup.write("measurements.jsonl", "{\"old\":1}\n");
    Mock::given(method("POST"))
        .and(path("/v2/sleep"))
        .respond_with(failed(601, "Too Many Requests"))
        .mount(&setup.server)
        .await;
    mount_account(&setup).await;

    let output = setup.sync(&["--since", "2026-12-01"]);

    output.assert_failure(
        1,
        "stopped after sleep failed, since the other parts would fail the same way; 1 of 5 \
         parts synced into",
    );
    assert!(
        output
            .stderr
            .contains("not attempted: intraday, activity, workouts"),
        "{output:#?}"
    );
    assert!(output.stderr.contains("status 601"), "{output:#?}");
    // Measurements, before it, completed; nothing after it was requested.
    assert_eq!(
        setup.read("measurements.jsonl"),
        setup.command(&["measure", "--all", "--category", "all"])
    );
    assert_eq!(setup.forms("v2/sleep", "get").await.len(), 1);
    assert!(
        setup
            .forms("v2/measure", "getintradayactivity")
            .await
            .is_empty()
    );
    assert!(setup.forms("v2/measure", "getactivity").await.is_empty());
    assert!(setup.forms("v2/measure", "getworkouts").await.is_empty());
}

#[tokio::test]
async fn without_a_login_the_run_stops_at_the_first_part() {
    let server = MockServer::start().await;
    let sandbox = Sandbox::new(&server.uri()).with_app();
    let out = tempfile::tempdir().unwrap();

    let output = sandbox.run(&["sync", "--out", out.path().to_str().unwrap()]);

    output.assert_failure(1, "stopped after measurements failed");
    assert!(
        output.stderr.contains("run `withings login`"),
        "{output:#?}"
    );
    assert_eq!(output.stderr.matches("failed:").count(), 1, "{output:#?}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_rejected_login_stops_the_run() {
    let setup = Setup::new().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(failed(401, "invalid_token"))
        .mount(&setup.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/oauth2"))
        .respond_with(token_response(NEW_ACCESS, NEW_REFRESH))
        .mount(&setup.server)
        .await;
    setup.mount_empty_fallback().await;

    let output = setup.sync(&["--since", "2026-12-01"]);

    output.assert_failure(1, "stopped after measurements failed");
    assert!(
        output.stderr.contains("run `withings login`"),
        "{output:#?}"
    );
    let paths: Vec<String> = received_forms(&setup.server)
        .await
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert!(
        paths.iter().all(|p| p == "/measure" || p == "/v2/oauth2"),
        "{paths:?}"
    );
}

// ---- Arguments ----

#[tokio::test]
async fn a_first_run_of_activity_or_workouts_needs_since() {
    let setup = Setup::new().await;
    mount_account(&setup).await;

    let output = setup.sync(&["--only", "activity,workouts"]);

    output.assert_failure(
        2,
        "nothing is stored yet for activity, workouts; pass --since YYYY-MM-DD to say where the \
         first sync starts (--since 2026-11-06 fetches the last 30 days)",
    );
    assert_eq!(setup.request_count().await, 0);
    assert!(setup.snapshot().is_empty());

    // With other parts selected, only the first runs fail.
    let output = setup.sync(&[]);

    output.assert_failure(1, "2 of 5 parts failed (activity, workouts)");
    assert!(
        output.stderr.contains(
            "withings: activity: failed: nothing is stored yet for activity; pass --since"
        ),
        "{output:#?}"
    );
    assert!(setup.file("measurements.jsonl").exists());
    assert!(setup.forms("v2/measure", "getactivity").await.is_empty());
}

#[tokio::test]
async fn usage_errors_exit_2_before_anything_is_touched() {
    let setup = Setup::new().await;
    mount_account(&setup).await;

    for (args, message) in [
        (
            &["--only", "measurements,steps"][..],
            "--only: unknown part \"steps\"",
        ),
        (&["--days", "0"], "invalid value '0' for '--days <N>'"),
        (
            &["--since", "2026-12-07"],
            "--since 2026-12-07 is in the future (today is 2026-12-06)",
        ),
        (
            &["--since", "2026-12-7"],
            "expected a date written as YYYY-MM-DD",
        ),
        (
            &["-f", "json"],
            "sync writes JSON Lines files and prints nothing; leave out -f",
        ),
    ] {
        let output = setup.sync(args);
        assert_eq!(output.code(), Some(2), "{args:?}: {output:#?}");
        assert!(output.stderr.contains(message), "{args:?}: {output:#?}");
    }
    let output = setup.sandbox.run(&["sync"]);
    assert_eq!(output.code(), Some(2), "{output:#?}");
    assert_eq!(setup.request_count().await, 0);
    assert!(!setup.out.exists());
}

// ---- Safety ----

#[tokio::test]
async fn a_second_run_fails_fast_while_another_holds_the_lock() {
    let setup = Setup::new().await;
    mount_account(&setup).await;
    fs::create_dir_all(&setup.out).unwrap();
    let lock = fs::File::create(setup.file(LOCK)).unwrap();
    lock.lock().unwrap();

    let started = Instant::now();
    let output = setup.sync(&["--since", "2026-12-01"]);

    output.assert_failure(1, "another `withings sync` is writing to");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(setup.request_count().await, 0);
    assert!(setup.snapshot().is_empty());

    drop(lock);
    setup.sync(&["--since", "2026-12-01"]).assert_success();
}

#[tokio::test]
async fn temporary_files_left_by_a_crash_are_removed_and_never_read() {
    let setup = Setup::new().await;
    // What a run killed between writing and renaming leaves behind.
    setup.write(".activity.jsonl.4242.tmp", "{\"date\":\"2026-12-0");
    setup.write(
        ".workouts.jsonl.4242.tmp",
        "{\"id\":1,\"date\":\"2026-12-04\"}\n",
    );
    setup.write("sleep/.2026-12-04.jsonl.4242.tmp", "{\"start\":");
    setup.write("intraday/.2026-12-04.jsonl.4242.tmp", "{\"time\":");
    setup.write("workouts.jsonl", "{\"id\":9,\"date\":\"2026-11-10\"}\n");
    mount_account(&setup).await;

    let output = setup.sync(&["--only", "sleep,intraday,workouts"]);

    output.assert_success();
    assert_eq!(
        setup.snapshot().into_keys().collect::<Vec<_>>(),
        [
            "intraday/2026-12-06.jsonl",
            "sleep/2026-12-05.jsonl",
            "workouts.jsonl"
        ]
    );
    // The leftover did not count as stored: workouts resumed from the real
    // file's newest date (2026-11-10), not from 2026-12-04.
    assert_eq!(
        setup.forms("v2/measure", "getworkouts").await,
        [ymd_form("getworkouts", "2026-11-03", "2026-12-06")]
    );
}

#[tokio::test]
async fn quiet_prints_nothing_on_success_but_still_reports_failures() {
    let setup = Setup::new().await;
    mount_account(&setup).await;

    let output = setup.sync(&["--since", "2026-12-01", "-q"]);

    output.assert_success();
    assert_eq!(output.stderr, "");

    setup.write("workouts.jsonl", "garbage\n");
    let output = setup.sync(&["--quiet"]);
    output.assert_failure(1, "1 of 5 parts failed (workouts)");
    assert!(output.stderr.contains("workouts: failed:"), "{output:#?}");
    assert!(!output.stderr.contains("sleep:"), "{output:#?}");
}

#[test]
fn the_help_documents_the_files_and_the_contract() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_withings"))
        .args(["sync", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for needle in [
        "<DIR>/measurements.jsonl",
        "`sleep-detail --since D --until D -f jsonl`",
        "<DIR>/.withings-sync.lock",
        "--days <N>",
        "--only <NAMES>",
    ] {
        assert!(help.contains(needle), "{needle}: {help}");
    }
}
