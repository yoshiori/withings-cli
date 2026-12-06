//! Command-line arguments. The help texts are the user documentation.

use clap::{Args, Parser, Subcommand, ValueEnum};
use jiff::civil::Date;

use crate::output::Format;

const AFTER_HELP: &str = "\
Configuration:
  The Withings application's credentials come from the environment, else from
  $XDG_CONFIG_HOME/withings/client.env (default ~/.config/withings/client.env),
  a file of KEY=value lines:
    WITHINGS_CLIENT_ID      the application's client ID
    WITHINGS_CLIENT_SECRET  the application's client secret
    WITHINGS_REDIRECT_URI   a callback URL registered for the application
                            (default http://localhost:8765/callback)
  `withings login` stores the tokens in tokens.json in the same directory
  (mode 0600); other commands refresh them as needed.

Output:
  Data goes to stdout; messages and errors go to stderr as
  `withings: <what happened>; <what to do>`. -f jsonl (the default) prints one
  compact JSON object per line as the data arrives, -f json one pretty JSON
  array, -f table aligned columns. `raw` without -f prints the response body
  as one JSON document.

Days:
  --since and --until are days written YYYY-MM-DD in the local time zone, both
  included. activity, sleep, workouts, sleep-detail and intraday need both
  ends: --until defaults to today and --since to 6 days before --until, so
  7 days are listed. measure sends only the days given, so without them it
  prints the whole history.

Exit status:
  0 on success, 1 on failure, 2 on invalid arguments.";

const LOGIN_AFTER_HELP: &str = "\
Withings checks a callback URL when it is registered by fetching it, so it
rejects http://localhost URLs: register a public https URL (any page you
control; it only has to load) and log in with --manual. Withings' code is
valid for 30 seconds, so paste the redirected address right after approving.

Examples:
  withings login --manual
  withings login --scopes user.info,user.metrics";

/// Command-line client for the Withings API (unofficial).
#[derive(Debug, Parser)]
#[command(name = "withings", version, after_help = AFTER_HELP)]
pub struct Cli {
    /// Output format [default: jsonl; raw: the response body as one JSON
    /// document]
    #[arg(short, long, global = true, value_enum, value_name = "FORMAT")]
    pub format: Option<Format>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Log in to Withings in a browser and store the tokens
    ///
    /// Opens Withings' authorization page and waits on 127.0.0.1 for the
    /// browser to come back to the redirect URI, which must then be an
    /// http://localhost or http://127.0.0.1 URI registered for the
    /// application. With --manual, paste the address of the page the browser
    /// was redirected to instead (the page may fail to load; only its address
    /// matters, and a part of it that holds the code and the state is
    /// enough).
    #[command(visible_alias = "auth", after_help = LOGIN_AFTER_HELP)]
    Login {
        /// Paste the redirect instead of receiving it on a local port
        #[arg(long)]
        manual: bool,

        /// Listen on this port instead of the redirect URI's (when the
        /// redirect URI's port is forwarded to this one)
        #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..), conflicts_with = "manual")]
        port: Option<u16>,

        /// Request these scopes, comma-separated [default: user.info,
        /// user.metrics, user.activity]. A name this version does not know is
        /// requested as it is, with a warning
        #[arg(long, value_name = "SCOPES", value_delimiter = ',')]
        scopes: Vec<String>,

        /// Give up waiting for the redirect after this many seconds
        #[arg(long, value_name = "SECONDS", default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..), conflicts_with = "manual")]
        timeout: u64,
    },

    /// Delete the stored tokens
    ///
    /// Deletes tokens.json and its lock file. The login is not revoked at
    /// Withings (its revoke call needs a signed request this tool does not
    /// make); to revoke the application's access, remove it in your Withings
    /// account settings.
    Logout,

