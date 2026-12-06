//! Checks the typed endpoints and models against `spec/openapi.yaml`
//! (outside the crate, so this only runs from the repository; a packaged
//! copy of the crate skips it, see [`load_spec`]).
//!
//! The Withings spec describes responses loosely: no property is marked
//! required, `v2/sleep get` calls its array of segments an object, and the
//! measure types and sleep states are Markdown tables inside descriptions.
//! So, as far as the spec supports it:
//!
//! - each implemented operation exists at its service URL, takes its
//!   `action`, accepts every parameter this crate sends, and has the list
//!   key in its response body;
//! - each model's fields are properties of its schema, and an instance
//!   synthesized from the schema (every property, with a value of its type)
//!   parses, keeps the unmodelled properties in `extra()`, and writes back
//!   exactly as synthesized;
//! - the `meastype` and sleep `state` tables equal the known codes of
//!   [`MeasureType`] and [`SleepState`], apart from the codes listed in
//!   [`KEPT_UNKNOWN`].
//!
//! It is a unit test, not in `tests/`, because it reads the crate-private
//! field and code lists the models generate.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use yaml_rust2::{Yaml, YamlLoader};

use crate::models::{
    Activity, IntradaySample, Measure, MeasureGroup, MeasureType, SleepSegment, SleepState,
    SleepSummary, Workout,
};

/// Codes the spec documents that this crate keeps `Unknown` on purpose:
/// naming them would change the names the `withings` CLI prints. Each is
/// explained on its enum.
const KEPT_UNKNOWN: &[(&str, &[i64])] = &[("meastype", &[182, 302, 303]), ("state", &[4, 5, 15])];

/// Parameters this crate sends that the spec does not list, with the reason.
const PARAMETERS_NOT_IN_SPEC: &[(&str, &str, &str)] = &[(
    "sleepv2-getsummary",
    "offset",
    "the response announces more pages with `more` / `offset`, and the next page \
     can only be asked for with `offset` (as for getactivity and getworkouts)",
)];

/// The implemented operations: operationId, service, action, the parameters
/// sent, and the list key of the body (`None` for one request per day).
type Operation = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    Option<&'static str>,
);

const OPERATIONS: &[Operation] = &[
    (
        "measure-getmeas",
        "measure",
        "getmeas",
        &[
            "startdate",
            "enddate",
            "lastupdate",
            "meastypes",
            "category",
            "offset",
        ],
        Some("measuregrps"),
    ),
    (
        "measurev2-getactivity",
        "v2/measure",
        "getactivity",
        &[
            "startdateymd",
            "enddateymd",
            "lastupdate",
            "data_fields",
            "offset",
        ],
        Some("activities"),
    ),
    (
        "sleepv2-getsummary",
        "v2/sleep",
        "getsummary",
        &[
            "startdateymd",
            "enddateymd",
            "lastupdate",
            "data_fields",
            "offset",
        ],
        Some("series"),
    ),
    (
        "measurev2-getworkouts",
        "v2/measure",
        "getworkouts",
        &[
            "startdateymd",
            "enddateymd",
            "lastupdate",
            "data_fields",
            "offset",
        ],
        Some("series"),
    ),
    (
        "sleepv2-get",
        "v2/sleep",
        "get",
        &["startdate", "enddate", "data_fields"],
        None,
    ),
    (
        "measurev2-getintradayactivity",
        "v2/measure",
        "getintradayactivity",
        &["startdate", "enddate", "data_fields"],
        None,
    ),
];

const BASE_URL: &str = "https://wbsapi.withings.net/";

// --- Loading the spec --------------------------------------------------------

/// Cargo adds this file to every package it builds, so its presence means
/// the crate is a packaged copy (a crates.io download, or `cargo package`'s
/// verification), not the repository.
const PACKAGED_MARKER: &str = "Cargo.toml.orig";

/// The spec, or `None` in a packaged copy of the crate: the spec is
/// Withings' document and is not shipped in the package, so the checks run
/// only from the repository. There a missing spec fails the test.
fn load_spec() -> Option<Value> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir.join("../../spec/openapi.yaml");
    if !path.exists() && manifest_dir.join(PACKAGED_MARKER).exists() {
        eprintln!("spec/openapi.yaml is not in the package; the spec checks run in the repository");
        return None;
    }
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let mut docs = YamlLoader::load_from_str(&text).unwrap();
    assert_eq!(docs.len(), 1, "expected one YAML document");
    Some(to_json(docs.remove(0)))
}

