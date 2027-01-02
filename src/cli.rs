//! Command line definition.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::distill::LangHint;
use crate::pipeline::{DEFAULT_MAX_TOKENS, MIN_MAX_TOKENS};

/// Privacy-safe crash and build-error debugger. With no subcommand it serves
/// MCP over stdio.
#[derive(Debug, Parser)]
#[command(name = "faultvet", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    #[command(flatten)]
    pub color: colorchoice_clap::Color,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Serve the MCP JSON-RPC 2.0 server on stdio (the default)
    Mcp,
    /// Diagnose stderr read from stdin (last 256 KB)
    Diagnose(DiagnoseArgs),
    /// Experimental: write a script that raises the same error with invented data
    Repro(ReproArgs),
    /// Experimental: cut a crashing Python file down to the lines that still raise the error
    Shrink(ShrinkArgs),
    /// Print the bundled Agent Skill to stdout
    PrintSkill,
    /// Print an MCP config snippet for this executable to stdout
    PrintConfig {
        /// The application the snippet is for
        #[arg(long, value_enum, default_value_t = Client::Generic)]
        client: Client,
    },
    /// Run a command, capture its stderr tail to a local log on failure.
    Run {
        /// File to write the log tail to on non-zero exit [default: .faultvet-last.log]
        #[arg(short = 'o', long = "out", default_value = ".faultvet-last.log")]
        out: PathBuf,
        /// Working directory for the child [default: current directory]
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Extra environment for the child, KEY=value
        #[arg(long = "env", value_name = "KEY=value")]
        env: Vec<String>,
        #[arg(last = true, required = true)]
        command: Vec<std::ffi::OsString>,
    },
    /// Check the local setup; reads only, makes no network calls
    Doctor {
        /// Project directory to look for the skill in [default: current]
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Client {
    Generic,
    Cursor,
    Claude,
    Opencode,
}

#[derive(Debug, Args)]
pub struct DiagnoseArgs {
    /// Show the scrubbed signature and queries; make no network calls
    #[arg(long)]
    pub dry_run: bool,
    /// Language of the log
    #[arg(long, value_enum, default_value_t = Lang::Auto)]
    pub lang: Lang,
    /// Project directory, used locally to look up package versions
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Upper bound on the report size, estimated at four characters a token
    #[arg(long, default_value_t = DEFAULT_MAX_TOKENS, value_parser = budget)]
    pub max_tokens: usize,
    /// Print JSON instead of text
    #[arg(long)]
    pub json: bool,
    /// Read the log from a file (last 256 KB) instead of stdin.
    #[arg(long = "stderr-file", value_name = "PATH")]
    pub stderr_file: Option<PathBuf>,
    /// Use three parallel search lanes (ecosystem + issues + changes) instead
    /// of the adaptive 1->2 default.
    #[arg(long)]
    pub deep: bool,
}

/// Needs docker, uv for Python or npm for Node, and a model endpoint
/// (NEBIUS_API_KEY, or FAULTVET_MODEL_URL for another one).
#[derive(Debug, Args)]
pub struct ReproArgs {
    /// Print the exact prompt; make no network calls
    #[arg(long)]
    pub dry_run: bool,
    /// Read the log from a file (last 256 KB) instead of stdin
    #[arg(long = "stderr-file", value_name = "PATH")]
    pub stderr_file: Option<PathBuf>,
    /// Project directory, used locally to look up package versions
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Language of the log
    #[arg(long, value_enum, default_value_t = Lang::Auto)]
    pub lang: Lang,
    /// Package that fails, with its exact version; repeat for more
    #[arg(long = "with", value_name = "PACKAGE")]
    pub packages: Vec<String>,
    /// Version that works; the script must run clean with it
    #[arg(long, value_name = "PACKAGE")]
    pub fixed: Vec<String>,
    /// Official python or node image [default: from the log]
    #[arg(long)]
    pub image: Option<String>,
    /// Model that writes the script
    #[arg(long, default_value = crate::repro::DEFAULT_MODEL)]
    pub model: String,
    /// Where to save the script [default: faultvet-repro.py or .js]
    #[arg(short = 'o', long)]
    pub out: Option<PathBuf>,
}

/// Needs docker and uv. Every candidate runs without a network, with the
/// failing packages and, when given, the fixed ones. Nothing leaves this
/// machine unless --model is set.
#[derive(Debug, Args)]
pub struct ShrinkArgs {
    /// The Python file that crashes
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    /// Its error log; by default the file is run once to get it
    #[arg(long = "stderr-file", value_name = "PATH")]
    pub stderr_file: Option<PathBuf>,
    /// Project directory, used locally to look up package versions and
    /// to scrub its paths
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Language of the file
    #[arg(long, value_enum, default_value_t = Lang::Auto)]
    pub lang: Lang,
    /// Package that fails, with its exact version; repeat for more
    #[arg(long = "with", value_name = "PACKAGE")]
    pub packages: Vec<String>,
    /// Version that works; every kept candidate must run clean with it
    #[arg(long, value_name = "PACKAGE")]
    pub fixed: Vec<String>,
    /// Official python image [default: from the log, or python:3.12-slim]
    #[arg(long)]
    pub image: Option<String>,
    /// Also ask this model for a shorter file (FAULTVET_MODEL_URL or
    /// NEBIUS_API_KEY); off by default
    #[arg(long)]
    pub model: Option<String>,
    /// A private value that must not be in the result; it fails the run if
    /// the error needs it. Repeat for more. It lands in your shell history,
    /// so prefer --secrets-file
    #[arg(long = "secret", value_name = "VALUE")]
    pub secrets: Vec<String>,
    /// A file of private values, one per line, that must not be in the
    /// result (blank lines and lines starting with # are skipped)
    #[arg(long = "secrets-file", value_name = "PATH")]
    pub secrets_file: Option<PathBuf>,
    /// Only check that the regression holds for the file; change nothing
    #[arg(long)]
    pub check: bool,
    /// Where to save the result [default: faultvet-shrink.py]
    #[arg(short = 'o', long)]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Lang {
    Auto,
    Ts,
    Python,
}

impl From<Lang> for LangHint {
    fn from(lang: Lang) -> Self {
        match lang {
            Lang::Auto => Self::Auto,
            Lang::Ts => Self::Ts,
            Lang::Python => Self::Python,
        }
    }
}

fn budget(value: &str) -> Result<usize, String> {
    value
        .parse()
        .ok()
        .filter(|n| *n >= MIN_MAX_TOKENS)
        .ok_or_else(|| format!("expected an integer of at least {MIN_MAX_TOKENS}"))
}
