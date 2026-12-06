//! The typed requests against a local mock server (no network): the exact
//! form each one sends, paging, the per-day windows, and the typed result.

mod common;

use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};
use withings::jiff::Timestamp;
use withings::jiff::civil::{Date, date};
use withings::jiff::tz::{TimeZone, offset};
use withings::models::{MeasureCategory, MeasureType, dedup_segments, to_records};
use withings::{Client, DayRange, Error};

use common::{fixture, form, pairs, within_test_timeout};

const TODAY: Date = date(2026, 11, 17);

fn client(server: &MockServer) -> Client {
    Client::builder()
        .access_token("test-token")
        .base_url(&server.uri())
        .build()
        .unwrap()
}

fn tokyo() -> TimeZone {
    TimeZone::fixed(offset(9))
}

fn envelope(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "status": 0, "body": body }))
}

async fn forms(server: &MockServer) -> Vec<Vec<(String, String)>> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(form)
        .collect()
}

async fn paths(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r: &Request| r.url.path().to_owned())
        .collect()
}

fn unix(s: &str) -> Timestamp {
    Timestamp::from_second(s.parse().unwrap()).unwrap()
}

// --- measure getmeas ---

#[tokio::test]
async fn measures_send_unix_days_types_and_category_and_follow_the_offset() {
    let server = MockServer::start().await;
    let mut first = fixture("measure_getmeas.json");
    first["more"] = json!(1);
    first["offset"] = json!(5);
    Mock::given(method("POST"))
        .and(path("/measure"))
        .and(body_string_contains("offset=5"))
        .respond_with(envelope(json!({"measuregrps": [
            {"grpid": 13, "date": 1594332000, "category": 1, "measures": [{"value": 70, "type": 1, "unit": 0}]}
        ], "more": 0})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(envelope(first))
        .mount(&server)
        .await;

    let groups = within_test_timeout(
        client(&server)
            .measures()
            .days(DayRange::new(
                Some(date(2026, 11, 17)),
                Some(date(2026, 11, 17)),
            ))
            .lastupdate(unix("1794870000"))
            .types([
                MeasureType::Weight,
                MeasureType::FatRatio,
                MeasureType::from_id(999),
            ])
            .category(MeasureCategory::Real)
            .list(&tokyo())
            .all(),
    )
    .await
    .unwrap();

    assert_eq!(
        groups.iter().map(|g| g.grpid).collect::<Vec<_>>(),
        [12, 11, 13]
    );
    let expected = [
        ("action", "getmeas"),
        // 2026-11-17 00:00 +09:00 through 23:59:59.
        ("startdate", "1794841200"),
        ("enddate", "1794927599"),
        ("lastupdate", "1794870000"),
        ("meastypes", "1,6,999"),
        ("category", "1"),
    ];
    let mut second = expected.to_vec();
    second.push(("offset", "5"));
    assert_eq!(forms(&server).await, [pairs(&expected), pairs(&second)]);
    let records = to_records(&groups, &TimeZone::UTC);
    assert_eq!(records.len(), 3);
}

#[tokio::test]
async fn measures_without_settings_send_only_the_action() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(envelope(json!({"measuregrps": [], "more": 0})))
        .mount(&server)
        .await;

    let groups = client(&server)
        .measures()
        .list(&tokyo())
        .all()
        .await
        .unwrap();

    assert!(groups.is_empty());
    assert_eq!(forms(&server).await, [pairs(&[("action", "getmeas")])]);
}

#[tokio::test]
async fn a_measure_group_of_the_wrong_shape_names_its_path() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/measure"))
        .respond_with(envelope(json!({"measuregrps": [{"grpid": 1}]})))
        .mount(&server)
        .await;

    let err = client(&server)
        .measures()
        .list(&tokyo())
        .all()
        .await
        .unwrap_err();

    let Error::Decode { path, .. } = &err else {
        panic!("{err:?}");
    };
    assert!(path.starts_with("body.measuregrps[0]"), "{path}");
}

// --- the paged v2 services ---

