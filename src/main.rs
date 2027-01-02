use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;

use faultvet::cli::{Cli, Client, Command, DiagnoseArgs, ReproArgs, ShrinkArgs};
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
        Some(Command::Shrink(args)) => shrink(args),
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

fn shrink(args: ShrinkArgs) -> Result<()> {
    use faultvet::repro::{Docker, Runtime};
    use faultvet::shrink::{self, Verdict};
    use std::sync::Arc;

    let python = matches!(args.lang, faultvet::cli::Lang::Python)
        || args.file.extension().is_some_and(|e| e == "py");
    if !python {
        anyhow::bail!("shrink reduces Python files for now; pass a .py file or --lang python");
    }
    let source = std::fs::read_to_string(&args.file)
        .with_context(|| format!("reading {}", args.file.display()))?;
    if source.len() > capture::MAX_INPUT_BYTES {
        anyhow::bail!("{} is larger than 256 KB", args.file.display());
    }
    let secrets_text = args
        .secrets_file
        .as_ref()
        .map(|path| {
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
        })
        .transpose()?;
    let secrets = shrink::named_secrets(
        &args.secrets,
        args.secrets_file.as_deref().zip(secrets_text.as_deref()),
    )?;
    let out = args
        .out
        .clone()
        .unwrap_or_else(|| "faultvet-shrink.py".into());
    if !args.check && out.exists() {
        anyhow::bail!("{} already exists; pass --out", out.display());
    }
    let model = args
        .model
        .as_deref()
        .map(repro::ChatModel::from_env)
        .transpose()?;
    let say = |text: &str| {
        let _ = writeln!(io::stderr(), "faultvet: {text}");
    };
    let runtime = runtime()?;

    // 1. The packages, the image and the error, then the sandbox.
    let options = |stderr: String, image: Option<String>| repro::Options {
        stderr,
        cwd: args.cwd.clone(),
        lang: faultvet::distill::LangHint::Python,
        image,
        packages: args.packages.clone(),
        fixed: args.fixed.clone(),
    };
    let (mut plan, lab) = runtime.block_on(async {
        if let Some(path) = &args.stderr_file {
            let plan = repro::plan(&options(read_log(Some(path))?, args.image.clone()))?;
            say(&format!("preparing {}", plan.image));
            let lab = Docker::prepare(&plan).await?;
            return anyhow::Ok((plan, lab));
        }
        if args.packages.is_empty() {
            anyhow::bail!(
                "name the failing packages with --with, such as --with pandas==2.2.0,\n\
                 or pass the error log with --stderr-file"
            );
        }
        let image = match &args.image {
            Some(image) => repro::checked_image(Runtime::Python, image)?,
            None => "python:3.12-slim".to_string(),
        };
        for spec in &args.packages {
            repro::package_name(Runtime::Python, spec)?;
        }
        let fixed = (!args.fixed.is_empty())
            .then(|| repro::with_fixed(Runtime::Python, &args.packages, &args.fixed))
            .transpose()?;
        say(&format!("preparing {image}"));
        let lab = Docker::start(Runtime::Python, &image, &args.packages, fixed.as_deref()).await?;
        let first = repro::Lab::run(&lab, false, &source).await?;
        if first.code == 0 {
            anyhow::bail!(
                "{} runs without an error with {}",
                args.file.display(),
                args.packages.join(" ")
            );
        }
        Ok((repro::plan(&options(first.output, Some(image)))?, lab))
    })?;
    plan.frame = plan.frame.take().filter(|frame| lab.has(frame));
    let first = runtime.block_on(shrink::check(&plan, &lab, &source))?;
    if args.check || first != Verdict::Holds {
        show(&shrink::check_text(&plan, &args.file, first))?;
        if first != Verdict::Holds {
            std::process::exit(1);
        }
        return Ok(());
    }

    // 2. Reduce, each candidate judged by the sandbox.
    say(&format!(
        "shrinking {} lines; every try runs in {}",
        shrink::lines(&source),
        plan.image
    ));
    let plan = Arc::new(plan);
    let lab = Arc::new(lab);
    let reduced = {
        let (plan, lab, handle) = (plan.clone(), lab.clone(), runtime.handle().clone());
        let runs = std::sync::atomic::AtomicUsize::new(0);
        shrink::reduce(&source, move |candidate| {
            let done = runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if done % 25 == 0 {
                let _ = writeln!(
                    io::stderr(),
                    "faultvet: {done} tries, now at {} lines",
                    shrink::lines(&shrink::tidy(candidate))
                );
            }
            handle
                .block_on(shrink::check(&plan, lab.as_ref(), candidate))
                .map(|verdict| verdict == Verdict::Holds)
                .map_err(io::Error::other)
        })?
    };
    let mut plan =
        Arc::try_unwrap(plan).map_err(|_| anyhow::anyhow!("the reducer kept the plan"))?;

    // 3. Scrub what is left, and check it again.
    let mut scrubber = faultvet::scrub::Scrubber::from_env();
    if let Some(cwd) = &args.cwd {
        scrubber = scrubber.with_cwd(cwd);
    }
    let (scrubbed, stats) = scrubber.scrub(&reduced.text);
    let mut result = shrink::tidy(&scrubbed);
    let mut verdict = runtime.block_on(shrink::check(&plan, lab.as_ref(), &result))?;
    let clean = verdict == Verdict::Holds;
    // Whether the sandbox saw `result` hold, which the literal pass needs.
    let mut verified = clean;
    if !clean {
        // Without the scrub, so the work is not lost; the report says so.
        result = shrink::tidy(&reduced.text);
        verdict = runtime.block_on(shrink::check(&plan, lab.as_ref(), &result))?;
        verified = verdict == Verdict::Holds;
        if !verified {
            // The reducer only ever keeps a file the oracle accepted.
            result.clone_from(&reduced.text);
            verdict = Verdict::Holds;
        }
    }

    // 4. Optionally, a model tries to cut more; the sandbox decides.
    let mut tightened = None;
    if let (Some(model), true) = (&model, clean) {
        say(&format!(
            "asking {} at {}",
            args.model.as_deref().unwrap_or(""),
            model.host()
        ));
        let answer = runtime.block_on(shrink::tighten(&mut plan, model, lab.as_ref(), &result))?;
        if let Some(shorter) = answer {
            let (scrubbed, _) = scrubber.scrub(&shorter);
            let scrubbed = shrink::tidy(&scrubbed);
            if runtime.block_on(shrink::check(&plan, lab.as_ref(), &scrubbed))? == Verdict::Holds {
                tightened = Some(shrink::lines(&result));
                result = scrubbed;
            }
        }
    }

    // 5. Mask each literal the error does not need, then the named secrets;
    //    every swap runs in the sandbox.
    let masks = if verified {
        say("masking the literals the error does not need");
        let masks = runtime.block_on(shrink::mask(&mut plan, lab.as_ref(), &result))?;
        result.clone_from(&masks.text);
        Some(masks)
    } else {
        None
    };
    let named = if secrets.is_empty() {
        None
    } else {
        let (text, named) = runtime.block_on(shrink::mask_secrets(
            &mut plan,
            lab.as_ref(),
            &result,
            &secrets,
        ))?;
        result = text;
        Some(named)
    };

    // 6. Save and report.
    faultvet::run::save(&out, result.as_bytes())
        .with_context(|| format!("saving {}", out.display()))?;
    let report = shrink::Report {
        before: shrink::lines(&source),
        after: shrink::lines(&result),
        tried: reduced.tried,
        scrubbed: stats.total(),
        scrub_kept: clean,
        leaks: shrink::leaks(&result).len(),
        tightened,
        model: model.is_some() && clean,
        verdict,
        masks,
        named,
    };
    show(&shrink::redact(
        &shrink::report_text(&plan, &out, &report),
        &secrets,
    ))?;
    let needs_secret = report.named.as_ref().is_some_and(|n| !n.needed.is_empty());
    if !clean || report.leaks > 0 || needs_secret {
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