/// YAML to JSON; non-string keys (such as the response code `200`) become
/// strings.
fn to_json(yaml: Yaml) -> Value {
    match yaml {
        Yaml::Real(text) => json!(text.parse::<f64>().unwrap()),
        Yaml::Integer(n) => json!(n),
        Yaml::String(s) => Value::String(s),
        Yaml::Boolean(b) => Value::Bool(b),
        Yaml::Array(items) => Value::Array(items.into_iter().map(to_json).collect()),
        Yaml::Hash(hash) => Value::Object(
            hash.into_iter()
                .map(|(k, v)| {
                    let key = match k {
                        Yaml::String(s) => s,
                        Yaml::Integer(n) => n.to_string(),
                        other => panic!("unexpected key {other:?}"),
                    };
                    (key, to_json(v))
                })
                .collect(),
        ),
        Yaml::Null => Value::Null,
        other => panic!("unsupported YAML node {other:?}"),
    }
}

/// The path key and the `post` operation with this operationId.
fn operation<'a>(spec: &'a Value, id: &str) -> (&'a str, &'a Value) {
    spec["paths"]
        .as_object()
        .unwrap()
        .iter()
        .find_map(|(path, item)| {
            let op = &item["post"];
            (op["operationId"] == id).then_some((path.as_str(), op))
        })
        .unwrap_or_else(|| panic!("operation {id} is not in the spec"))
}

fn parameter<'a>(op: &'a Value, name: &str) -> Option<&'a Value> {
    op["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
}

