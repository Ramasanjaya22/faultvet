//! `faultvet repro`: turn a private crash log into a small script that raises
//! the same error with invented data.
//!
//! A model writes the script; it never decides whether the script is right.
//! That is [`same_error`], which compares what the script printed in a sandbox
//! with the log. Ported from `bench/repro`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};

use crate::ansi::strip_ansi;
use crate::capture::{tail_str, MAX_INPUT_BYTES};
use crate::distill::{distill, ErrorSignature, LangHint, Language, VersionSource};
use crate::pipeline::{prepare_local, Request};
use crate::scrub::Scrubber;

pub const MAX_TRIES: usize = 5;
pub const DEFAULT_MODEL: &str = "nvidia/Nemotron-3.5-Super-VL";
const NEBIUS_URL: &str = "https://api.tokenfactory.nebius.com/v1";
const NEBIUS_KEY_VAR: &str = "NEBIUS_API_KEY";
/// Any other OpenAI-compatible endpoint, with its own key. The Nebius key is
/// only ever sent to Nebius.
const URL_VAR: &str = "FAULTVET_MODEL_URL";
const KEY_VAR: &str = "FAULTVET_MODEL_KEY";
const MODEL_TIMEOUT: Duration = Duration::from_secs(240);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
/// The script gets 40 seconds inside the container; this also covers its start.
const RUN_TIMEOUT: Duration = Duration::from_secs(90);

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Python,
    Node,
}

impl Runtime {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Python => "py",
            Self::Node => "js",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Python => "Python",
            Self::Node => "CommonJS Node.js",
        }
    }
}

/// What the model is told and what its script is judged against.
#[derive(Debug)]
pub struct Plan {
    pub runtime: Runtime,
    pub image: String,
    pub packages: Vec<String>,
    /// The same packages with the versions said to work.
    pub fixed: Option<Vec<String>>,
    pub signature: ErrorSignature,
    /// The library file the error came from, when the log names one.
    pub frame: Option<String>,
    pub prompt: String,
}

#[derive(Debug, Default)]
pub struct Options {
    pub stderr: String,
    pub cwd: Option<PathBuf>,
    pub lang: LangHint,
    pub image: Option<String>,
    pub packages: Vec<String>,
    pub fixed: Vec<String>,
}

