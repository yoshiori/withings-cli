//! Writing JSON Lines, a JSON array or an aligned table to stdout.

use std::io::{self, Write};

use clap::ValueEnum;
use serde_json::Value;

use crate::error::CliError;

/// The output formats of `-f/--format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// One compact JSON object per line (JSON Lines), streamed
    Jsonl,
    /// One pretty-printed JSON array
    Json,
    /// Aligned columns; nested objects become dotted columns
    Table,
}

/// Used when `-f` is not given (`raw` prints its document instead).
pub const DEFAULT_FORMAT: Format = Format::Jsonl;

/// Whether the reader of stdout is still there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Flow {
    Continue,
    /// The pipe was closed (`| head`): stop quietly, this is not an error.
    Closed,
}

/// Prints the items of a command in one [`Format`]. JSON Lines are written
/// as they come and flushed at the end of each batch (page or day); the
/// other formats need every item, so they are written by [`finish`].
///
/// [`finish`]: Printer::finish
pub struct Printer<'a> {
    format: Format,
    out: &'a mut dyn Write,
    items: Vec<Value>,
}

impl<'a> Printer<'a> {
    pub fn new(format: Format, out: &'a mut dyn Write) -> Self {
        Self {
            format,
            out,
            items: Vec::new(),
        }
    }

    pub fn push(&mut self, item: Value) -> Result<Flow, CliError> {
        match self.format {
            Format::Jsonl => write_line(self.out, &item),
            Format::Json | Format::Table => {
                self.items.push(item);
                Ok(Flow::Continue)
            }
        }
    }

    /// Ends a page or a day: JSON Lines are flushed so that they reach the
    /// reader while the next one is fetched.
    pub fn end_batch(&mut self) -> Result<Flow, CliError> {
        match self.format {
            Format::Jsonl => flush(self.out),
            Format::Json | Format::Table => Ok(Flow::Continue),
        }
    }

    /// Writes what the format holds back and flushes.
    pub fn finish(self) -> Result<Flow, CliError> {
        let text = match self.format {
            Format::Jsonl => String::new(),
            Format::Json => format!(
                "{}\n",
                serde_json::to_string_pretty(&self.items).map_err(serialize_error)?
            ),
            Format::Table => table(&self.items),
        };
        if io_flow(self.out.write_all(text.as_bytes()))? == Flow::Closed {
            return Ok(Flow::Closed);
        }
        flush(self.out)
    }
}

/// `value` as one line of JSON Lines, without the newline: compact, keys in
/// the order they were inserted (or received).
pub fn json_line(value: &Value) -> Result<String, CliError> {
    serde_json::to_string(value).map_err(serialize_error)
}

/// Writes `value` as compact JSON on its own line (JSON Lines). Not flushed.
pub fn write_line(out: &mut dyn Write, value: &Value) -> Result<Flow, CliError> {
    let mut line = json_line(value)?.into_bytes();
    line.push(b'\n');
    io_flow(out.write_all(&line))
}

/// The bytes `-f jsonl` prints for `rows`: what `sync` writes into a file
/// that must equal a command's output.
pub fn jsonl_bytes(rows: Vec<Value>) -> Result<Vec<u8>, CliError> {
    let mut bytes = Vec::new();
    let mut printer = Printer::new(Format::Jsonl, &mut bytes);
    for row in rows {
        let _ = printer.push(row)?;
    }
    let _ = printer.finish()?;
    Ok(bytes)
}

/// Writes `value` as one JSON document, pretty-printed if `pretty`, and
/// flushes.
pub fn write_document(out: &mut dyn Write, value: &Value, pretty: bool) -> Result<Flow, CliError> {
    let mut text = if pretty {
        serde_json::to_vec_pretty(value)
    } else {
        serde_json::to_vec(value)
    }
    .map_err(serialize_error)?;
    text.push(b'\n');
    if io_flow(out.write_all(&text))? == Flow::Closed {
        return Ok(Flow::Closed);
    }
    flush(out)
}

