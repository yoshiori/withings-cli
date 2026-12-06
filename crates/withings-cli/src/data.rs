//! The data commands: fetch and print.

use std::io::Write;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;
use withings::models::{dedup_segments, to_records};
use withings::{Client, DayRange};

use crate::error::CliError;
use crate::output::{self, Flow, Format, Printer};
use crate::plan::{ListPlan, MeasurePlan, Params};

/// `measure`: every group, flattened to records sorted by time, so the
/// whole list is fetched before anything is printed.
pub async fn measure(
    client: &Client,
    plan: &MeasurePlan,
    tz: &TimeZone,
    mut printer: Printer<'_>,
) -> Result<(), CliError> {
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
    for record in to_records(&groups, tz) {
        let value = serde_json::to_value(&record).map_err(|e| {
            CliError::other(format!("could not format a measure group as JSON ({e})"))
        })?;
        if printer.push(value)? == Flow::Closed {
            return Ok(());
        }
    }
    let _ = printer.finish()?;
    Ok(())
}

/// `activity`, `sleep`, `workouts`: each item exactly as received, page by
/// page.
pub async fn list(
    client: &Client,
    plan: &ListPlan,
    mut printer: Printer<'_>,
) -> Result<(), CliError> {
    let params = borrowed(&plan.params);
    let mut pages = client
        .raw()
        .list(plan.service, plan.action, &params, plan.list_key);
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

/// `sleep-detail`: every day is fetched first, because a segment that
/// spans two days comes back twice and the segments are sorted across days.
pub async fn sleep_detail(
    client: &Client,
    days: DayRange,
    fields: Option<&str>,
    today: Date,
    tz: &TimeZone,
    mut printer: Printer<'_>,
) -> Result<(), CliError> {
    let mut request = client.sleep_segments().days(days);
    if let Some(fields) = fields {
        request = request.data_fields(fields);
    }
    let segments = request.per_day(today, tz).all().await?;
    for segment in dedup_segments(segments) {
        if printer.push(Value::Object(segment.to_local_row(tz)?))? == Flow::Closed {
            return Ok(());
        }
    }
    let _ = printer.finish()?;
    Ok(())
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
    let mut request = client.intraday_activity().days(days);
    if let Some(fields) = fields {
        request = request.data_fields(fields);
    }
    let mut per_day = request.per_day(today, tz);
    while let Some(day) = per_day.next_day().await? {
        for entry in day.items() {
            if printer.push(Value::Object(entry.to_local_row(tz)))? == Flow::Closed {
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
