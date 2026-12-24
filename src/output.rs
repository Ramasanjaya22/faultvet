//! The report as chat-friendly Markdown or JSON, within the token budget.

use serde::Serialize;

use crate::distill::{truncate_chars, ErrorSignature};
use crate::scrub::{ScrubStats, Scrubber};
use crate::search::SearchQuery;

/// What the offline half of the pipeline produced.
#[derive(Debug, Clone)]
pub struct Report {
    pub signature: ErrorSignature,
    pub queries: Vec<SearchQuery>,
    pub scrub_stats: ScrubStats,
    pub max_tokens: usize,
    /// For cleaning what comes back from the web.
    pub scrubber: Scrubber,
}

/// A rough, provider-independent estimate: four characters to a token.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Inline code cannot contain a backtick.
fn code(text: &str) -> String {
    format!("`{}`", text.replace('`', "'"))
}

fn signature_lines(signature: &ErrorSignature) -> String {
    let mut line = String::from("**Distilled Error:** ");
    if let Some(error_code) = &signature.error_code {
        line.push_str(&code(error_code));
        line.push_str(" — ");
    }
    // Python headlines start with the class, which is already shown as the code.
    let message = signature
        .error_code
        .as_deref()
        .and_then(|c| signature.core_message.strip_prefix(c))
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(&signature.core_message);
    line.push_str(&code(message));
    if !signature.upstream_targets.is_empty() {
        let targets: Vec<String> = signature
            .upstream_targets
            .iter()
            .map(|t| code(&t.label()))
            .collect();
        line.push_str(&format!(" ({})", targets.join(", ")));
    }
    line.push('\n');
    if let Some(root) = &signature.root_cause {
        line.push_str(&format!("**Root Cause:** {}\n", code(root)));
    }
    line
}

fn scrub_summary(stats: &ScrubStats) -> String {
    format!(
        "stripped ANSI | scrubbed {} local paths, {} secrets/addrs",
        stats.local_paths,
        stats.secrets_and_addresses()
    )
}

/// Cuts to the budget. The last resort after the structured trimming.
pub fn enforce_budget(text: String, max_tokens: usize) -> String {
    truncate_chars(&text, max_tokens.saturating_mul(4))
}

/// The scrubbed signature and the planned queries; nothing was sent.
pub fn dry_run_markdown(report: &Report) -> String {
    let mut out = String::from("**Dry Run** — nothing was sent.\n");
    out.push_str(&signature_lines(&report.signature));
    out.push_str("\n**Planned Queries:**\n");
    for (i, query) in report.queries.iter().enumerate() {
        out.push_str(&format!(
            "{}. `[{}]` {} _({})_\n",
            i + 1,
            query.lane.label(),
            code(&query.query),
            query.include_domains.join(", ")
        ));
    }
    let footer = format!(
        "\n_Privacy Audit: 0 network calls_\n_Local: {}_\n",
        scrub_summary(&report.scrub_stats)
    );
    // The audit line is never the part that gets cut.
    let room = report.max_tokens.saturating_mul(4).saturating_sub(footer.chars().count());
    truncate_chars(&out, room) + &footer
}

#[derive(Serialize)]
struct DryRunJson<'a> {
    dry_run: bool,
    network_calls: usize,
    signature: &'a ErrorSignature,
    queries: &'a [SearchQuery],
    scrub_stats: &'a ScrubStats,
}

pub fn dry_run_json(report: &Report) -> String {
    let mut signature = report.signature.clone();
    let mut queries = report.queries.clone();
    loop {
        let body = serde_json::to_string(&DryRunJson {
            dry_run: true,
            network_calls: 0,
            signature: &signature,
            queries: &queries,
            scrub_stats: &report.scrub_stats,
        })
        .unwrap_or_default();
        if estimate_tokens(&body) <= report.max_tokens || !shrink(&mut signature, &mut queries) {
            return body;
        }
    }
}

/// Drops the least important part of an over-budget JSON body. JSON cannot be
/// cut mid-way, so fields go whole.
pub(crate) fn shrink(signature: &mut ErrorSignature, queries: &mut Vec<SearchQuery>) -> bool {
    if queries.pop().is_some() || signature.root_cause.take().is_some() {
        true
    } else if !signature.symbols.is_empty() {
        signature.symbols.clear();
        true
    } else if !signature.upstream_targets.is_empty() {
        signature.upstream_targets.pop();
        true
    } else if signature.core_message.chars().count() > 40 {
        signature.core_message = truncate_chars(&signature.core_message, 40);
        true
    } else {
        false
    }
}