    /// Body measurements: weight, body fat, blood pressure, ...
    /// (measure getmeas)
    ///
    /// Prints one object per measure group: `date` (local time), `grpid`,
    /// `category` (real or goal), then one key per measure type, its value
    /// scaled. Without --since and --until, the whole history.
    #[command(
        after_help = "Examples:\n  withings measure --since 2026-11-01 -f table\n  withings measure --all --category all"
    )]
    Measure {
        /// Comma-separated type names or ids, such as weight,fat_ratio,76
        #[arg(
            long,
            value_name = "TYPES",
            default_value = "weight",
            conflicts_with = "all"
        )]
        types: String,

        /// Every measure type
        #[arg(long)]
        all: bool,

        /// Real measurements, goals typed in the app, or both
        #[arg(long, value_enum, default_value_t = Category::Real)]
        category: Category,

        /// First day, YYYY-MM-DD [default: no lower bound]
        #[arg(long, value_name = "DATE", value_parser = parse_date)]
        since: Option<Date>,

        /// Last day, included, YYYY-MM-DD [default: no upper bound]
        #[arg(long, value_name = "DATE", value_parser = parse_date)]
        until: Option<Date>,

        /// Only groups created or changed after this Unix time
        #[arg(long, value_name = "UNIX_TIME")]
        lastupdate: Option<i64>,
    },

    /// Daily activity of Withings devices (v2/measure getactivity)
    ///
    /// Each day is printed as Withings sent it. Data from Apple Health is not
    /// in these daily aggregates; use `intraday`.
    Activity(SeriesArgs),

    /// Nightly sleep summaries of Withings devices (v2/sleep getsummary)
    ///
    /// Each night is printed as Withings sent it. Data from Apple Health is
    /// not in these summaries; use `sleep-detail`.
    Sleep(SeriesArgs),

    /// Workouts (v2/measure getworkouts)
    ///
    /// Each workout is printed as Withings sent it.
    Workouts(SeriesArgs),

    /// Sleep stages segment by segment, including Apple Health data
    /// (v2/sleep get)
    ///
    /// A day is the night that ends on it: noon the day before to noon. One
    /// request per day; a segment returned twice is printed once, oldest
    /// first, with local `start` / `end` and the state's name.
    SleepDetail(DayArgs),

    /// Steps, heart rate, calories, ... minute by minute, including Apple
    /// Health data (v2/measure getintradayactivity)
    ///
    /// One request per day; one object per instant, with its local `time`.
    Intraday(DayArgs),

    /// Call any action of any service and print the response body
    ///
    /// The body is printed as one JSON document, pretty when stdout is a
    /// terminal and compact otherwise. With -f, it is printed as a single item
    /// in that format.
    #[command(
        after_help = "Example:\n  withings raw v2/sleep getsummary startdateymd=2026-11-01 enddateymd=2026-11-07"
    )]
    Raw {
        /// The service, such as measure, v2/measure or v2/sleep
        service: String,

        /// The action, such as getmeas
        action: String,

        /// Form parameters
        #[arg(value_name = "KEY=VALUE")]
        params: Vec<String>,
    },
}

/// `--category` of `measure`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Category {
    Real,
    Goal,
    All,
}

/// The options of the paged daily services.
#[derive(Debug, Args)]
pub struct SeriesArgs {
    /// First day, YYYY-MM-DD [default: 6 days before --until, so 7 days are listed]
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    pub since: Option<Date>,

    /// Last day, included, YYYY-MM-DD [default: today]
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    pub until: Option<Date>,

    /// Only items created or changed after this Unix time. Alone (without
    /// --since and --until), no days are sent
    #[arg(long, value_name = "UNIX_TIME")]
    pub lastupdate: Option<i64>,

    /// Comma-separated `data_fields` to request (see the Withings API
    /// reference)
    #[arg(long, value_name = "FIELDS")]
    pub fields: Option<String>,
}

/// The options of the services fetched one day at a time.
#[derive(Debug, Args)]
pub struct DayArgs {
    /// First day, YYYY-MM-DD [default: 6 days before --until, so 7 days are listed]
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    pub since: Option<Date>,

