use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;

use faultvet::cli::{Cli, Client, Command, DiagnoseArgs, ReproArgs};
use faultvet::pipeline::{self, Request};
use faultvet::{capture, client_config, doctor, mcp, paint, repro};

fn main() -> ExitCode {
    let cli = Cli::parse();
    cli.color.write_global();
    match run(cli) {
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
        Some(Command::Repro(args)) => reproduce(args),
        Some(Command::PrintSkill) => print_exact(SKILL),
        Some(Command::PrintConfig { client }) => print_config(client),
        Some(Command::Doctor { cwd }) => {
            let project = match cwd {
                Some(dir) => dir,
                None => std::env::current_dir().context("reading the current directory")?,
            };
            show(&doctor::report(&project, SKILL)?)
        }
        Some(Command::Run {
            out,
            dir,
            env,
            command,
        }) => run_command(out, dir, env, command),
        Some(Command::Mcp) | None => serve(),
    }
}

/// Bundled into the binary so `print-skill` needs no files.
const SKILL: &str = include_str!("../skills/faultvet/SKILL.md");

fn serve() -> Result<()> {
    if io::stdin().is_terminal() {
        let _ = writeln!(
            io::stderr(),
            "faultvet: serving MCP on stdio; see `faultvet --help` for other modes"
        );
    }
    let runtime = runtime()?;
    let served = runtime.block_on(mcp::serve());
    // A blocked stdin read must not keep the process alive after an error.
    runtime.shutdown_background();
    served
}

/// Prints a config snippet. It never writes a file and never reads a real key.
fn print_config(client: Client) -> Result<()> {
    let exe = std::env::current_exe().context("locating this executable")?;
    let exe = exe
        .to_str()
        .context("the path of this executable is not valid UTF-8")?;
    let config = client_config::snippet(client, exe);
    // Stdout is only the JSON, so it can be redirected into the file.
    let _ = writeln!(
        io::stderr(),
        "faultvet: add this to {}",
        client_config::destination(client)
    );
    emit(&serde_json::to_string_pretty(&config).context("encoding the config")?)
}

fn read_log(file: Option<&Path>) -> Result<String> {
    if file.is_none() && io::stdin().is_terminal() {
        let _ = writeln!(io::stderr(), "faultvet: paste stderr, then press Ctrl-D");
    }
    match file {
        Some(path) => {
            capture::capture_file_tail(path).with_context(|| format!("reading {}", path.display()))
        }
        None => capture::read_tail(io::stdin().lock(), capture::MAX_INPUT_BYTES)
            .context("reading stdin"),
    }
}

fn reproduce(args: ReproArgs) -> Result<()> {
    let mut plan = repro::plan(&repro::Options {
        stderr: read_log(args.stderr_file.as_deref())?,
        cwd: args.cwd,
        lang: args.lang.into(),
        image: args.image,
        packages: args.packages,
        fixed: args.fixed,
    })?;
    if args.dry_run {
        return show(&repro::dry_run_text(&plan, &args.model));
    }
    let out = args
        .out
        .unwrap_or_else(|| format!("faultvet-repro.{}", plan.runtime.extension()).into());
    if out.exists() {
        anyhow::bail!("{} already exists; pass --out", out.display());
    }
    let model = repro::ChatModel::from_env(&args.model)?;
    let found = runtime()?.block_on(async {
        let _ = writeln!(io::stderr(), "faultvet: preparing {}", plan.image);
        let lab = repro::Docker::prepare(&plan).await?;
        plan.frame = plan.frame.take().filter(|frame| lab.has(frame));
        let _ = writeln!(
            io::stderr(),
            "faultvet: asking {} at {}",
            args.model,
            model.host()
        );
        repro::search(&plan, &model, &lab).await
    })?;
    let Some(found) = found else {
        show(&repro::not_found_text(&plan))?;
        std::process::exit(1);
    };
    faultvet::run::save(&out, found.script.as_bytes())
        .with_context(|| format!("saving {}", out.display()))?;
    show(&repro::found_text(&plan, &found, &out))?;
    if found.fixed == repro::Fixed::StillFails {
        std::process::exit(1);
    }
    Ok(())
}

fn diagnose(args: DiagnoseArgs) -> Result<()> {
    let stderr = read_log(args.stderr_file.as_deref())?;
    let request = Request {
        stderr,
        cwd: args.cwd,
        lang: args.lang.into(),
        max_tokens: args.max_tokens,
        deep: args.deep,
    };
    let text = runtime()?.block_on(pipeline::diagnose(&request, args.dry_run, args.json))?;
    if args.json {
        emit(&text)
    } else {
        show(&text)
    }
}

fn run_command(
    out: std::path::PathBuf,
    dir: Option<std::path::PathBuf>,
    env: Vec<String>,
    command: Vec<std::ffi::OsString>,
) -> Result<()> {
    let env = env
        .into_iter()
        .map(|assignment| {
            let (key, value) = assignment
                .split_once('=')
                .ok_or_else(|| anyhow::anyhow!("--env must be KEY=value"))?;
            Ok((
                std::ffi::OsString::from(key),
                std::ffi::OsString::from(value),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let status = faultvet::run::run(&out, command, dir.as_deref(), env);
    std::process::exit(status);
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")
}

/// A report: painted at a terminal, plain for agents, pipes and `NO_COLOR`.
fn show(text: &str) -> Result<()> {
    match paint::width(&io::stdout()) {
        Some(width) => emit(&paint::paint(text, width)),
        None => emit(text),
    }
}

fn emit(text: &str) -> Result<()> {
    print_exact(&format!("{}\n", text.trim_end()))
}

/// A reader that went away is not an error.
fn print_exact(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e).context("writing stdout"),
        _ => Ok(()),
    }
}
