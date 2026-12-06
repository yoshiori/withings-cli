//! The rebuilt CLI against the golden files of the pre-library CLI
//! (`tests/golden/`, see its README): for every case, each response body is
//! served for exactly the request form the old CLI sent, and stdout must
//! equal the old CLI's output byte for byte.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

struct Case {
    name: String,
    args: Vec<String>,
    bodies: Vec<Value>,
    /// `(service, form)` of each request, in order.
    requests: Vec<(String, Vec<(String, String)>)>,
    dir: PathBuf,
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn case(name: &str) -> Case {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    let input = read_json(&dir.join("input.json"));
    let strings = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    let requests = read_json(&dir.join("requests.json"))
        .as_array()
        .unwrap()
        .iter()
        .map(|request| {
            let form = request["form"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    let pair = strings(pair);
                    (pair[0].clone(), pair[1].clone())
                })
                .collect();
            (request["service"].as_str().unwrap().to_owned(), form)
        })
        .collect();
    Case {
        name: name.to_owned(),
        args: strings(&input["args"]),
        bodies: input["bodies"].as_array().unwrap().clone(),
        requests,
        dir,
    }
}

/// Runs the case with `extra` arguments and returns stdout; asserts the
/// requests sent were exactly the old CLI's, in order.
async fn run(case: &Case, extra: &[&str]) -> String {
    let server = MockServer::start().await;
    assert_eq!(case.requests.len(), case.bodies.len(), "{}", case.name);
    for ((service, form), body) in case.requests.iter().zip(&case.bodies) {
        Mock::given(method("POST"))
            .and(path(format!("/{service}")))
            .and(bearer(STORED_ACCESS))
            .and(FormIs(form.clone()))
            .respond_with(ok(body.clone()))
            .expect(1)
            .mount(&server)
            .await;
    }
    let sandbox = Sandbox::new(&server.uri()).with_app();
    sandbox.store_valid_tokens();
    let mut args: Vec<&str> = case.args.iter().map(String::as_str).collect();
    args.extend(extra);

    let output = sandbox.run(&args);

    assert_eq!(output.code(), Some(0), "{}: {output:#?}", case.name);
    assert_eq!(output.stderr, "", "{}", case.name);
    let sent: Vec<(String, Vec<(String, String)>)> = received_forms(&server)
        .await
        .into_iter()
        .map(|(path, form)| (path.trim_start_matches('/').to_owned(), form))
        .collect();
    assert_eq!(sent, case.requests, "{}: requests", case.name);
    output.stdout
}

fn golden(case: &Case, file: &str) -> String {
    std::fs::read_to_string(case.dir.join(file)).unwrap()
}

/// Checks a case in every format.
async fn check(name: &str) {
    let case = case(name);
    for (format, file) in [
        ("jsonl", "jsonl.out"),
        ("json", "json.out"),
        ("table", "table.out"),
    ] {
        let stdout = run(&case, &["-f", format]).await;
        assert_eq!(stdout, golden(&case, file), "{name} -f {format}");
    }
}

#[tokio::test]
async fn measure_all_matches_the_old_cli() {
    check("measure-all").await;
}

/// The invocation of the `withings-pull` script, exactly as it runs it.
#[tokio::test]
async fn the_measurements_file_of_withings_pull_is_unchanged() {
    let case = case("measure-all");
    let stdout = run(&case, &[]).await;
    assert_eq!(stdout, golden(&case, "jsonl.out"), "default format");
    let stdout = run(&case, &["-f", "jsonl"]).await;
    assert_eq!(stdout, golden(&case, "jsonl.out"));
}

#[tokio::test]
async fn measure_types_matches_the_old_cli() {
    check("measure-types").await;
}

#[tokio::test]
async fn measure_empty_matches_the_old_cli() {
    check("measure-empty").await;
}

#[tokio::test]
async fn sleep_detail_matches_the_old_cli() {
    check("sleep-detail").await;
}

#[tokio::test]
async fn sleep_detail_of_one_day_matches_the_old_cli() {
    check("sleep-detail-one-day").await;
}

#[tokio::test]
async fn intraday_matches_the_old_cli() {
    check("intraday").await;
}

#[tokio::test]
async fn intraday_of_one_day_matches_the_old_cli() {
    check("intraday-one-day").await;
}

#[tokio::test]
async fn activity_matches_the_old_cli() {
    check("activity").await;
}

#[tokio::test]
async fn sleep_matches_the_old_cli() {
    check("sleep").await;
}

#[tokio::test]
async fn workouts_matches_the_old_cli() {
    check("workouts").await;
}

#[tokio::test]
async fn raw_with_a_format_matches_the_old_cli() {
    check("raw").await;
}

/// Without `-f`, `raw` prints the body as one document (compact, as stdout
/// is not a terminal here), no longer wrapped in an array.
#[tokio::test]
async fn raw_without_a_format_prints_the_body_compact_when_piped() {
    let case = case("raw");
    let stdout = run(&case, &[]).await;
    assert_eq!(
        stdout,
        format!("{}\n", serde_json::to_string(&case.bodies[0]).unwrap())
    );
}

#[test]
fn every_golden_directory_is_checked() {
    let source = include_str!("golden.rs");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names.len(), 11, "{names:?}");
    for name in names {
        assert!(
            source.contains(&format!("check(\"{name}\")")),
            "{name} is not checked"
        );
    }
}