    /// Last day, included, YYYY-MM-DD [default: today]
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    pub until: Option<Date>,

    /// Comma-separated `data_fields` to request, such as hr,rr for
    /// sleep-detail
    #[arg(long, value_name = "FIELDS")]
    pub fields: Option<String>,
}

/// Parses a date written exactly as `YYYY-MM-DD`.
fn parse_date(value: &str) -> Result<Date, String> {
    let shaped = value.len() == 10
        && value.char_indices().all(|(i, c)| match i {
            4 | 7 => c == '-',
            _ => c.is_ascii_digit(),
        });
    shaped
        .then(|| value.parse::<Date>().ok())
        .flatten()
        .ok_or_else(|| "expected a date written as YYYY-MM-DD, such as 2026-11-01".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory as _;
    use jiff::civil::date;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("withings").chain(args.iter().copied()))
    }

    #[test]
    fn clap_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn dates_must_be_yyyy_mm_dd() {
        assert_eq!(parse_date("2026-11-01"), Ok(date(2026, 11, 1)));
        for bad in [
            "20261101",
            "2026-11-1",
            "2026-13-01",
            "2026-02-30",
            "26-11-01",
            "",
            "2026-11-01T00:00",
            "+2026-11-01",
        ] {
            assert!(parse_date(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn format_is_global_and_unset_by_default() {
        assert_eq!(parse(&["measure"]).unwrap().format, None);
        let before = parse(&["-f", "table", "measure"]).unwrap();
        let after = parse(&["measure", "--format", "json"]).unwrap();
        assert_eq!(before.format, Some(Format::Table));
        assert_eq!(after.format, Some(Format::Json));
        assert!(parse(&["-f", "csv", "measure"]).is_err());
    }

    #[test]
    fn auth_is_an_alias_of_login() {
        let cli = parse(&["auth", "--manual"]).unwrap();
        assert!(matches!(cli.command, Command::Login { manual: true, .. }));
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("[alias: auth]"), "{help}");
    }

    #[test]
    fn login_options_parse() {
        let cli = parse(&[
            "login",
            "--scopes",
            "user.info,user.metrics",
            "--port",
            "9000",
        ])
        .unwrap();
        let Command::Login {
            manual,
            port,
            scopes,
            timeout,
        } = cli.command
        else {
            panic!("not login");
        };
        assert!(!manual);
        assert_eq!(port, Some(9000));
        assert_eq!(scopes, ["user.info", "user.metrics"]);
        assert_eq!(timeout, 300);
        assert!(parse(&["login", "--manual", "--port", "1"]).is_err());
        assert!(parse(&["login", "--port", "0"]).is_err());
        assert!(parse(&["login", "--timeout", "0"]).is_err());
    }

    #[test]
    fn measure_defaults_to_real_weights_and_all_conflicts_with_types() {
        let Command::Measure {
            types,
            all,
            category,
            since,
            until,
            lastupdate,
        } = parse(&["measure"]).unwrap().command
        else {
            panic!("not measure");
        };
        assert_eq!(types, "weight");
        assert!(!all);
        assert_eq!(category, Category::Real);
        assert_eq!((since, until, lastupdate), (None, None, None));
        assert!(parse(&["measure", "--all", "--category", "all"]).is_ok());
        assert!(parse(&["measure", "--all", "--types", "weight"]).is_err());
        assert!(parse(&["measure", "--since", "2026-1-1"]).is_err());
    }

    #[test]
    fn every_data_command_keeps_its_name() {
        for name in [
            "measure",
            "activity",
            "sleep",
            "workouts",
            "sleep-detail",
            "intraday",
        ] {
            assert!(parse(&[name]).is_ok(), "{name}");
        }
        assert!(parse(&["raw", "measure", "getmeas", "a=b"]).is_ok());
        assert!(parse(&["logout"]).is_ok());
    }
}