/// Error lines, library frames and runtime versions. Application code, its
/// frames and everything the program printed are dropped.
pub fn essentials(scrubbed: &str) -> String {
    static ERROR: LazyLock<Regex> =
        LazyLock::new(|| re(r"^\s*(?:\w+\.)*\w*(?:Error|Exception)\b.*:|^Node\.js v\d"));
    static LIBRARY: LazyLock<Regex> =
        LazyLock::new(|| re(r"site-packages/|node_modules/|node:internal|node:crypto"));
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| re(r#"[^\s("'`]*(?:site-packages|node_modules)/"#));
    let mut kept = Vec::new();
    let mut source_line = false;
    for line in scrubbed.lines() {
        let error = ERROR.is_match(line);
        let library = !error && LIBRARY.is_match(line);
        if error || library || (source_line && line.starts_with("    ")) {
            kept.push(PREFIX.replace_all(line, "").into_owned());
        }
        // Python prints the library's own source under its frame.
        source_line = library && line.contains("File ");
    }
    kept.join("\n")
}

/// The innermost library frame: file and function for Python, file for Node.
fn library_frame(runtime: Runtime, scrubbed: &str) -> Option<String> {
    static PYTHON: LazyLock<Regex> =
        LazyLock::new(|| re(r#"File "[^"]*site-packages/([^"]+)", line \d+, in (\S+)"#));
    static NODE: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?m)^\s+at .*node_modules/([^\s():]+):\d+"));
    match runtime {
        Runtime::Python => PYTHON
            .captures_iter(scrubbed)
            .last()
            .map(|c| format!("{} in {}", &c[1], &c[2])),
        Runtime::Node => NODE.captures(scrubbed).map(|c| c[1].to_string()),
    }
}

fn has_frame(runtime: Runtime, scrubbed: &str, frame: &str) -> bool {
    scrubbed
        .lines()
        .any(|line| library_frame(runtime, line).as_deref() == Some(frame))
}

/// Wording that differs between library and Python versions, not between bugs:
/// quote marks, and the hint Python adds after some messages.
fn plain_words(message: &str) -> String {
    static HINT: LazyLock<Regex> = LazyLock::new(|| re(r"\.? Did you mean: .*$"));
    HINT.replace(message, "")
        .replace(['\'', '"', '`'], "")
        .trim_end_matches('.')
        .to_string()
}

/// The message without what may differ between two runs of one bug: numbers,
/// addresses in memory and whatever the scrubber took out.
fn message_pattern(message: &str) -> Regex {
    static VARIES: LazyLock<Regex> =
        LazyLock::new(|| re(r"<[A-Z]+(?:_[A-Z]+)*>|0x[0-9a-fA-F]+|\b\d+\b|…$"));
    let (mut pattern, mut from) = (String::from("^"), 0);
    for found in VARIES.find_iter(message) {
        pattern.push_str(&regex::escape(&message[from..found.start()]));
        pattern.push_str(match found.as_str().as_bytes()[0] {
            b'0'..=b'9' => r"(?:0x[0-9a-fA-F]+|\d+)",
            _ => ".*",
        });
        from = found.end();
    }
    pattern.push_str(&regex::escape(&message[from..]));
    pattern.push('$');
    // Escaped text of at most `MAX_MESSAGE_BYTES`, so it always compiles.
    re(&pattern)
}

/// Did the script fail the way the log did?
pub fn same_error(plan: &Plan, output: &str) -> bool {
    let (scrubbed, _) = Scrubber::new().scrub(&strip_ansi(output));
    let hint = match plan.runtime {
        Runtime::Python => LangHint::Python,
        Runtime::Node => LangHint::Ts,
    };
    let seen = distill(&scrubbed, Some(hint), None);
    seen.error_code == plan.signature.error_code
        && message_pattern(&plain_words(&plan.signature.core_message))
            .is_match(&plain_words(&seen.core_message))
        && plan
            .frame
            .as_deref()
            .is_none_or(|frame| has_frame(plan.runtime, &scrubbed, frame))
}

/// Why a script may not count even when its output looks right.
pub fn faked(plan: &Plan, script: &str) -> Option<&'static str> {
    static VERSION_CHECK: LazyLock<Regex> =
        LazyLock::new(|| re(r"__version__\s*[=!<>]|importlib\.metadata|package\.json"));
    static CLASS: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:\w+\.)*\w*(?:Error|Exception): "));
    static THROWS: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:raise|throw)\b"));
    let message = CLASS.replace(&plan.signature.core_message, "");
    let start: String = message.chars().take(60).collect();
    if start.chars().count() >= 12 && script.contains(&start) {
        Some("the script contains the error message")
    } else if VERSION_CHECK.is_match(script) {
        Some("the script checks package versions")
    } else if plan.frame.is_none() && THROWS.is_match(script) {
        // Without a library frame there is no way to tell who raised it.
        Some("the script raises an error itself")
    } else {
        None
    }
}

/// `name==1.2` or `name@1.2`, nothing an installer could read as an option, a
/// path or a URL.
pub fn package_name(runtime: Runtime, spec: &str) -> Result<&str> {
    static PYTHON: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([A-Za-z0-9][\w.-]*)==[A-Za-z0-9][\w.+!-]*$"));
    static NODE: LazyLock<Regex> =
        LazyLock::new(|| re(r"^((?:@[a-z0-9][\w.-]*/)?[a-z0-9][\w.-]*)@\d[\w.+-]*$"));
    let (pattern, example) = match runtime {
        Runtime::Python => (&*PYTHON, "openai==1.55.2"),
        Runtime::Node => (&*NODE, "express@5.1.0"),
    };
    pattern
        .captures(spec)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .ok_or_else(|| anyhow!("expected an exact version such as {example}, got {spec:?}"))
}

