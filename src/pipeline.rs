//! capture -> strip ANSI -> scrub -> distill -> plan -> search -> dossier.

use std::path::PathBuf;

use crate::distill::{self, version, LangHint};
use crate::output::Report;
use crate::scrub::Scrubber;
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
    let plain = ansi::strip(tail);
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
    let mut signature = distill::distill(&scrubbed, request.lang);

    let mut private = Vec::new();
    if let Some(cwd) = &request.cwd {
        let language = signature.language;
        private = version::local_names(cwd, language);
        for target in &signature.upstream_targets {
            if version::is_local_package(cwd, language, &target.name) {
                private.push(target.name.clone());
            }
        }
        signature
            .upstream_targets
            .retain(|t| !private.iter().any(|p| p.eq_ignore_ascii_case(&t.name)));
        version::probe(cwd, language, &mut signature.upstream_targets);
    }

    let queries = search::plan_queries(&signature, &private, &scrubber);
    Ok(Report {
        signature,
        queries,
        scrub_stats,
        max_tokens: request.max_tokens,
        scrubber,
    })
}

/// [`prepare`] with what this machine knows about its user.
pub fn prepare_local(request: &Request) -> Result<Report, InputError> {
    prepare(request, Scrubber::from_env())
}
