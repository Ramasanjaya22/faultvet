//! Query planning, the provider trait and the three-lane fan-out.
//!
//! Queries are the only text that leaves the machine. They are built from the
//! signature of the scrubbed log, scrubbed a second time, and stripped of
//! placeholders and of names that belong to the local project.

use std::sync::LazyLock;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use futures::future::join_all;
use regex::{Captures, Regex};
use serde::Serialize;

use crate::distill::{truncate_chars, ErrorSignature, Language, VersionSource};
use crate::scrub::Scrubber;

pub mod exa;

/// Time each lane gets before the others are returned without it.
pub const LANE_TIMEOUT: Duration = Duration::from_secs(8);
/// Results requested from each lane.
pub const RESULTS_PER_LANE: usize = 5;
const MAX_QUERY_CHARS: usize = 400;

const GITHUB: &[&str] = &["github.com"];
const JS_DOMAINS: &[&str] = &[
    "nextjs.org",
    "vite.dev",
    "bun.sh",
    "nodejs.org",
    "typescriptlang.org",
    "stackoverflow.com",
];
const PYTHON_DOMAINS: &[&str] = &[
    "discuss.python.org",
    "docs.python.org",
    "pypi.org",
    "stackoverflow.com",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Issues,
    Changes,
    Ecosystem,
}

impl Lane {
    pub fn label(self) -> &'static str {
        match self {
            Self::Issues => "issues",
            Self::Changes => "changes",
            Self::Ecosystem => "ecosystem",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchQuery {
    pub lane: Lane,
    /// [`Lane::label`].
    pub name: String,
    pub query: String,
    pub include_domains: Vec<String>,
    pub num_results: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub published_date: Option<String>,
    pub highlights: Vec<String>,
}

#[async_trait]
pub trait SearchProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>>;
}

#[derive(Debug, Clone)]
pub struct LaneResult {
    pub lane: Lane,
    /// The hits, or why there are none.
    pub outcome: Result<Vec<SearchHit>, String>,
}

/// Runs every query at once. A slow or failing lane never takes down the rest.
pub async fn fan_out(
    provider: &dyn SearchProvider,
    queries: &[SearchQuery],
    timeout: Duration,
) -> Vec<LaneResult> {
    join_all(queries.iter().cloned().map(|query| async move {
        let lane = query.lane;
        let outcome = match tokio::time::timeout(timeout, provider.search(query)).await {
            Ok(Ok(hits)) => Ok(hits),
            Ok(Err(error)) => Err(format!("{error:#}")),
            Err(_) => Err(format!("timed out after {}s", timeout.as_secs_f32())),
        };
        LaneResult { lane, outcome }
    }))
    .await
}

/// Builds the three lane queries. `private` holds names of the local project,
/// which are removed; `scrubber` gets one more pass over the final text.
pub fn plan_queries(
    signature: &ErrorSignature,
    private: &[String],
    scrubber: &Scrubber,
) -> Vec<SearchQuery> {
    let clean = |text: &str| -> String {
        let (scrubbed, _) = scrubber.scrub(text);
        let public = without_private(&without_aliases(&without_urls(&scrubbed)), private);
        truncate_chars(&without_placeholders(&public), MAX_QUERY_CHARS)
    };

    let primary = signature.upstream_targets.first();
    let package = primary.map_or("", |t| t.registry_name());
    let version = primary
        .filter(|t| t.version_source == Some(VersionSource::Installed))
        .and_then(|t| t.version.as_deref())
        .map_or("", release_number);
    let message = clean(&signature.core_message);
    let code = signature
        .error_code
        .as_deref()
        .filter(|code| !message.contains(code))
        .unwrap_or("");

    let base = words(&[package, code, &message]);
    if base.is_empty() {
        // Nothing public is left, so there is nothing worth sending.
        return Vec::new();
    }
    let domains = match signature.language {
        Language::JsTs => JS_DOMAINS,
        Language::Python => PYTHON_DOMAINS,
        Language::Unknown => &["stackoverflow.com"],
    };
    let query = |lane, text: String, domains: &[&str]| SearchQuery {
        lane,
        name: lane.label().to_string(),
        query: truncate_chars(&text, MAX_QUERY_CHARS),
        include_domains: domains.iter().map(|d| d.to_string()).collect(),
        num_results: RESULTS_PER_LANE,
    };
    vec![
        query(Lane::Issues, words(&["GitHub issue:", &base]), GITHUB),
        query(
            Lane::Changes,
            words(&[
                "Pull request, release notes or changelog fixing",
                package,
                version,
                code,
                &message,
            ]),
            GITHUB,
        ),
        query(Lane::Ecosystem, base.clone(), domains),
    ]
}

/// The three queries for a signature, when there is no project directory whose
/// names need removing. [`plan_queries`] is the full form.
pub fn build_lane_queries(signature: &ErrorSignature) -> Vec<SearchQuery> {
    plan_queries(signature, &[], &Scrubber::from_env())
}

/// Joins the non-empty parts.
fn words(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `1.2.3` of `1.2.3-acme.4`: a suffix can name a private fork.
fn release_number(version: &str) -> &str {
    let end = version
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(version.len());
    version[..end].trim_end_matches('.')
}

/// A URL in an error can name a private host and rarely helps a search.
fn without_urls(text: &str) -> String {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:\b(?:see|visit|at)\s+)?\b[a-z][a-z0-9+.\-]*://[^\s"'`()<>]*…?"#)
            .expect("url regex")
    });
    URL.replace_all(text, "").into_owned()
}

/// `@/x`, `~/x`, `#x/y` and `./x` point into the user's own tree by convention.
fn without_aliases(text: &str) -> String {
    static ALIAS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(["'`])(?:(?:~|@|\.\.?|#[\w\-]*)/)[^"'`\s]*"#).expect("alias regex")
    });
    ALIAS.replace_all(text, "$1").into_owned()
}

/// Placeholders mean nothing to a search engine.
pub fn without_placeholders(text: &str) -> String {
    static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"<(?:LOCAL_PATH|SECRET|PRIVATE_IP|IP|INTERNAL_HOST|PRIVATE_REPO|PROJECT|PII|ADDR|UUID|TIME|PID|EMAIL|USER|HOST|HEX|MAC)>(?:[/:@][^\s"'`()]*)?"#,
        )
        .expect("placeholder regex")
    });
    let text = PLACEHOLDER.replace_all(text, "");
    let text = text.replace("''", "").replace("\"\"", "").replace("``", "");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes module references rooted in the local project. A plain word such as
/// `app` is only removed where it is quoted or dotted, so prose survives.
fn without_private(text: &str, private: &[String]) -> String {
    if private.is_empty() {
        return text.to_string();
    }
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@?[\w\-]+(?:[./][\w\-]+)*").expect("token regex"));
    TOKEN
        .replace_all(text, |caps: &Captures<'_>| {
            let whole = caps.get(0).map_or("", |m| m.as_str());
            let at = caps.get(0).map_or(0, |m| m.start());
            let quoted = text[..at].ends_with(['\'', '"', '`']);
            let is_local = private.iter().any(|name| {
                let Some(rest) = strip_prefix_ignore_case(whole, name) else {
                    return false;
                };
                let rooted = rest.is_empty() || rest.starts_with(['.', '/']);
                let distinctive = name.contains(['_', '-', '@', '/']);
                rooted && (distinctive || quoted || !rest.is_empty())
            });
            if is_local {
                String::new()
            } else {
                whole.to_string()
            }
        })
        .into_owned()
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}