pub fn with_fixed(runtime: Runtime, packages: &[String], fixed: &[String]) -> Result<Vec<String>> {
    let mut out = packages.to_vec();
    for spec in fixed {
        let name = package_name(runtime, spec)?;
        let same =
            |p: &String| package_name(runtime, p).is_ok_and(|n| n.eq_ignore_ascii_case(name));
        match out.iter().position(same) {
            Some(at) => out[at] = spec.clone(),
            None => out.push(spec.clone()),
        }
    }
    Ok(out)
}

/// Everything decided on this machine. Makes no network calls.
pub fn plan(options: &Options) -> Result<Plan> {
    let report = prepare_local(&Request {
        stderr: options.stderr.clone(),
        cwd: options.cwd.clone(),
        lang: options.lang,
        ..Request::default()
    })?;
    let raw = strip_ansi(tail_str(&options.stderr, MAX_INPUT_BYTES));
    let (scrubbed, _) = report.scrubber.scrub(&raw);
    let signature = report.signature;
    let runtime = match signature.language {
        Language::Python => Runtime::Python,
        Language::JsTs => Runtime::Node,
        Language::Unknown => bail!("could not tell the language of this log; pass --lang"),
    };
    let image = match &options.image {
        Some(image) => checked_image(runtime, image)?,
        None => image_from_log(runtime, &raw),
    };

    let mut packages = options.packages.clone();
    if packages.is_empty() {
        for target in &signature.upstream_targets {
            if let (Some(version), Some(VersionSource::Installed)) =
                (&target.version, target.version_source)
            {
                let sign = if runtime == Runtime::Python {
                    "=="
                } else {
                    "@"
                };
                packages.push(format!("{}{sign}{version}", target.registry_name()));
            }
        }
    }
    if packages.is_empty() {
        bail!(
            "which package version failed is not clear from this log\n\
             Name it with --with, such as --with {}\n\
             When the log names the package, --cwd <project> is enough.",
            if runtime == Runtime::Python {
                "openai==1.55.2"
            } else {
                "express@5.1.0"
            }
        );
    }
    for spec in &packages {
        package_name(runtime, spec)?;
    }
    let fixed = (!options.fixed.is_empty())
        .then(|| with_fixed(runtime, &packages, &options.fixed))
        .transpose()?;

    let mut log = essentials(&scrubbed);
    if log.trim().is_empty() {
        log.clone_from(&signature.core_message);
    }
    let prompt = format!(
        "Write the smallest standalone {} script that triggers this same error from inside the library.\n\
         Use only invented data. No network. Write files only under /tmp. Do not raise or print the error yourself and do not check versions.\n\
         Runtime: {image}. Installed: {}.\nReply with one code block only.\n\nLog:\n{log}",
        runtime.name(),
        packages.join(" "),
    );
    Ok(Plan {
        frame: library_frame(runtime, &scrubbed),
        runtime,
        image,
        packages,
        fixed,
        signature,
        prompt,
    })
}

/// Only the official images: the name ends up on a command line and is pulled.
pub fn checked_image(runtime: Runtime, image: &str) -> Result<String> {
    static PYTHON: LazyLock<Regex> = LazyLock::new(|| re(r"^python:3\.\d+[\w.-]*$"));
    static NODE: LazyLock<Regex> = LazyLock::new(|| re(r"^node:\d+[\w.-]*$"));
    let (pattern, example) = match runtime {
        Runtime::Python => (&*PYTHON, "python:3.12-slim"),
        Runtime::Node => (&*NODE, "node:22-slim"),
    };
    if pattern.is_match(image) {
        Ok(image.to_string())
    } else {
        bail!("--image must be an official image such as {example}")
    }
}

fn image_from_log(runtime: Runtime, raw: &str) -> String {
    static PYTHON: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)python(3\.\d{1,2})\b"));
    static NODE: LazyLock<Regex> = LazyLock::new(|| re(r"Node\.js v(\d+\.\d+\.\d+)\b"));
    let (pattern, name, usual) = match runtime {
        Runtime::Python => (&*PYTHON, "python", "3.12"),
        Runtime::Node => (&*NODE, "node", "22"),
    };
    let version = pattern
        .captures(raw)
        .map_or_else(|| usual.to_string(), |c| c[1].to_string());
    format!("{name}:{version}-slim")
}

