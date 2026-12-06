//! `withings`: a command-line client for the Withings API.
//!
//! `main` only gathers the outside world (arguments, environment, clock,
//! time zone, standard streams) and maps the result to an exit code; the
//! commands live in the modules below.

mod callback;
mod cli;
mod config;
mod connect;
mod data;
mod error;
mod login;
mod output;
mod plan;
mod run;
mod sync;

use std::io::{self, BufWriter, IsTerminal as _, Write as _};
use std::process::ExitCode;

use clap::Parser as _;

use crate::error::CliError;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let env = config::Env::from_process();
    let now = match config::now_override(&env) {
        Ok(Some(now)) => now.to_zoned_datetime(jiff::tz::TimeZone::system()),
        Ok(None) => jiff::ZonedDateTime::now(),
        Err(error) => return report(&error),
    };
    let ctx = run::Context {
        env,
        today: now.date(),
        tz: now.time_zone().clone(),
        pretty: io::stdout().is_terminal(),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            return report(&CliError::other(format!(
                "could not start the async runtime ({e})"
            )));
        }
    };
    let mut stdout = BufWriter::new(io::stdout().lock());
    let result = runtime.block_on(run::run(
        cli,
        &ctx,
        run::Io {
            stdout: &mut stdout,
            stderr: &mut io::stderr(),
            stdin: &mut io::stdin().lock(),
        },
    ));
    // Commands flush what they print; this only matters after an error.
    let _ = stdout.flush();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report(&error),
    }
}

fn report(error: &CliError) -> ExitCode {
    let _ = writeln!(io::stderr(), "withings: {error}");
    ExitCode::from(error.exit_code())
}