fn response_body(op: &Value) -> &Value {
    &op["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["body"]
}

/// Resolves a `$ref` to `#/components/schemas/...`.
fn resolve<'a>(spec: &'a Value, schema: &'a Value) -> &'a Value {
    match schema["$ref"].as_str() {
        Some(reference) => {
            let name = reference.strip_prefix("#/components/schemas/").unwrap();
            &spec["components"]["schemas"][name]
        }
        None => schema,
    }
}

/// The codes of a Markdown table `|<code> | <description>|` in a description.
fn table_codes(description: &str) -> BTreeSet<i64> {
    description
        .lines()
        .filter_map(|line| {
            let cell = line.trim().strip_prefix('|')?.split('|').next()?.trim();
            cell.parse().ok()
        })
        .collect()
}

// --- Synthesizing instances --------------------------------------------------

/// An object with every property of `schema`, each with a value of its type.
fn synthesize(spec: &Value, schema: &Value) -> Value {
    let schema = resolve(spec, schema);
    match schema["type"].as_str() {
        Some("object") => Value::Object(
            schema["properties"]
                .as_object()
                .map(|props| {
                    props
                        .iter()
                        .map(|(k, v)| (k.clone(), synthesize(spec, v)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        Some("array") => match schema.get("items") {
            Some(items) => json!([synthesize(spec, items)]),
            None => json!([]),
        },
        Some("integer") => json!(1),
        Some("number") => json!(1.5),
        Some("boolean") => json!(true),
        // Dates use the example, which is a real date.
        Some("string") => schema
            .get("example")
            .filter(|e| e.is_string())
            .cloned()
            .unwrap_or_else(|| json!("text")),
        other => panic!("unexpected schema type {other:?}"),
    }
}

/// Parses a synthesized instance of `schema` as `T`: the modelled fields
/// must be properties of the schema, the other properties must land in
/// `extra()`, and writing it back must give the instance.
fn check_model<T>(
    spec: &Value,
    schema: &Value,
    fields: &[&str],
    extra: fn(&T) -> &Map<String, Value>,
) where
    T: DeserializeOwned + Serialize,
{
    let instance = synthesize(spec, schema);
    let properties: BTreeSet<&str> = instance
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for field in fields {
        assert!(
            properties.contains(field),
            "`{field}` is not in the spec's schema {schema}"
        );
    }
    let parsed: T = serde_json::from_value(instance.clone())
        .unwrap_or_else(|e| panic!("the synthesized {instance} does not parse: {e}"));
    let extra_keys: BTreeSet<&str> = extra(&parsed).keys().map(String::as_str).collect();
    let unmodelled: BTreeSet<&str> = properties
        .iter()
        .copied()
        .filter(|p| !fields.contains(p))
        .collect();
    assert_eq!(extra_keys, unmodelled);
    assert_eq!(
        serde_json::to_string(&parsed).unwrap(),
        instance.to_string()
    );
}

// --- The checks --------------------------------------------------------------

#[test]
fn every_implemented_operation_is_in_the_spec_with_its_parameters() {
    let Some(spec) = load_spec() else { return };
    for (id, service, action, sent, list_key) in OPERATIONS {
        let (path, op) = operation(&spec, id);
        assert_eq!(path.trim(), format!("{BASE_URL}{service}"), "{id}");
        let action_param = parameter(op, "action").unwrap();
        assert!(
            action_param["description"]
                .as_str()
                .unwrap()
                .contains(&format!("```{action}```")),
            "{id} does not take action {action}"
        );
        for name in *sent {
            let excused = PARAMETERS_NOT_IN_SPEC
                .iter()
                .any(|(op_id, param, _)| op_id == id && param == name);
            assert!(
                parameter(op, name).is_some() || excused,
                "{id} has no parameter `{name}`"
            );
            assert!(
                !(parameter(op, name).is_some() && excused),
                "{id} now lists `{name}`; remove it from PARAMETERS_NOT_IN_SPEC"
            );
        }
        if let Some(list_key) = list_key {
            let body = response_body(op);
            assert!(
                body["properties"].get(*list_key).is_some(),
                "{id} has no `{list_key}` in its body"
            );
        }
    }
}

#[test]
fn the_meastype_table_equals_the_known_measure_types() {
    let Some(spec) = load_spec() else { return };
    let (_, op) = operation(&spec, "measure-getmeas");
    let table = table_codes(
        parameter(op, "meastype").unwrap()["description"]
            .as_str()
            .unwrap(),
    );
    let known: BTreeSet<i64> = MeasureType::KNOWN.iter().map(|(id, _)| *id).collect();
    let kept_unknown: BTreeSet<i64> = KEPT_UNKNOWN[0].1.iter().copied().collect();
    assert!(known.is_disjoint(&kept_unknown));
    assert_eq!(table, &known | &kept_unknown);
}

#[test]
fn the_sleep_state_table_equals_the_known_states() {
    let Some(spec) = load_spec() else { return };
    let (_, op) = operation(&spec, "sleepv2-get");
    let state = &response_body(op)["properties"]["series"]["properties"]["state"];
    let table = table_codes(state["description"].as_str().unwrap());
    let known: BTreeSet<i64> = SleepState::KNOWN.iter().map(|(id, _)| *id).collect();
    let kept_unknown: BTreeSet<i64> = KEPT_UNKNOWN[1].1.iter().copied().collect();
    assert!(known.is_disjoint(&kept_unknown));
    assert_eq!(table, &known | &kept_unknown);
}

#[test]
fn the_measure_categories_are_the_documented_ones() {
    let Some(spec) = load_spec() else { return };
    let (_, op) = operation(&spec, "measure-getmeas");
    let description = parameter(op, "category").unwrap()["description"]
        .as_str()
        .unwrap();
    assert!(
        description.contains("```1``` for real measures"),
        "{description}"
    );
    assert!(
        description.contains("```2``` for user objectives"),
        "{description}"
    );
}

#[test]
fn models_match_their_schemas() {
    let Some(spec) = load_spec() else { return };
    let schemas = &spec["components"]["schemas"];
    check_model::<MeasureGroup>(
        &spec,
        &schemas["measuregrp_object"],
        MeasureGroup::FIELDS,
        MeasureGroup::extra,
    );
    check_model::<Measure>(
        &spec,
        &schemas["measure_object"],
        Measure::FIELDS,
        Measure::extra,
    );
    check_model::<Activity>(
        &spec,
        &schemas["activity_object"],
        Activity::FIELDS,
        Activity::extra,
    );
    check_model::<SleepSummary>(
        &spec,
        &schemas["sleep_summary_object"],
        SleepSummary::FIELDS,
        SleepSummary::extra,
    );
    check_model::<Workout>(
        &spec,
        &schemas["workout_object"],
        Workout::FIELDS,
        Workout::extra,
    );

    let (_, get) = operation(&spec, "sleepv2-get");
    // The spec calls `series` an object; its properties are those of one segment.
    let segment = &response_body(get)["properties"]["series"];
    check_model::<SleepSegment>(&spec, segment, SleepSegment::FIELDS, SleepSegment::extra);

    let (_, intraday) = operation(&spec, "measurev2-getintradayactivity");
    let sample = &response_body(intraday)["properties"]["series"]["properties"]["$timestamp"];
    check_model::<IntradaySample>(&spec, sample, IntradaySample::FIELDS, IntradaySample::extra);
}
