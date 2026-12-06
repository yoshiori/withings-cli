//! The data commands: fetch and print.
//!
//! The rows of `measure`, `sleep-detail` and `intraday` are produced here
//! once, for the commands and for `sync`, so that the files `sync` writes are
//! byte for byte what the commands print with `-f jsonl`.

use std::io::Write;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;
use withings::models::{IntradayEntry, SleepSegment, dedup_segments, to_records};
use withings::{Client, DayRange, Pages, PerDay};

use crate::error::CliError;
use crate::output::{self, Flow, Format, Printer};
use crate::plan::{ListPlan, MeasurePlan, Params};

/// Every measure group of `plan` as the records `measure` prints, sorted by
/// time, so the whole list is fetched first.
pub async fn measure_rows(
    client: &Client,
    plan: &MeasurePlan,
    tz: &TimeZone,
) -> Result<Vec<Value>, CliError> {
    let mut request = client.measures().days(plan.days);
    if let Some(lastupdate) = plan.lastupdate {
        request = request.lastupdate(lastupdate);
    }
    if let Some(types) = &plan.types {
        request = request.types(types.iter().copied());
    }
    if let Some(category) = plan.category {
        request = request.category(category);
    }
    let groups = request.list(tz).all().await?;
    to_records(&groups, tz)
        .iter()
        .map(|record| {
            serde_json::to_value(record).map_err(|e| {
                CliError::other(format!("could not format a measure group as JSON ({e})"))
            })
        })
        .collect()
}

/// `measure`.
pub async fn measure(
    client: &Client,
    plan: &MeasurePlan,
    tz: &TimeZone,
    printer: Printer<'_>,
) -> Result<(), CliError> {
    print_all(measure_rows(client, plan, tz).await?, printer)
}

/// The pages of `activity`, `sleep` or `workouts`, each item exactly as
/// received.
pub fn list_pages(client: &Client, plan: &ListPlan) -> Pages<Value> {
    client.raw().list(
        plan.service,
        plan.action,
        &borrowed(&plan.params),
        plan.list_key,
    )
}

/// `activity`, `sleep`, `workouts`: printed page by page.
pub async fn list(
    client: &Client,
    plan: &ListPlan,
    mut printer: Printer<'_>,
) -> Result<(), CliError> {
    let mut pages = list_pages(client, plan);
    while let Some(page) = pages.next_page().await? {
        for item in page.into_items() {
            if printer.push(item)? == Flow::Closed {
                return Ok(());
            }
        }
        if printer.end_batch()? == Flow::Closed {
            return Ok(());
        }
    }
    let _ = printer.finish()?;
    Ok(())
}

/// The sleep segments of `days`, one request per sleep day.
pub fn sleep_days(
    client: &Client,
    days: DayRange,
    fields: Option<&str>,
    today: Date,
    tz: &TimeZone,
) -> PerDay<SleepSegment> {
    let mut request = client.sleep_segments().days(days);
    if let Some(fields) = fields {
        request = request.data_fields(fields);
    }
    request.per_day(today, tz)
}

/// The rows of `sleep-detail` for `segments`: a segment returned twice (a
/// segment that spans two days comes back for both) once, oldest first.
pub fn sleep_rows(segments: Vec<SleepSegment>, tz: &TimeZone) -> Result<Vec<Value>, CliError> {
    dedup_segments(segments)
        .iter()
        .map(|segment| Ok(Value::Object(segment.to_local_row(tz)?)))
        .collect()
}

/// `sleep-detail`: every day is fetched first, because the segments are
/// deduplicated and sorted across days.
pub async fn sleep_detail(
    client: &Client,
    days: DayRange,
    fields: Option<&str>,
    today: Date,
    tz: &TimeZone,
    printer: Printer<'_>,
) -> Result<(), CliError> {
    let segments = sleep_days(client, days, fields, today, tz).all().await?;
    print_all(sleep_rows(segments, tz)?, printer)
}

/// The intraday samples of `days`, one request per day.
pub fn intraday_days(
    client: &Client,
    days: DayRange,
    fields: Option<&str>,
    today: Date,
    tz: &TimeZone,
) -> PerDay<IntradayEntry> {
    let mut request = client.intraday_activity().days(days);
    if let Some(fields) = fields {
        request = request.data_fields(fields);
    }
    request.per_day(today, tz)
}

/// The rows of `intraday` for one day's entries.
pub fn intraday_rows(entries: &[IntradayEntry], tz: &TimeZone) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| Value::Object(entry.to_local_row(tz)))
        .collect()
}

/// `intraday`: printed day by day.
pub async fn intraday(
    client: &Client,
    days: DayRange,
    fields: Option<&str>,
    today: Date,
    tz: &TimeZone,
    mut printer: Printer<'_>,
) -> Result<(), CliError> {
    let mut per_day = intraday_days(client, days, fields, today, tz);
    while let Some(day) = per_day.next_day().await? {
        for row in intraday_rows(day.items(), tz) {
            if printer.push(row)? == Flow::Closed {
                return Ok(());
            }
        }
        if printer.end_batch()? == Flow::Closed {
            return Ok(());
        }
    }
    let _ = printer.finish()?;
    Ok(())
}

