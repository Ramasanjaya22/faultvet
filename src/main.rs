use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;

use faultvet::cli::{Cli, Command, DiagnoseArgs};
use faultvet::pipeline::{self, Request};
use faultvet::{capture, output};

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Never `eprintln!`: it panics on a closed pipe.
            let _ = writeln!(io::stderr(), "faultvet: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Some(Command::Diagnose(args)) => diagnose(args),
        _ => anyhow::bail!("not implemented yet"),
    }
}

fn diagnose(args: DiagnoseArgs) -> Result<()> {
    if io::stdin().is_terminal() {
        let _ = writeln!(io::stderr(), "faultvet: paste stderr, then press Ctrl-D");
    }
    let stderr = capture::read_tail(io::stdin().lock(), capture::MAX_INPUT_BYTES)
        .context("reading stdin")?;
    let request = Request {
        stderr,
        cwd: args.cwd,
        lang: args.lang.into(),
        max_tokens: args.max_tokens,
    };
    let report = pipeline::prepare_local(&request)?;
    anyhow::ensure!(args.dry_run, "live search is not implemented yet");
    emit(&if args.json {
        output::dry_run_json(&report)
    } else {
        output::dry_run_markdown(&report)
    })
}

/// A reader that went away is not an error.
fn emit(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match writeln!(out, "{}", text.trim_end()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e).context("writing stdout"),
        _ => Ok(()),
    }
}