#[tokio::test]
async fn activity_sends_both_ymd_dates_and_data_fields_and_pages() {
    let server = MockServer::start().await;
    let page = fixture("measure_getactivity.json");
    let mut first = page.clone();
    first["more"] = json!(true);
    first["offset"] = json!(2);
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(body_string_contains("offset=2"))
        .respond_with(envelope(
            json!({"activities": [{"date": "2020-06-26"}], "more": false}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .respond_with(envelope(first))
        .mount(&server)
        .await;

    let activities = within_test_timeout(
        client(&server)
            .activity()
            .days(DayRange::new(Some(date(2026, 11, 1)), None))
            .data_fields("steps,distance")
            .list(TODAY)
            .all(),
    )
    .await
    .unwrap();

    assert_eq!(
        activities
            .iter()
            .map(|a| a.date.unwrap())
            .collect::<Vec<_>>(),
        [date(2020, 6, 24), date(2020, 6, 25), date(2020, 6, 26)]
    );
    let expected = [
        ("action", "getactivity"),
        ("startdateymd", "2026-11-01"),
        ("enddateymd", "2026-11-17"),
        ("data_fields", "steps,distance"),
    ];
    let mut second = expected.to_vec();
    second.push(("offset", "2"));
    assert_eq!(forms(&server).await, [pairs(&expected), pairs(&second)]);
}

#[tokio::test]
async fn v2_services_always_send_both_dates_unless_only_lastupdate_is_set() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(envelope(json!({"series": [], "more": false})))
        .mount(&server)
        .await;
    let client = client(&server);

    client.sleep_summaries().list(TODAY).all().await.unwrap();
    client
        .workouts()
        .days(DayRange::new(None, Some(date(2026, 11, 10))))
        .lastupdate(unix("1794870000"))
        .list(TODAY)
        .all()
        .await
        .unwrap();
    client
        .sleep_summaries()
        .lastupdate(unix("1794870000"))
        .data_fields("sleep_score")
        .list(TODAY)
        .all()
        .await
        .unwrap();

    assert_eq!(
        paths(&server).await,
        ["/v2/sleep", "/v2/measure", "/v2/sleep"]
    );
    assert_eq!(
        forms(&server).await,
        [
            pairs(&[
                ("action", "getsummary"),
                ("startdateymd", "2026-11-11"),
                ("enddateymd", "2026-11-17"),
            ]),
            pairs(&[
                ("action", "getworkouts"),
                ("startdateymd", "2026-11-04"),
                ("enddateymd", "2026-11-10"),
                ("lastupdate", "1794870000"),
            ]),
            pairs(&[
                ("action", "getsummary"),
                ("lastupdate", "1794870000"),
                ("data_fields", "sleep_score"),
            ]),
        ]
    );
}

#[tokio::test]
async fn sleep_summaries_and_workouts_parse_their_fixtures() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("action=getsummary"))
        .respond_with(envelope(fixture("sleep_getsummary.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("action=getworkouts"))
        .respond_with(envelope(fixture("measure_getworkouts.json")))
        .mount(&server)
        .await;
    let client = client(&server);

    let nights = client.sleep_summaries().list(TODAY).all().await.unwrap();
    let workouts = client.workouts().list(TODAY).all().await.unwrap();

    assert_eq!(nights[0].id, Some(12345));
    assert_eq!(workouts[0].data.as_ref().unwrap()["steps"], 4000);
}

// --- one request per day ---

#[tokio::test]
async fn sleep_segments_ask_noon_to_noon_one_day_at_a_time() {
    let server = MockServer::start().await;
    let segment =
        json!({"startdate": 1794880000, "enddate": 1794890000, "state": 1, "model_id": 1058});
    // The first night's last segment comes back again with the second night.
    Mock::given(method("POST"))
        .and(path("/v2/sleep"))
        .and(body_string_contains("startdate=1794798000"))
        .respond_with(envelope(json!({"series": [segment], "model": 32})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/sleep"))
        .and(body_string_contains("startdate=1794884400"))
        .respond_with(envelope(json!({"series": [
            {"startdate": 1794900000, "enddate": 1794901000, "state": 3, "model_id": 1058},
            segment
        ]})))
        .mount(&server)
        .await;

    let segments = within_test_timeout(
        client(&server)
            .sleep_segments()
            .days(DayRange::new(
                Some(date(2026, 11, 17)),
                Some(date(2026, 11, 18)),
            ))
            .data_fields("hr,rr")
            .per_day(date(2026, 11, 30), &tokyo())
            .all(),
    )
    .await
    .unwrap();

    assert_eq!(segments.len(), 3);
    let kept = dedup_segments(segments);
    assert_eq!(
        kept.iter().map(|s| s.startdate).collect::<Vec<_>>(),
        [1794880000, 1794900000]
    );
    // 2026-11-16 12:00 +09:00 to 2026-11-17 11:59:59, then the next night.
    assert_eq!(
        forms(&server).await,
        [
            pairs(&[
                ("action", "get"),
                ("startdate", "1794798000"),
                ("enddate", "1794884399"),
                ("data_fields", "hr,rr"),
            ]),
            pairs(&[
                ("action", "get"),
                ("startdate", "1794884400"),
                ("enddate", "1794970799"),
                ("data_fields", "hr,rr"),
            ]),
        ]
    );
}

#[tokio::test]
async fn sleep_segments_parse_their_fixture() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(envelope(fixture("sleep_get.json")))
        .mount(&server)
        .await;

    let segments = client(&server)
        .sleep_segments()
        .days(DayRange::new(Some(TODAY), Some(TODAY)))
        .per_day(TODAY, &tokyo())
        .all()
        .await
        .unwrap();

    assert_eq!(segments.len(), 3);
    assert_eq!(segments[1].model.as_deref(), Some("Aura Sensor V2"));
}

#[tokio::test]
async fn intraday_asks_midnight_to_midnight_and_defaults_to_seven_days() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .and(body_string_contains("startdate=1794841200"))
        .respond_with(envelope(fixture("measure_getintradayactivity.json")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/measure"))
        .respond_with(envelope(json!({"series": []})))
        .mount(&server)
        .await;

    let mut days = client(&server).intraday_activity().per_day(TODAY, &tokyo());
    assert_eq!(days.remaining().count(), 7);
    let mut entries = Vec::new();
    let mut requested = Vec::new();
    while let Some(day) = within_test_timeout(days.next_day()).await.unwrap() {
        requested.push(day.window().day);
        entries.extend(day.into_items());
    }

    assert_eq!(requested.first(), Some(&date(2026, 11, 11)));
    assert_eq!(requested.last(), Some(&TODAY));
    assert_eq!(requested.len(), 7);
    let forms = forms(&server).await;
    assert_eq!(forms.len(), 7);
    assert_eq!(
        forms[6],
        pairs(&[
            ("action", "getintradayactivity"),
            ("startdate", "1794841200"),
            ("enddate", "1794927599"),
        ])
    );
    for pair in forms.windows(2) {
        let end: i64 = pair[0][2].1.parse().unwrap();
        let next_start: i64 = pair[1][1].1.parse().unwrap();
        assert_eq!(
            end + 1,
            next_start,
            "windows must not overlap or leave gaps"
        );
    }
    let times: Vec<i64> = entries.iter().map(|e| e.time.as_second()).collect();
    assert_eq!(times, [1594159200, 1794930000, 1794930060]);
    let row = entries[1].to_local_row(&tokyo());
    assert_eq!(
        serde_json::to_string(&row).unwrap(),
        r#"{"time":"2026-11-18T00:40:00+09:00","steps":12,"distance":9.5,"model_id":1059}"#
    );
}

#[tokio::test]
async fn a_failed_day_is_retried_by_the_next_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"status": 601, "body": {}, "error": "Too many request"})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(envelope(json!({"series": {}})))
        .mount(&server)
        .await;

    let mut days = client(&server)
        .intraday_activity()
        .days(DayRange::new(Some(TODAY), Some(TODAY)))
        .per_day(TODAY, &tokyo());
    let err = days.next_day().await.unwrap_err();
    assert!(matches!(err, Error::RateLimited { .. }), "{err:?}");
    assert_eq!(days.remaining().count(), 1);
    let day = days.next_day().await.unwrap().unwrap();
    assert!(day.items().is_empty());
    assert!(days.next_day().await.unwrap().is_none());

    let forms = forms(&server).await;
    assert_eq!(forms.len(), 2);
    assert_eq!(forms[0], forms[1]);
}

#[tokio::test]
async fn an_intraday_body_of_the_wrong_shape_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(envelope(json!({"series": "nope"})))
        .mount(&server)
        .await;

    let err = client(&server)
        .intraday_activity()
        .days(DayRange::new(Some(TODAY), Some(TODAY)))
        .per_day(TODAY, &tokyo())
        .all()
        .await
        .unwrap_err();

    assert!(matches!(err, Error::InvalidResponse { .. }), "{err:?}");
}