// ------------------------------------------------------------------- the model

#[async_trait]
pub trait Model: Send + Sync {
    async fn ask(&self, messages: &[Value]) -> Result<String>;
}

pub struct ChatModel {
    client: reqwest::Client,
    url: reqwest::Url,
    key: Option<String>,
    model: String,
}

impl ChatModel {
    pub fn from_env(model: &str) -> Result<Self> {
        let set = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let (base, key) = match set(URL_VAR) {
            Some(url) => (url, set(KEY_VAR)),
            None => (
                NEBIUS_URL.to_string(),
                Some(set(NEBIUS_KEY_VAR).ok_or_else(|| {
                    anyhow!(
                        "{NEBIUS_KEY_VAR} is not set, so nothing was sent.\n\
                         Set it, point {URL_VAR} at another OpenAI-compatible endpoint, \
                         or run with --dry-run to read the prompt."
                    )
                })?),
            ),
        };
        let url = format!("{}/chat/completions", base.trim().trim_end_matches('/'));
        let url = reqwest::Url::parse(&url).with_context(|| format!("parsing {URL_VAR}"))?;
        let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
            bail!("{URL_VAR} must use https, or http on this machine");
        }
        let client = reqwest::Client::builder()
            .timeout(MODEL_TIMEOUT)
            // A redirect would carry the key to another host.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("faultvet/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("building the HTTP client")?;
        Ok(Self {
            client,
            url,
            key,
            model: model.to_string(),
        })
    }

    pub fn host(&self) -> &str {
        self.url.host_str().unwrap_or("the model")
    }
}

#[async_trait]
impl Model for ChatModel {
    async fn ask(&self, messages: &[Value]) -> Result<String> {
        let mut request = self.client.post(self.url.clone()).json(&json!({
            "model": self.model,
            "messages": messages,
            "max_tokens": 16_000,
        }));
        if let Some(key) = &self.key {
            request = request.bearer_auth(key.trim());
        }
        // Without the URL, which could hold a credential.
        let response = request
            .send()
            .await
            .map_err(|e| anyhow!("asking {}: {}", self.host(), e.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            bail!("{} answered {status} for model {}", self.host(), self.model);
        }
        let body: Value = response
            .json()
            .await
            .map_err(|e| anyhow!("reading the answer: {}", e.without_url()))?;
        body["choices"][0]["message"]["content"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("{} sent an empty answer", self.host()))
    }
}

/// The last code block, or the whole answer when there is none.
pub fn code_block(answer: &str) -> &str {
    static BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)```[^\n]*\n(.*?)```"));
    BLOCK
        .captures_iter(answer)
        .last()
        .and_then(|c| c.get(1))
        .map_or(answer, |m| m.as_str())
}

// ----------------------------------------------------------------- the sandbox

pub struct Outcome {
    pub code: i32,
    pub output: String,
}

#[async_trait]
pub trait Lab: Send + Sync {
    /// Runs the script with the packages from the log, or with the fixed ones.
    async fn run(&self, fixed: bool, script: &str) -> Result<Outcome>;
}

/// Containers without a network. Packages are downloaded outside them, and no
/// package code runs while that happens.
pub struct Docker {
    root: PathBuf,
    runtime: Runtime,
    image: String,
}

impl Docker {
    pub async fn prepare(plan: &Plan) -> Result<Self> {
        Self::start(
            plan.runtime,
            &plan.image,
            &plan.packages,
            plan.fixed.as_deref(),
        )
        .await
    }