pub fn flush(out: &mut dyn Write) -> Result<Flow, CliError> {
    io_flow(out.flush())
}

fn io_flow(result: io::Result<()>) -> Result<Flow, CliError> {
    match result {
        Ok(()) => Ok(Flow::Continue),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(Flow::Closed),
        Err(e) => Err(CliError::other(format!(
            "could not write to standard output ({e}); check where the output is redirected"
        ))),
    }
}

fn serialize_error(e: serde_json::Error) -> CliError {
    CliError::other(format!("could not format the response as JSON ({e})"))
}

fn cell(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or_default();
            if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                f.to_string()
            }
        }
        other => other.to_string(),
    }
}

/// The items as aligned columns: the union of their (flattened) keys in
/// order of appearance, two spaces apart, trailing spaces trimmed.
pub fn table(items: &[Value]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let rows: Vec<Vec<(String, Value)>> = items.iter().map(flatten).collect();
    let mut columns: Vec<String> = Vec::new();
    for row in &rows {
        for (key, _) in row {
            if !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            columns
                .iter()
                .map(|c| {
                    row.iter()
                        .find(|(k, _)| k == c)
                        .map(|(_, v)| cell(v))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            cells
                .iter()
                .map(|r| r[i].chars().count())
                .chain([c.chars().count()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |values: Vec<&str>| {
        let padded: Vec<String> = values
            .iter()
            .zip(&widths)
            .map(|(v, w)| format!("{v:<w$}"))
            .collect();
        format!("{}\n", padded.join("  ").trim_end())
    };
    let mut out = line(columns.iter().map(String::as_str).collect());
    for row in &cells {
        out.push_str(&line(row.iter().map(String::as_str).collect()));
    }
    out
}

/// Top-level keys in order, with nested objects expanded one level
/// (`data.total_sleep_time`).
pub fn flatten(item: &Value) -> Vec<(String, Value)> {
    let Value::Object(map) = item else {
        return vec![("value".into(), item.clone())];
    };
    let mut out = Vec::new();
    for (key, value) in map {
        match value {
            Value::Object(inner) => {
                out.extend(inner.iter().map(|(k, v)| (format!("{key}.{k}"), v.clone())))
            }
            other => out.push((key.clone(), other.clone())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Failing(io::ErrorKind);

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(self.0.into())
        }
    }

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

    fn printed(format: Format, items: &[Value]) -> String {
        let mut out = Vec::new();
        let mut printer = Printer::new(format, &mut out);
        for item in items {
            let _ = printer.push(item.clone()).unwrap();
        }
        let _ = printer.finish().unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn json_lines_json_and_table() {
        let items = [json!({"a": 1}), json!({"a": 2})];
        assert_eq!(
            printed(Format::Json, &items),
            "[\n  {\n    \"a\": 1\n  },\n  {\n    \"a\": 2\n  }\n]\n"
        );
        assert_eq!(printed(Format::Jsonl, &items), "{\"a\":1}\n{\"a\":2}\n");
        assert_eq!(printed(Format::Table, &items), "a\n1\n2\n");
        assert_eq!(printed(Format::Jsonl, &[]), "");
        assert_eq!(printed(Format::Json, &[]), "[]\n");
        assert_eq!(printed(Format::Table, &[]), "");
    }

    #[test]
    fn json_lines_keep_the_keys_in_the_order_received() {
        let item: Value = serde_json::from_str(r#"{"z": 1, "a": {"y": 2, "b": 3}}"#).unwrap();
        assert_eq!(
            printed(Format::Jsonl, &[item]),
            "{\"z\":1,\"a\":{\"y\":2,\"b\":3}}\n"
        );
    }

    #[test]
    fn json_lines_are_flushed_at_the_end_of_each_batch() {
        let mut out = Recording::default();
        let mut printer = Printer::new(Format::Jsonl, &mut out);
        let _ = printer.push(json!(1)).unwrap();
        let _ = printer.push(json!(2)).unwrap();
        let _ = printer.end_batch().unwrap();
        let _ = printer.push(json!(3)).unwrap();
        let _ = printer.end_batch().unwrap();
        let _ = printer.finish().unwrap();
        assert_eq!(out.written, b"1\n2\n3\n");
        assert_eq!(out.flushed_at, [4, 6, 6]);
    }

    #[test]
    fn json_and_table_are_written_once_at_the_end() {
        for format in [Format::Json, Format::Table] {
            let mut out = Recording::default();
            let mut printer = Printer::new(format, &mut out);
            let _ = printer.push(json!({"a": 1})).unwrap();
            let _ = printer.end_batch().unwrap();
            let _ = printer.push(json!({"a": 2})).unwrap();
            let _ = printer.finish().unwrap();
            assert_eq!(out.flushed_at, [out.written.len()]);
        }
    }

    #[test]
    fn documents_are_pretty_only_when_asked() {
        let value = json!({"a": 1});
        let mut out = Vec::new();
        let _ = write_document(&mut out, &value, false).unwrap();
        assert_eq!(out, b"{\"a\":1}\n");
        let mut out = Vec::new();
        let _ = write_document(&mut out, &value, true).unwrap();
        assert_eq!(out, b"{\n  \"a\": 1\n}\n");
    }

    #[test]
    fn a_closed_pipe_stops_quietly_and_other_errors_fail() {
        let mut closed = Failing(io::ErrorKind::BrokenPipe);
        assert_eq!(write_line(&mut closed, &json!(1)).unwrap(), Flow::Closed);
        assert_eq!(
            write_document(&mut closed, &json!(1), false).unwrap(),
            Flow::Closed
        );
        assert_eq!(flush(&mut closed).unwrap(), Flow::Closed);
        let printer = Printer::new(Format::Json, &mut closed);
        assert_eq!(printer.finish().unwrap(), Flow::Closed);
        let mut full = Failing(io::ErrorKind::StorageFull);
        let err = write_line(&mut full, &json!(1)).unwrap_err();
        assert_eq!(err.exit_code(), 1);
        assert!(err.to_string().contains("standard output"), "{err}");
    }

    #[test]
    fn flattens_one_level_of_nesting() {
        let item = json!({"date": "2026-11-17", "data": {"total_sleep_time": 25200, "hr": {"min": 50}}, "tags": [1, 2]});
        let keys: Vec<_> = flatten(&item)
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        assert_eq!(
            keys,
            [
                "date=\"2026-11-17\"",
                "data.total_sleep_time=25200",
                "data.hr={\"min\":50}",
                "tags=[1,2]"
            ]
        );
        assert_eq!(flatten(&json!(5)), [("value".to_owned(), json!(5))]);
    }

    #[test]
    fn table_aligns_the_union_of_columns() {
        let items = [
            json!({"date": "2026-11-16", "weight": 68.4}),
            json!({"date": "2026-11-17", "weight": 68.0, "fat_ratio": 18.5}),
        ];
        assert_eq!(
            table(&items),
            "date        weight  fat_ratio\n2026-11-16  68.4\n2026-11-17  68.0    18.5\n"
        );
        assert_eq!(table(&[]), "");
    }

    #[test]
    fn cells_show_strings_bare_null_empty_and_whole_floats_with_a_decimal() {
        assert_eq!(cell(&json!("x")), "x");
        assert_eq!(cell(&Value::Null), "");
        assert_eq!(cell(&json!(3.0)), "3.0");
        assert_eq!(cell(&json!(3)), "3");
        assert_eq!(cell(&json!(0.25)), "0.25");
        assert_eq!(cell(&json!(true)), "true");
        assert_eq!(cell(&json!([1])), "[1]");
    }
}
