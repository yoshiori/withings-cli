# Golden files

The exact output of the `withings` CLI as it was before it was rebuilt on
the `withings` library, for fake Withings responses. The rebuilt CLI must
print the same bytes: `tests/golden.rs` serves each `input.json` from a mock
server, runs the built binary and compares.

**Never regenerate these files from the rebuilt CLI.** They pin what the
pre-library implementation printed, which is what the tools reading the
CLI's output (such as a `withings-pull` script writing
`measurements.jsonl`, `sleep/<day>.jsonl` and `intraday/<day>.jsonl`)
were written against.

## How they were produced

At the commit that added this directory, the old implementation still lived
in `crates/withings-cli/src/` (blocking `reqwest`, `chrono`). Its test
module `src/golden.rs` read each `input.json`, fed the bodies through the
same pure functions and glue as `main` (`api::page_items` for paging,
`params::{timestamp_params, ymd_params, day_windows, parse_pairs}` for the
requests, `measure::to_records`, `sleep_detail::segments`, `intraday::rows`
and `output::render`) in the +09:00 offset of Asia/Tokyo, and wrote the
results with:

```sh
UPDATE_GOLDEN=1 cargo test -p withings-cli golden
```

Every value is fake: the bodies were hand-written from the shapes the
library's fixtures (`crates/withings/tests/fixtures/`) and the old CLI's
unit tests use. Nothing was recorded from the Withings API.

## Files

Each directory is one command line:

- `input.json`: `args` (the command line without `-f`) and `bodies`, the
  response bodies (the envelope's `body`) in request order: one per page for
  paged commands, one per day for `sleep-detail` and `intraday`, one for
  `raw`.
- `requests.json`: the service and the exact form (in order, `action`
  first) of each request the old CLI sent for those bodies.
- `jsonl.out`, `json.out`, `table.out`: the exact stdout of the command with
  `-f jsonl`, `-f json` and `-f table`. For `raw`, these are the outputs of
  an explicit `-f`, where the body is printed as a single item.

| Directory | Command | What it covers |
|---|---|---|
| `measure-all` | `measure --all --category all` | The `withings-pull` invocation. Two pages; several types per group, an unknown meastype (999) and a kept-unknown one (182), a goal group, values that need rounding (29e-2, 116e-2, 5555e-2, 1001e-3), a positive unit, the same type twice in a group, two groups at the same instant (ordered by `grpid`), groups out of date order. |
| `measure-types` | `measure --types weight,fat_ratio,76 --since --until --lastupdate` | Unix dates of local days, `lastupdate`, named and numeric types, `category=1`. |
| `measure-empty` | `measure` | No group; the defaults `meastypes=1` and `category=1`, no dates. |
| `sleep-detail` | `sleep-detail --since 2026-11-17 --until 2026-11-18 --fields hr,rr,snoring` | Two noon-to-noon days; overlapping Apple Watch and Oura segments, a segment returned by both days, an unknown state, a missing state and `model_id`, `hr`/`rr`/`snoring`/`sdnn_1` data, a non-object item. |
| `sleep-detail-one-day` | `sleep-detail --since 2026-11-17 --until 2026-11-17` | The `withings-pull` invocation: one day. |
| `intraday` | `intraday --since 2026-11-17 --until 2026-11-19` | Three days, one of them empty; keys out of time order, mixed fields per sample, a sample that is not an object. |
| `intraday-one-day` | `intraday --since 2026-11-17 --until 2026-11-17 --fields steps,heart_rate` | The `withings-pull` invocation: one day. |
| `activity` | `activity --since --until --fields` | Two pages; an item whose `model` is a number and `modelid` a string (printed as received). |
| `sleep` | `sleep --since --until` | Summaries with nested `data`, including `night_events` and a float written as `5400.0`. |
| `workouts` | `workouts --lastupdate 1794000000` | Only `lastupdate` (no dates sent); two pages with nested `data`. |
| `raw` | `raw measure getmeas meastypes=1,6 category=1` | The body printed as one item with an explicit `-f`. |