    /// The same without a plan, for `shrink`, which learns the error by
    /// running the file. `image` must have passed [`checked_image`].
    pub async fn start(
        runtime: Runtime,
        image: &str,
        packages: &[String],
        fixed: Option<&[String]>,
    ) -> Result<Self> {
        let known = finish(command("docker", &["image", "inspect", image]), RUN_TIMEOUT)
            .await
            .context("running docker, which `faultvet repro` and `faultvet shrink` need")?;
        if known.code != 0 {
            must(
                command("docker", &["pull", "-q", image]),
                "pulling the image",
            )
            .await?;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root =
            std::env::temp_dir().join(format!("faultvet-repro-{}-{stamp}", std::process::id()));
        // Fails when the name is taken, so nobody can plant it first.
        std::fs::create_dir(&root).context("creating a temporary directory")?;
        let lab = Self {
            root,
            runtime,
            image: image.to_string(),
        };
        lab.install("broken", packages).await?;
        if let Some(fixed) = fixed {
            lab.install("fixed", fixed).await?;
        }
        Ok(lab)
    }

    /// Is the library file from the log part of what was installed? A frame in
    /// a package nobody named cannot be reached by any script.
    pub fn has(&self, frame: &str) -> bool {
        let file = frame.split(" in ").next().unwrap_or(frame);
        let packages = match self.runtime {
            Runtime::Python => "site-packages",
            Runtime::Node => "node_modules",
        };
        !file.split('/').any(|part| part == "..")
            && self.root.join("broken").join(packages).join(file).is_file()
    }

    async fn install(&self, side: &str, packages: &[String]) -> Result<()> {
        let dir = self.root.join(side);
        std::fs::create_dir(&dir)?;
        let arm = std::env::consts::ARCH == "aarch64";
        let mut install = match self.runtime {
            Runtime::Python => {
                let version: String = self.image["python:".len()..]
                    .split(['-', '.'])
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(".");
                let platform = if arm {
                    "aarch64-manylinux_2_28"
                } else {
                    "x86_64-manylinux_2_28"
                };
                let mut c = command(
                    "uv",
                    &[
                        "pip",
                        "install",
                        "-q",
                        "--no-config",
                        "--only-binary",
                        ":all:",
                    ],
                );
                c.args(["--python-platform", platform, "--python-version", &version])
                    .args(["--target", "site-packages"]);
                c
            }
            Runtime::Node => {
                std::fs::write(
                    dir.join("package.json"),
                    r#"{"name":"repro","private":true}"#,
                )?;
                let mut c = command(
                    "npm",
                    &["install", "--no-audit", "--no-fund", "--ignore-scripts"],
                );
                c.args(["--legacy-peer-deps", "--os=linux", "--libc=glibc"])
                    .arg(if arm { "--cpu=arm64" } else { "--cpu=x64" });
                c
            }
        };
        install.args(packages).current_dir(&dir);
        must(install, &format!("installing {}", packages.join(" "))).await
    }
}

impl Drop for Docker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[async_trait]
impl Lab for Docker {
    async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
        let dir = self.root.join(if fixed { "fixed" } else { "broken" });
        let name = format!("repro.{}", self.runtime.extension());
        std::fs::write(dir.join(&name), script)?;
        readable(&self.root, &dir, &dir.join(&name))?;
        let program = match self.runtime {
            Runtime::Python => "python",
            Runtime::Node => "node",
        };
        // `tail` bounds what a runaway script can send back.
        let shell = format!(
            "timeout -k 5 40 {program} /work/{name} >/tmp/.out 2>&1; s=$?; tail -c 65536 /tmp/.out; exit $s"
        );
        let mut run = command("docker", &["run", "--rm", "--network", "none"]);
        run.args(["--memory", "768m", "--pids-limit", "128"])
            .args(["--cap-drop", "ALL", "--security-opt", "no-new-privileges"])
            .args([
                "--read-only",
                "--tmpfs",
                "/tmp:size=128m",
                "--user",
                "65534",
            ])
            .args(["-e", "HOME=/tmp", "-e", "PYTHONDONTWRITEBYTECODE=1"])
            .args(["-e", "PYTHONPATH=/work/site-packages", "-w", "/work", "-v"])
            .arg(format!("{}:/work:ro", dir.display()))
            .args([&self.image, "sh", "-c", &shell]);
        let outcome = finish(run, RUN_TIMEOUT).await?;
        // Docker's own failures, not the script's.
        if outcome.code == 125 {
            bail!(
                "docker could not start the container: {}",
                outcome.output.trim()
            );
        }
        Ok(outcome)
    }
}

