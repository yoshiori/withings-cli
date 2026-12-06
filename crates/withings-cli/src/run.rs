//! Dispatches a parsed command line.

use std::io::{BufRead, Write};
use std::time::Duration;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use withings::Client;

use crate::cli::{Cli, Command, DayArgs, SeriesArgs};
use crate::config::{self, Env};
use crate::connect;
use crate::data;
use crate::error::CliError;
use crate::login::{self, LoginOptions};
use crate::output::{DEFAULT_FORMAT, Printer};
use crate::plan::{self, Daily, Days};
use crate::sync;

/// What the commands need from the outside world, captured once in `main`.
#[derive(Debug, Clone)]
pub struct Context {
    pub env: Env,
    pub today: Date,
    pub tz: TimeZone,
    /// Whether stdout is a terminal: `raw` pretty-prints its document then.
    pub pretty: bool,
}

/// Standard streams, injectable for tests.
pub struct Io<'a> {
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub stdin: &'a mut dyn BufRead,
}

pub async fn run(cli: Cli, ctx: &Context, io: Io<'_>) -> Result<(), CliError> {
    let Io {
        stdout,
        stderr,
        stdin,
    } = io;
    let format = cli.format.unwrap_or(DEFAULT_FORMAT);
    match cli.command {
        Command::Login {
            manual,
            port,
            scopes,
            timeout,
        } => {
            let config = load_config(&ctx.env, stderr)?;
            let options = LoginOptions {
                manual,
                port,
                scopes,
                timeout: Duration::from_secs(timeout),
            };
            login::login(&config, &ctx.env, &options, stdin, stderr).await
        }
        Command::Logout => login::logout(&config::config_dir(&ctx.env)?, stderr),
        Command::Measure {
            types,
            all,
            category,
            since,
            until,
            lastupdate,
        } => {
            let plan =
                plan::plan_measure(&types, all, category, Days { since, until }, lastupdate)?;
            let client = client(&ctx.env, stderr)?;
            data::measure(&client, &plan, &ctx.tz, Printer::new(format, stdout)).await
        }
        Command::Activity(args) => daily(Daily::Activity, args, ctx, format, stdout, stderr).await,
        Command::Sleep(args) => daily(Daily::Sleep, args, ctx, format, stdout, stderr).await,
        Command::Workouts(args) => daily(Daily::Workouts, args, ctx, format, stdout, stderr).await,
        Command::SleepDetail(DayArgs {
            since,
            until,
            fields,
        }) => {
            let days = Days { since, until }.resolve(ctx.today)?;
            let client = client(&ctx.env, stderr)?;
            let printer = Printer::new(format, stdout);
            data::sleep_detail(
                &client,
                days,
                fields.as_deref(),
                ctx.today,
                &ctx.tz,
                printer,
            )
            .await
        }
        Command::Intraday(DayArgs {
            since,
            until,
            fields,
        }) => {
            let days = Days { since, until }.resolve(ctx.today)?;
            let client = client(&ctx.env, stderr)?;
            let printer = Printer::new(format, stdout);
            data::intraday(
                &client,
                days,
                fields.as_deref(),
                ctx.today,
                &ctx.tz,
                printer,
            )
            .await
        }
        Command::Sync {
            out,
            days,
            since,
            only,
            quiet,
        } => {
            // Usage errors first, before the directory is created or locked.
            if cli.format.is_some() {
                return Err(CliError::usage(
                    "sync writes JSON Lines files and prints nothing; leave out -f",
                ));
            }
            let parts = sync::plan::select(&only)?;
            let options = sync::plan::Options { since, days };
            sync::plan::check_options(options, ctx.today)?;
            let out = sync::open(&out)?;
            let planned = sync::prepare(&out, &parts, options, ctx.today)?;
            let client = client(&ctx.env, stderr)?;
            let clock = sync::Clock {
                today: ctx.today,
                tz: &ctx.tz,
            };
            sync::run(&client, &out, planned, clock, quiet, stderr).await
        }
        Command::Raw {
            service,
            action,
            params,
        } => {
            let (service, params) = plan::plan_raw(&service, &params)?;
            let client = client(&ctx.env, stderr)?;
            data::raw(
                &client, &service, &action, &params, cli.format, ctx.pretty, stdout,
            )
            .await
        }
    }
}

async fn daily(
    daily: Daily,
    args: SeriesArgs,
    ctx: &Context,
    format: crate::output::Format,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<(), CliError> {
    let plan = plan::plan_daily(
        daily,
        Days {
            since: args.since,
            until: args.until,
        },
        args.lastupdate,
        args.fields.as_deref(),
        ctx.today,
    )?;
    let client = client(&ctx.env, stderr)?;
    data::list(&client, &plan, Printer::new(format, stdout)).await
}

fn load_config(env: &Env, stderr: &mut dyn Write) -> Result<config::Config, CliError> {
    let config = config::load(env)?;
    for warning in &config.warnings {
        let _ = writeln!(stderr, "withings: {warning}");
    }
    Ok(config)
}

fn client(env: &Env, stderr: &mut dyn Write) -> Result<Client, CliError> {
    let config = load_config(env, stderr)?;
    connect::client(&config, env)
}