fn print_all(rows: Vec<Value>, mut printer: Printer<'_>) -> Result<(), CliError> {
    for row in rows {
        if printer.push(row)? == Flow::Closed {
            return Ok(());
        }
    }
    let _ = printer.finish()?;
    Ok(())
}

/// `raw`: the body as one document, or as a single item with `-f`.
pub async fn raw(
    client: &Client,
    service: &str,
    action: &str,
    params: &Params,
    format: Option<Format>,
    pretty: bool,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let body = client
        .raw()
        .call(service, action, &borrowed(params))
        .await?;
    match format {
        None => {
            let _ = output::write_document(out, &body, pretty)?;
        }
        Some(format) => {
            let mut printer = Printer::new(format, out);
            if printer.push(body)? == Flow::Continue {
                let _ = printer.finish()?;
            }
        }
    }
    Ok(())
}

fn borrowed(params: &Params) -> Vec<(&str, &str)> {
    params
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Records how much had been written at each flush.
    #[derive(Default)]
    struct Recording {
        written: Vec<u8>,
        flushed_at: Vec<usize>,
    }

    impl Write for Recording {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushed_at.push(self.written.len());
            Ok(())
        }
    }

    fn ok(body: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"status": 0, "body": body}))
    }

    async fn client(server: &MockServer) -> Client {
        Client::builder()
            .access_token("test-token")
            .base_url(&server.uri())
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn raw_prints_one_document_pretty_only_on_a_terminal() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/sleep"))
            .respond_with(ok(json!({"series": [], "more": false})))
            .mount(&server)
            .await;
        let client = client(&server).await;
        let params = vec![("startdateymd".to_owned(), "2026-11-01".to_owned())];
        let mut printed = Vec::new();
        for pretty in [true, false] {
            let mut out = Vec::new();
            raw(
                &client,
                "v2/sleep",
                "getsummary",
                &params,
                None,
                pretty,
                &mut out,
            )
            .await
            .unwrap();
            printed.push(String::from_utf8(out).unwrap());
        }
        assert_eq!(
            printed,
            [
                "{\n  \"series\": [],\n  \"more\": false\n}\n",
                "{\"series\":[],\"more\":false}\n"
            ]
        );
        let mut out = Vec::new();
        raw(
            &client,
            "v2/sleep",
            "getsummary",
            &params,
            Some(Format::Json),
            true,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "[\n  {\n    \"series\": [],\n    \"more\": false\n  }\n]\n"
        );
    }

    #[tokio::test]
    async fn listed_json_lines_are_flushed_after_every_page() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/measure"))
            .and(body_string_contains("offset=2"))
            .respond_with(ok(json!({"series": [{"id": 3}], "more": false})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/measure"))
            .respond_with(ok(
                json!({"series": [{"id": 1}, {"id": 2}], "more": true, "offset": 2}),
            ))
            .mount(&server)
            .await;
        let client = client(&server).await;
        let plan = ListPlan {
            service: "v2/measure",
            action: "getworkouts",
            list_key: "series",
            params: Vec::new(),
        };
        let mut out = Recording::default();
        list(&client, &plan, Printer::new(Format::Jsonl, &mut out))
            .await
            .unwrap();
        assert_eq!(out.written, b"{\"id\":1}\n{\"id\":2}\n{\"id\":3}\n");
        // After page 1, after page 2, and once more at the end.
        assert_eq!(out.flushed_at, [18, 27, 27]);
    }

    #[tokio::test]
    async fn intraday_json_lines_are_flushed_after_every_day() {
        let server = MockServer::start().await;
        // 2026-11-17 and 2026-11-18, 00:00 in Tokyo.
        for (start, unix) in [("1794841200", "1794841260"), ("1794927600", "1794927660")] {
            Mock::given(method("POST"))
                .and(path("/v2/measure"))
                .and(body_string_contains(format!("startdate={start}")))
                .respond_with(ok(json!({"series": {unix: {"steps": 1}}})))
                .expect(1)
                .mount(&server)
                .await;
        }
        let client = client(&server).await;
        let tz = TimeZone::fixed(jiff::tz::offset(9));
        let days = DayRange::new(
            Some(jiff::civil::date(2026, 11, 17)),
            Some(jiff::civil::date(2026, 11, 18)),
        );
        let mut out = Recording::default();
        let today = jiff::civil::date(2026, 12, 6);
        intraday(
            &client,
            days,
            None,
            today,
            &tz,
            Printer::new(Format::Jsonl, &mut out),
        )
        .await
        .unwrap();
        let text = String::from_utf8(out.written.clone()).unwrap();
        assert_eq!(
            text,
            "{\"time\":\"2026-11-17T00:01:00+09:00\",\"steps\":1}\n\
             {\"time\":\"2026-11-18T00:01:00+09:00\",\"steps\":1}\n"
        );
        let first_line = text.find('\n').unwrap() + 1;
        assert_eq!(out.flushed_at, [first_line, text.len(), text.len()]);
    }
}