/// The container runs as nobody, whatever the umask here is.
#[cfg(unix)]
fn readable(root: &Path, dir: &Path, script: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for (path, mode) in [(root, 0o755), (dir, 0o755), (script, 0o644)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn readable(_: &Path, _: &Path, _: &Path) -> Result<()> {
    Ok(())
}

fn command(program: &str, args: &[&str]) -> tokio::process::Command {
    // npm is a script on Windows.
    let program = if cfg!(windows) && program == "npm" {
        "npm.cmd"
    } else {
        program
    };
    let mut command = tokio::process::Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    command
}

async fn finish(mut command: tokio::process::Command, limit: Duration) -> Result<Outcome> {
    let program = command.as_std().get_program().display().to_string();
    let done = tokio::time::timeout(limit, command.output())
        .await
        .map_err(|_| anyhow!("{program} took longer than {} seconds", limit.as_secs()))?
        .with_context(|| format!("starting {program}"))?;
    let mut output = String::from_utf8_lossy(&done.stdout).into_owned();
    output.push_str(&String::from_utf8_lossy(&done.stderr));
    Ok(Outcome {
        code: done.status.code().unwrap_or(-1),
        output,
    })
}

async fn must(command: tokio::process::Command, what: &str) -> Result<()> {
    let outcome = finish(command, INSTALL_TIMEOUT)
        .await
        .with_context(|| what.to_string())?;
    if outcome.code != 0 {
        bail!("{what} failed:\n{}", tail_str(outcome.output.trim(), 1500));
    }
    Ok(())
}

// -------------------------------------------------------------------- the loop

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixed {
    NotChecked,
    RunsClean,
    StillFails,
}

#[derive(Debug)]
pub struct Found {
    pub script: String,
    pub tries: usize,
    pub fixed: Fixed,
}

/// Asks, runs and compares until the error matches, at most [`MAX_TRIES`]
/// times. `None` means no script raised the same error.
pub async fn search(plan: &Plan, model: &dyn Model, lab: &dyn Lab) -> Result<Option<Found>> {
    let mut messages = vec![json!({"role": "user", "content": plan.prompt})];
    for tries in 1..=MAX_TRIES {
        let answer = model.ask(&messages).await?;
        let script = code_block(&answer).to_string();
        let ran = lab.run(false, &script).await?;
        let fake = faked(plan, &script);
        if fake.is_none() && same_error(plan, &ran.output) {
            let fixed = if plan.fixed.is_none() {
                Fixed::NotChecked
            } else {
                let healthy = lab.run(true, &script).await?;
                if healthy.code == 0 && !same_error(plan, &healthy.output) {
                    Fixed::RunsClean
                } else {
                    Fixed::StillFails
                }
            };
            return Ok(Some(Found {
                script,
                tries,
                fixed,
            }));
        }
        // This output comes from the invented script, not from the user's log.
        let verdict = fake.map_or_else(
            || "Different result.".to_string(),
            |why| format!("Rejected: {why}."),
        );
        messages.push(json!({"role": "assistant", "content": answer}));
        messages.push(json!({"role": "user", "content": format!(
            "{verdict} Output:\n{}\nTry again, one code block only.",
            tail_str(&ran.output, 1500)
        )}));
    }
    Ok(None)
}

// ------------------------------------------------------------------ the report

fn error_lines(plan: &Plan) -> String {
    format!("error    {}\n", plan.signature.core_message)
}

pub fn dry_run_text(plan: &Plan, model: &str) -> String {
    let indented: String = plan
        .prompt
        .lines()
        .map(|line| format!("  {line}\n"))
        .collect();
    format!(
        "faultvet repro dry run: nothing was sent\n{}\nA real run sends exactly this to {model}:\n\n{indented}\n\
         It then runs each answer in {} without a network, with {}.\n\n0 network calls\n",
        error_lines(plan),
        plan.image,
        plan.packages.join(" ")
    )
}

pub fn found_text(plan: &Plan, found: &Found, file: &Path) -> String {
    let headline = match found.fixed {
        Fixed::StillFails => "faultvet repro: same error, but the fixed version fails too",
        _ => "faultvet repro: this script raises the same error",
    };
    let fixed = match (found.fixed, &plan.fixed) {
        (Fixed::RunsClean, Some(p)) => format!("runs clean with {}", p.join(" ")),
        (Fixed::StillFails, Some(p)) => format!("does not run clean with {}", p.join(" ")),
        _ => "not checked, pass --fixed <package version> to compare".to_string(),
    };
    format!(
        "{headline}\n{}\nscript   {}\nwith     {}\nin       {}\nfixed    {fixed}\ntries    {} of {MAX_TRIES}\n\n\
         The model never saw your code, only the text in --dry-run. Read the script before you share it.\n",
        error_lines(plan),
        file.display(),
        plan.packages.join(" "),
        plan.image,
        found.tries
    )
}

pub fn not_found_text(plan: &Plan) -> String {
    format!(
        "faultvet repro: no script raised the same error in {MAX_TRIES} tries\n{}\nNothing was saved. The crash may need data, files or packages the log does not show.\nCheck the versions with --with, or try another --model.\n",
        error_lines(plan)
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const LOG: &str = r#"boot user=ana@acme.example DATABASE_URL=postgres://admin:hunter2@10.0.4.7/ledger
Traceback (most recent call last):
  File "/home/jdoe/acme-ledger/app.py", line 14, in charge
    total = acme_secret_rate(customer)
  File "/home/jdoe/acme-ledger/.venv/lib/python3.11/site-packages/openai/lib/_parsing/_responses.py", line 66, in parse_response
    for item in output.content:
TypeError: 'NoneType' object is not iterable
"#;
    const SAME: &str = r#"Traceback (most recent call last):
  File "/work/repro.py", line 9, in <module>
  File "/work/site-packages/openai/lib/_parsing/_responses.py", line 66, in parse_response
    for item in output.content:
TypeError: 'NoneType' object is not iterable
"#;

    fn options() -> Options {
        Options {
            stderr: LOG.into(),
            packages: vec!["openai==3.16.2".into()],
            ..Options::default()
        }
    }

    #[test]
    fn the_prompt_holds_the_library_side_only() {
        let plan = plan(&options()).unwrap();
        assert_eq!(plan.image, "python:3.11-slim");
        assert!(plan.prompt.contains("for item in output.content:"));
        assert!(plan.prompt.contains("'NoneType' object is not iterable"));
        for private in [
            "acme", "ana@", "hunter2", "10.0.4.7", "jdoe", "customer", "app.py",
        ] {
            assert!(!plan.prompt.contains(private), "{private}\n{}", plan.prompt);
        }
    }

    #[test]
    fn the_same_message_from_elsewhere_is_another_bug() {
        let plan = plan(&options()).unwrap();
        assert!(same_error(&plan, SAME));
        assert!(!same_error(
            &plan,
            &SAME.replace("_responses.py", "_other.py")
        ));
        assert!(!same_error(
            &plan,
            &SAME.replace("iterable", "subscriptable")
        ));
        assert!(!same_error(&plan, &SAME.replace("TypeError", "ValueError")));
        assert!(!same_error(&plan, ""));
    }

    #[test]
    fn numbers_and_removed_values_may_differ_but_names_may_not() {
        let p = message_pattern("<Foo at 0x7f01> of <EMAIL> needs 3 (got 'float')");
        assert!(p.is_match("<Foo at 0x55aa> of bob@example.com needs 12 (got 'float')"));
        assert!(!p.is_match("<Foo at 0x55aa> of bob@example.com needs 12 (got 'int')"));
    }

    #[test]
    fn wording_that_depends_on_the_version_is_ignored() {
        let same = |a, b| message_pattern(&plain_words(a)).is_match(&plain_words(b));
        let log = "module 'numpy' has no attribute 'float'.";
        assert!(same(
            log,
            "module 'numpy' has no attribute 'float'. Did you mean: 'cfloat'?"
        ));
        assert!(!same(
            log,
            "module 'numpy' has no attribute 'int'. Did you mean: 'float'?"
        ));
        assert!(same(
            "built with 'LibreSSL 2.8.3'",
            "built with LibreSSL 2.8.3"
        ));
    }

    #[test]
    fn faked_errors_are_refused() {
        let mut plan = plan(&options()).unwrap();
        assert!(faked(
            &plan,
            "raise TypeError(\"'NoneType' object is not iterable\")"
        )
        .is_some());
        assert!(faked(&plan, "if openai.__version__ == '3': pass").is_some());
        assert!(faked(&plan, "client.responses.parse()").is_none());
        plan.frame = None;
        assert!(faked(&plan, "raise TypeError('x' + 'y')").is_some());
    }

    #[test]
    fn only_exact_versions_and_official_images_reach_a_command_line() {
        for bad in [
            "--index-url=x",
            "openai",
            "openai==",
            "git+https://x/y",
            "../x==1",
            "a==1 b",
        ] {
            assert!(package_name(Runtime::Python, bad).is_err(), "{bad}");
        }
        for bad in ["express", "express@latest", "express@git+ssh://x", "-g@1"] {
            assert!(package_name(Runtime::Node, bad).is_err(), "{bad}");
        }
        assert_eq!(package_name(Runtime::Node, "@a/b@1.2.3").unwrap(), "@a/b");
        assert!(checked_image(Runtime::Python, "evil/python:3.11").is_err());
        assert!(checked_image(Runtime::Node, "node:22 --privileged").is_err());
        let fixed = with_fixed(
            Runtime::Python,
            &["a==1".into(), "b==2".into()],
            &["b==3".into()],
        );
        assert_eq!(fixed.unwrap(), ["a==1", "b==3"]);
    }

    #[test]
    fn a_log_without_versions_asks_for_them() {
        let error = plan(&Options {
            packages: vec![],
            ..options()
        })
        .unwrap_err();
        assert!(error.to_string().contains("--with"), "{error}");
    }

    struct Script(Mutex<Vec<&'static str>>, Mutex<Vec<usize>>);
    #[async_trait]
    impl Model for Script {
        async fn ask(&self, messages: &[Value]) -> Result<String> {
            self.1.lock().unwrap().push(messages.len());
            Ok(format!(
                "Here:\n```python\n{}\n```",
                self.0.lock().unwrap().remove(0)
            ))
        }
    }
    /// Prints the error for `good`, and with fixed packages only for `always`.
    struct Fake;
    #[async_trait]
    impl Lab for Fake {
        async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
            let fails = script.contains("always") || (script.contains("good") && !fixed);
            Ok(Outcome {
                code: i32::from(fails),
                output: if fails { SAME.into() } else { String::new() },
            })
        }
    }

    #[tokio::test]
    async fn it_retries_and_then_compares_with_the_fixed_version() {
        let plan = plan(&Options {
            fixed: vec!["openai==3.17.0".into()],
            ..options()
        })
        .unwrap();
        let model = Script(Mutex::new(vec!["wrong", "good"]), Mutex::default());
        let found = search(&plan, &model, &Fake).await.unwrap().unwrap();
        assert_eq!((found.tries, found.fixed), (2, Fixed::RunsClean));
        assert_eq!(found.script.trim(), "good");
        assert_eq!(*model.1.lock().unwrap(), [1, 3]);

        let model = Script(Mutex::new(vec!["always"]), Mutex::default());
        let found = search(&plan, &model, &Fake).await.unwrap().unwrap();
        assert_eq!(found.fixed, Fixed::StillFails);

        let model = Script(Mutex::new(vec!["wrong"; MAX_TRIES]), Mutex::default());
        assert!(search(&plan, &model, &Fake).await.unwrap().is_none());
    }
}
