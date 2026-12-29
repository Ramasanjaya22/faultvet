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
