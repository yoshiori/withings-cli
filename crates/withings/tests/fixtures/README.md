# Test fixtures

Response bodies (the envelope's `body`) used by `tests/fixtures.rs` and
`tests/endpoints.rs`. **Every file is hand-written with fake values**; none
was recorded from the Withings API, and nothing here comes from a real
account.

They were built from two sources:

- the schemas and `example` values of `spec/openapi.yaml` (downloaded
  2026-12-06), for the fields and their types;
- the shapes the `withings` CLI's unit tests encoded before the library
  existed (`crates/withings-cli/src/{measure,sleep_detail,intraday}.rs`),
  which follow what the API really sent: for example that `v2/sleep get`'s
  `series` is an array (the spec says object) and that Apple Health data
  carries `model` / `model_id` such as `HealthKit step Apple Watch tracker`.

Keys are deliberately not in the struct's field order, some numbers are
integers where the spec says `number`, and some keys are unknown to the
models, so that the round-trip tests check key order, number form and
`extra()`.

| File | Request | Built from |
|---|---|---|
| `measure_getmeas.json` | `measure getmeas` | `measuregrp_object` / `measure_object` examples (group 12); group 11 is the CLI test's goal group, with keys reordered and an unknown `is_inconclusive`. Measure type 999 is unknown on purpose. |
| `measure_getactivity.json` | `v2/measure getactivity` | `activity_object` examples; the second day has `deviceid: null` and `steps: 0`. |
| `sleep_getsummary.json` | `v2/sleep getsummary` | `sleep_summary_object` examples and a few `data` fields, including `night_events` as in the spec's description. |
| `measure_getworkouts.json` | `v2/measure getworkouts` | `workout_object` examples and a few `data` fields. |
| `sleep_get.json` | `v2/sleep get` | The CLI test's Apple Health segment (with a second `hr` sample), a segment shaped like the spec's example (`Aura Sensor V2`, `hr`, `rr`, `snoring`, `sdnn_1`), and a segment with `state` 5, which this crate keeps `Unknown`. |
| `measure_getintradayactivity.json` | `v2/measure getintradayactivity` | The CLI test's two Apple Health samples and one sample with every field the spec lists. |
