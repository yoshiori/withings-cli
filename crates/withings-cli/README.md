# withings-cli

Command-line client for the [Withings API](https://developer.withings.com/),
installed as the `withings` binary and built on the
[`withings`](https://crates.io/crates/withings) library. It prints body
measurements (weight, body fat, blood pressure, ...), daily activity, sleep
summaries and stages, workouts, minute-level activity and any other call as
JSON Lines, JSON or a table, for `jq`, scripts and scheduled jobs, and keeps
a local copy of it all with `withings sync`.

This is an unofficial project and is not affiliated with Withings.

## Install

```sh
cargo install withings-cli
```

This installs the `withings` binary into `~/.cargo/bin`. It needs Rust 1.89
or later.

## Setup

Withings' API is reached through an application that you register yourself;
`withings` then logs you in with it.

1. **Register an application** on the
   [Withings developer dashboard](https://developer.withings.com/dashboard/).
   - Choose **Europe Cloud**: it is the public API and needs no contract
     (US Cloud is contract-only).
   - Callback URL: a **public `https://` URL** of any page you control, such
     as `https://<you>.github.io/`. Withings fetches the callback URL when
     you register it, so `http://localhost` URLs are refused. The page only
     has to load; `withings` never reads it. After you approve access, the
     browser lands there with `?code=...&state=...` in the address bar, and
     you paste that address into `withings login --manual`.
   - Note the client ID and the client secret.
2. **Write the credentials** to `~/.config/withings/client.env` (or
   `$XDG_CONFIG_HOME/withings/client.env`) and make it readable only by you:

   ```sh
   WITHINGS_CLIENT_ID=your-client-id
   WITHINGS_CLIENT_SECRET=your-client-secret
   WITHINGS_REDIRECT_URI=https://<you>.github.io/   # the callback URL you registered
   ```

   ```sh
   chmod 600 ~/.config/withings/client.env
   ```

   The file holds `KEY=value` lines, `#` comments and optionally quoted
   values; a line that is none of these is an error naming its line number
   (not its content). Environment variables of the same names take
   precedence. If other users can read or write the file, commands that read
   it print a warning. `WITHINGS_REDIRECT_URI` defaults to
   `http://localhost:8765/callback`, which Withings will not register, so set
   it.
3. **Log in** once:

   ```sh
   withings login --manual
   ```

   Open the printed URL, allow access, and paste the address the browser was
   sent to **within 30 seconds**: that is how long Withings' authorization
   code lives. The tokens are stored in `tokens.json` next to `client.env`
   and refreshed automatically.

## Commands

```text
withings [-f jsonl|json|table] <command>
```

`withings --help` and `withings <command> --help` describe every option.

### `login` (alias `auth`)

```sh
withings login --manual                         # paste the redirect
withings login --scopes user.info,user.metrics  # fewer scopes
withings login                                  # receive the redirect on 127.0.0.1
```

Opens Withings' authorization page with a random `state` and exchanges the
code for tokens at once. Without `--scopes`, `user.info,user.metrics,user.activity`
is requested; a scope name this version does not know is requested as it is,
with a warning.

**`--manual`** prints the URL and reads the address the browser was sent to
from standard input (the page itself may fail to load; only its address
matters). A partial copy that still holds the code and the `state`, such as
`<code>&state=...`, is accepted. A redirect whose `state` does not match is
refused, error redirects included.

Without `--manual`, `login` listens on `127.0.0.1` at the redirect URI's
port and path, which only works when `WITHINGS_REDIRECT_URI` is an
`http://localhost` or `http://127.0.0.1` URL (for example behind a public
HTTPS proxy you run); with any other redirect URI it fails and points to
`--manual`. It opens the browser unless `WITHINGS_NO_BROWSER` is set.
`--port` listens on another port than the redirect URI's (for port
forwarding), and `--timeout` (default 300 seconds) bounds the wait. The port
must be free: `login` fails before showing the URL otherwise.

Tokens are refreshed five minutes before they expire. Access tokens last 3
hours, and Withings rotates the refresh token on every refresh, so the new
tokens are saved before they are used; processes sharing `tokens.json`
refresh one at a time. A `tokens.json` written by earlier versions keeps
working.

### `logout`

```sh
withings logout
```

Deletes `tokens.json` and its `.lock` file. It does not revoke the login at
Withings (that call needs a signed request this tool does not make); to
revoke it, remove the application's access in your Withings account
settings.

### `measure`

```sh
withings measure                                     # weight, the whole history
withings measure --types weight,fat_ratio,76 --since 2026-11-01 -f table
withings measure --all --category all                # every type, real and goals
withings measure --all --lastupdate 1794000000       # changed since a Unix time
```

Body measurements (`measure getmeas`), one object per measure group: `date`
(local time), `grpid`, `category` (`real` or `goal`), then one key per
measure type with its value scaled:

```text
{"date":"2026-11-17T08:00:00+09:00","grpid":5001,"category":"real","fat_ratio":18.5,"muscle_mass":53.0,"weight":68.45}
```

```text
date                       grpid  category  fat_ratio  muscle_mass  weight
2026-11-17T08:00:00+09:00  5001   real      18.5       53.0         68.45
```

- `--types` takes names or ids (default `weight`); `--all` asks for every
  type. Names follow the meastype table of Withings' OpenAPI document
  (`weight`, `fat_ratio`, `fat_mass`, `muscle_mass`, `bone_mass`,
  `hydration`, `heart_pulse`, `systolic_bp`, `diastolic_bp`, ...). A type without
  a name is printed as `type_<id>`.
- `--category` is `real` (default), `goal` (goals typed in the app) or
  `all`.
- `--since` / `--until` are sent only when given, so without them the whole
  history is printed. `--lastupdate` returns only groups created or changed
  after that Unix time.

### `activity`, `sleep`, `workouts`

```sh
withings activity --since 2026-11-01 -f table   # steps, distance, calories per day
withings sleep                                  # nightly summaries, the last 7 days
withings workouts --since 2026-11-01 --fields calories,steps
withings sleep --lastupdate 1794000000          # only what changed, no days sent
```

Daily activity (`v2/measure getactivity`), nightly sleep summaries
(`v2/sleep getsummary`) and workouts (`v2/measure getworkouts`) of Withings
devices, following every page. Each item is printed with every key
Withings sent, in its order. `--fields` sets `data_fields` (see the Withings
API reference). `--lastupdate` alone (without `--since` and `--until`) sends
no days. `activity` sends the range as given: keep it to a year or less, since
Withings answers a much longer range with two differing items per day
(`withings sync` asks 180 days at a time for this reason).

### `sleep-detail` and `intraday`: Apple Health data

Data synced in from Apple Health (HealthKit) does **not** appear in the
daily summaries behind `activity` and `sleep`; Withings returns them empty
for it. These two commands read it:

```sh
withings sleep-detail --since 2026-11-16 --fields hr,rr
withings intraday --since 2026-11-17 --until 2026-11-17 --fields steps,heart_rate
```

- `sleep-detail` (`v2/sleep get`) prints one object per sleep stage:
  `start`, `end` (local time), `state` (`awake`, `light`, `deep`, `rem`,
  `state_<id>` for an unnamed code, `null` if absent), then the other keys
  as sent (`model`, `model_id`, the requested `--fields`). A day is the
  night that ends on it, from noon the day before to noon. A segment
  returned twice is printed once, oldest first. Several sources (a watch
  and a ring, say) can cover the same night, so group by `model_id` before
  adding durations up.
- `intraday` (`v2/measure getintradayactivity`) prints one object per
  instant: `time` (local time), then the sample as sent (`steps`,
  `heart_rate`, `calories`, `model`, ...).

```text
{"start":"2026-11-17T00:26:00+09:00","end":"2026-11-17T00:40:00+09:00","state":"light","model":"HealthKit step Apple Watch tracker","hr":{"1794842800":58,"1794843100":56},"model_id":1058,"hash_deviceid":null}
{"time":"2026-11-17T01:01:00+09:00","heart_rate":63,"model":"HealthKit other step tracker","model_id":1059,"deviceid":null}
```

Both make one request per day, because Withings truncates long ranges.

### `raw`

```sh
withings raw v2/sleep getsummary startdateymd=2026-11-01 enddateymd=2026-11-07
withings raw measure getmeas meastypes=1,6 category=1
```

Calls any action of any service (`https://wbsapi.withings.net/<service>`)
with the given `key=value` form parameters and prints the response's
`body` as one JSON document, pretty on a terminal and compact otherwise.
With `-f`, the body is printed as a single item in that format. The service
is a name such as `measure` or `v2/sleep`; `action` is not accepted as a
parameter.

### `sync`

```sh
withings sync --out ~/withings --since 2026-01-01   # first run: activity and workouts from --since
withings sync --out ~/withings                      # later runs: what is new
withings sync --out ~/withings --quiet              # silent unless something fails
withings sync --out ~/withings --only sleep,intraday --since 2026-09-01   # backfill
withings sync --out ~/withings --days 7             # refetch a week of sleep and intraday
```

Keeps a local copy of your Withings data for other tools to read. Nothing is
printed on stdout; stderr gets one line per part and a summary:

```text
withings: measurements: 3043 groups, file written
withings: sleep: 3 days fetched, 1 written, 1 unchanged, 1 without data
withings: intraday: 3 days fetched, 2 written, 1 unchanged, 0 without data
withings: activity: 8 fetched, 1 new, 1 updated, 0 removed, 120 total
withings: workouts: 2 fetched, 0 new, 0 updated, 35 total
withings: synced 5 parts into /home/me/withings
```

**Files** (`--only` takes the part names):

| Part | File | Content | Sorted by |
| --- | --- | --- | --- |
| `measurements` | `<out>/measurements.jsonl` | exactly what `withings measure --all --category all -f jsonl` prints | the command's order (time, then `grpid`) |
| `sleep` | `<out>/sleep/YYYY-MM-DD.jsonl` | exactly what `withings sleep-detail --since D --until D -f jsonl` prints: the night ending on that day (noon to noon) | the command's order |
| `intraday` | `<out>/intraday/YYYY-MM-DD.jsonl` | exactly what `withings intraday --since D --until D -f jsonl` prints | the command's order |
| `activity` | `<out>/activity.jsonl` | one line per item of `v2/measure getactivity` (one day of one device) | `date`, then the order Withings sent |
| `workouts` | `<out>/workouts.jsonl` | one line per workout `id` of `v2/measure getworkouts` | `date`, `startdate`, then `id` |

The first three are byte for byte the output of those commands (they
replace a script that ran them), so anything written against that output
reads them unchanged. `activity` and `workouts` lines are items as Withings
sent them, written as the `activity` and `workouts` commands print them:
compact JSON with the keys in the order received (numbers as serde_json
writes them, so `1.10` becomes `1.1`).

**What each run fetches:**

- `measurements`: the whole history, every run, replacing the file, so
  weigh-ins edited or deleted in the app show up. An empty history is
  treated as a failure and the file is kept.
- `sleep` and `intraday`: the last `--days` days (default 3, since a watch
  can sync to Apple Health hours late) through today, one request per day
  and part. `--since` reaches back further (backfill). A day without data
  writes nothing and leaves an existing file for that day alone. Each day is
  written as soon as it is fetched, so an interrupted backfill keeps the days
  it finished.
- `activity` and `workouts`: on the first run (no file yet) from `--since`,
  which is then required, through today. Later runs fetch from 7 days before
  the newest stored `date` through today, because Withings revises recent
  days; a part that was synced without data refetches the 7 days before
  today. `--since` on a later run only moves the start earlier.
- `activity` is fetched 180 days per request, oldest first, and merged once
  every window has arrived (a failing window fails the part and writes
  nothing): asked for a much longer range, Withings answers with two
  differing items per day, neither of them what a shorter request returns.
  `workouts` are fetched in one range (they merge by `id`, so nothing can
  pile up).
- A first run of `activity` or `workouts` without `--since` fails that part
  (reported, exit status 1) while the other parts sync. When every selected
  part needs `--since`, the whole command is an invalid argument (exit
  status 2) and nothing is requested.
- "Today" and the day boundaries are those of the local time zone.

**Merging:** a fetched workout replaces the stored one with the same `id`;
stored workouts that were not fetched stay. Activity has no such key (several
devices can report the same day), so inside the requested days the response
replaces every stored line, and a day Withings no longer returns disappears;
lines of other days stay. Activity items dated outside the requested days are
left out (a later run that requests their day stores them). Stored lines that
are kept stay byte for byte. A stored line that does not parse, or lacks its
`date` (activity) or integer `id` (workouts), is an error naming the file and
line number; the file is left as it is and the line is never dropped: fix or
delete it. A run against unchanged data rewrites no file.

**Safety:**

- Every file is written to a temporary file in the same directory, flushed to
  disk and renamed over the old one, and only when its bytes change. Readers
  always see a complete file, old or new; a reader that has the old file open
  keeps reading the old file. Temporary files (`.<name>.<pid>.tmp`) left by a
  crash are deleted by the next run and never read as data.
- A run holds an exclusive lock on `<out>/.withings-sync.lock`. A second run
  started meanwhile fails at once (exit status 1) instead of waiting.
- A part that fails (an API error, a corrupt stored line, an empty
  measurement history) is reported, its files are left as they were (days
  already written by `sleep` or `intraday` stay), and the other parts still
  sync; the exit status is then 1.
- Withings' rate limit (status 601), or a missing or rejected login, stops
  the run, since the other parts would fail the same way.
- Modes: directories that `sync` creates are 0700. Every file it writes is
  written as a new file with mode 0600, so a replaced file is 0600 too,
  whatever mode the old one had. A directory that already exists keeps its
  mode, and a file that is not rewritten keeps its mode. If another user
  must read the files, give that user access through the directory you
  create (and note that files become 0600 as they are rewritten).

**Running it** from a systemd user timer, every 3 hours:

```ini
# ~/.config/systemd/user/withings-sync.service
[Service]
Type=oneshot
ExecStart=%h/.cargo/bin/withings sync --out %h/withings --quiet

# ~/.config/systemd/user/withings-sync.timer
[Timer]
OnCalendar=0/3:00
Persistent=true

[Install]
WantedBy=timers.target
```

Run it once by hand with `--since` first, so that `activity` and `workouts`
have a start, then `systemctl --user enable --now withings-sync.timer`.
Mind the rate limit: a run makes one request per page of `measurements` and
`workouts`, one per 180 days (and page) of `activity`, and one per day of
`sleep` and of `intraday` (6 with the default 3 days). A long backfill with
`--since` makes many: `--only activity,workouts --since 2015-01-01` is
about 25 requests for activity plus the pages of workouts, and `sleep` and
`intraday` take two per day, so backfill those with `--only` in shorter
spans. If it stops at status 601, run it again later: the sleep and intraday
days it wrote are kept, and activity and workouts start over.

**Reading the files:** open a file and read it to the end; files are
replaced, never appended to or edited in place, so what you read is always
one complete version, even while a sync runs. Do not write into the
directory, and ignore names that start with a dot (the lock and temporary
files). For example, the latest weight, and last night's sleep stages:

```sh
jq -s 'map(select(.weight)) | last | {date, weight}' ~/withings/measurements.jsonl
jq -c '{start, end, state}' ~/withings/sleep/2026-12-06.jsonl
```

### Days

`--since` and `--until` are days written exactly `YYYY-MM-DD` in the local
time zone, both included. `activity`, `sleep`, `workouts`, `sleep-detail`
and `intraday` need both ends: `--until` defaults to today and `--since` to
6 days before `--until`, so the default is the last 7 days, today included.
`measure` sends only the days given. A `--since` after `--until` is an
invalid argument.

## Output

- **`-f jsonl`** (the default): one compact JSON object per line (JSON
  Lines), written as the data arrives, after each page or day. A command
  that fails on a later page has already printed the earlier ones (and
  exits with status 1).
- **`-f json`**: one pretty-printed JSON array, printed when everything is
  fetched.
- **`-f table`**: aligned columns, printed when everything is fetched;
  nested objects become dotted columns (`hr.1794842800`).
- Items are printed with their keys in the order Withings sent them.
  Numbers are written back by serde_json, so a value sent as `1.10` is
  printed as `1.1`.
- Data goes to stdout only. Prompts, warnings and errors go to stderr as
  `withings: <what happened>; <what to do>`, for example:

  ```text
  withings: not logged in, or the Withings login has expired (...); run `withings login`
  ```

- Closing the pipe early (`withings measure | head`) is not an error: output
  stops quietly with exit status 0.
- Tokens, the client secret and the authorization code are never printed.

**Exit status:** 0 on success; 1 on a failure (a request, the network, a
missing or expired login, a file); 2 on invalid arguments (an unknown option,
a malformed date, `--since` after `--until`, an unknown measure type, a
`raw` parameter that is not `key=value`, an invalid `raw` service or
action).

## Rate limit

Withings allows about one polling request per user every 10 minutes and
answers status 601 beyond that. `withings` does not retry: it exits with
status 1 and says so. For scheduled jobs, pass `--lastupdate` with the time
of the previous run to fetch only what changed.

## Files

| File | Written by | Mode |
| --- | --- | --- |
| `~/.config/withings/client.env` | you | 0600 (a warning otherwise) |
| `~/.config/withings/tokens.json` | `login`, token refresh | 0600 |
| `~/.config/withings/tokens.json.lock` | token refresh | empty; a lock, so processes refresh one at a time |

`sync` writes only into its `--out` directory; see [`sync`](#sync).

`$XDG_CONFIG_HOME/withings/` replaces `~/.config/withings/` when
`XDG_CONFIG_HOME` is set to an absolute path. Do not copy `tokens.json`
between machines that both run `withings`: the refresh token rotates.

## Testing overrides

These environment variables point `withings` at a mock server. They exist
for this project's tests and are not meant for normal use:
`WITHINGS_API_BASE_URL` (API origin), `WITHINGS_AUTHORIZE_URL`,
`WITHINGS_TOKEN_URL` (OAuth endpoints), `WITHINGS_NO_BROWSER` (do not start a
browser on `login`), and `WITHINGS_NOW` (an RFC 3339 instant used as the
current time, such as `2026-12-05T00:00:00Z`). They are read from the
environment only, never from `client.env`.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
