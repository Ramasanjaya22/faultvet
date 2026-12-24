//! capture -> strip ANSI -> scrub -> distill -> plan -> search -> dossier.

use std::path::PathBuf;
use std::time::Duration;

use crate::distill::{self, LangHint};
use crate::dossier::{self, Dossier, LaneFailure};
use crate::output::{self, Report};
use crate::scrub::Scrubber;
use crate::search::exa::ExaProvider;
use crate::search::{SearchProvider, LANE_TIMEOUT};
use crate::{ansi, capture, search};

pub const DEFAULT_MAX_TOKENS: usize = 1200;
/// Below this the report cannot carry its own headline.
pub const MIN_MAX_TOKENS: usize = 200;

#[derive(Debug, Clone)]
pub struct Request {
    pub stderr: String,
    /// Used locally for versions and scrubbing. Never sent.
    pub cwd: Option<PathBuf>,
    pub lang: LangHint,
    pub max_tokens: usize,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            stderr: String::new(),
            cwd: None,
            lang: LangHint::Auto,
            max_tokens: DEFAULT_MAX_TOKENS,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InputError {
    #[error("stderr is empty: nothing to diagnose")]
    Empty,
    #[error("max_tokens must be at least {MIN_MAX_TOKENS}")]
    BudgetTooSmall,
}

/// Everything that happens on this machine. Makes no network calls.
pub fn prepare(request: &Request, scrubber: Scrubber) -> Result<Report, InputError> {
    if request.max_tokens < MIN_MAX_TOKENS {
        return Err(InputError::BudgetTooSmall);
    }
    let tail = capture::tail_str(&request.stderr, capture::MAX_INPUT_BYTES);
    let plain = ansi::strip_ansi(tail);
    if plain.trim().is_empty() {
        return Err(InputError::Empty);
    }

    let mut scrubber = scrubber;
    if let Ok(current) = std::env::current_dir() {
        scrubber = scrubber.with_cwd(&current);
    }
    if let Some(cwd) = &request.cwd {
        scrubber = scrubber.with_cwd(cwd);
    }
    let (scrubbed, scrub_stats) = scrubber.scrub(&plain);
    let mut signature = distill::distill(&scrubbed, Some(request.lang), None);
    let private = request
        .cwd
        .as_deref()
        .map_or_else(Vec::new, |cwd| distill::apply_project(&mut signature, cwd));

    let queries = search::plan_queries(&signature, &private, &scrubber);
    Ok(Report {
        signature,
        queries,
        scrub_stats,
        max_tokens: request.max_tokens,
        scrubber,
    })
}

/// Why there is no dossier. An unanswered search must never read as "nothing
/// found upstream".
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("nothing searchable is left after scrubbing; read the log locally")]
    NothingToSearch,
    /// Two lines: what happened, then what to do.
    #[error("{0}")]
    AllLanesFailed(String),
}

/// Words the failure that all the lanes share, if they share one.
fn all_lanes_failed(failures: &[LaneFailure]) -> String {
    let every = |marker: &str| failures.iter().all(|f| f.error.contains(marker));
    let (what, action) = if every("HTTP 429") {
        ("Exa rate limited the search", "Retry shortly")
    } else if every("HTTP 401") || every("HTTP 403") {
        ("Exa rejected the API key", "Check EXA_API_KEY")
    } else if every("HTTP 402") {
        ("Exa refused the search", "Check the Exa account's credits")
    } else if every("timed out") {
        ("Exa did not answer in time", "Retry")
    } else if every("Exa request failed") {
        ("Could not reach api.exa.ai", "Check the network or proxy")
    } else {
        ("Every search lane failed", "Retry")
    };
    let detail = failures
        .first()
        .map_or("", |f| f.error.as_str())
        .replace(['\r', '\n'], " ");
    format!(
        "{what}, so upstream is unknown ({detail}).\n\
         {action}, or run with --dry-run (MCP: dry_run: true) to see the queries without any network call."
    )
}

/// The networked half: sends the planned queries and builds the evidence.
pub async fn investigate(
    report: &Report,
    provider: &dyn SearchProvider,
    timeout: Duration,
) -> Result<Dossier, SearchError> {
    if report.queries.is_empty() {
        return Err(SearchError::NothingToSearch);
    }
    let results = search::fan_out(provider, &report.queries, timeout).await;
    let dossier = dossier::build(&report.signature, results, &report.scrubber);
    if dossier.lane_failures.len() == dossier.lanes_queried {
        let why = all_lanes_failed(&dossier.lane_failures);
        return Err(SearchError::AllLanesFailed(why));
    }
    Ok(dossier)
}

/// The whole run as the CLI and the MCP tool see it.
pub async fn diagnose(request: &Request, dry_run: bool, json: bool) -> anyhow::Result<String> {
    let report = prepare_local(request)?;
    if dry_run {
        return Ok(if json {
            output::dry_run_json(&report)
        } else {
            output::dry_run_markdown(&report)
        });
    }
    let provider = ExaProvider::from_env()?;
    let dossier = investigate(&report, &provider, LANE_TIMEOUT).await?;
    Ok(if json {
        output::json(&report, &dossier)
    } else {
        output::markdown(&report, &dossier)
    })
}

/// [`prepare`] with what this machine knows about its user.
pub fn prepare_local(request: &Request) -> Result<Report, InputError> {
    prepare(request, Scrubber::from_env())
}
