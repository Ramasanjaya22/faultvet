//! The report as text or JSON, within the token budget.
//!
//! Agent apps show a tool's text as it is and often fold it after three lines,
//! so the text carries no Markdown marks and those lines hold the answer.

use serde::Serialize;

use crate::distill::{truncate_chars, ErrorSignature, Language};
use crate::dossier::{cited_links, Dossier, Evidence, LaneFailure, SignalStrength};
use crate::scrub::{ScrubStats, Scrubber};
use crate::search::SearchQuery;

const NO_SIGNAL: &str = "No matching upstream issues, PRs, or releases found. Treat as a local code or configuration issue.";
const NO_SIGNAL_BUT_CITED: &str = "The search found no matching upstream issues, PRs, or releases, but the error itself links to a page: read it before treating this as a local issue.";
/// A user's own mistake often has an issue with the same message.
const STRONG_MEANS: &str = "A matching page exists. The cause can still be local: compare before changing code or versions.\n";
const UNKNOWN_SIGNAL: &str = "Upstream status is unknown because one or more search lanes failed. Empty results from the remaining lanes do not rule out matching upstream issues, PRs, or releases.";

/// What the offline half of the pipeline produced.
#[derive(Debug, Clone)]
pub struct Report {
    pub signature: ErrorSignature,
    pub queries: Vec<SearchQuery>,
    pub scrub_stats: ScrubStats,
    pub max_tokens: usize,
    pub deep: bool,
    pub short_circuited: bool,
    /// For cleaning what comes back from the web.
    pub scrubber: Scrubber,
}

/// A rough, provider-independent estimate: four characters to a token.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// One field is one line, whatever the log or the page put in it.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `field` bounds the free text.
fn signature_lines(signature: &ErrorSignature, field: usize) -> String {
    let language = match signature.language {
        Language::JsTs => " (JS/TS)",
        Language::Python => " (Python)",
        Language::Unknown => "",
    };
    // Python headlines start with the class, which is already shown as the code.
    let message = signature
        .error_code
        .as_deref()
        .and_then(|c| signature.core_message.strip_prefix(c))
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(&signature.core_message);
    let targets: Vec<String> = signature
        .upstream_targets
        .iter()
        .map(|t| t.label())
        .collect();
    let mut head = signature.error_code.clone().unwrap_or_default();
    if !targets.is_empty() {
        let join = if head.is_empty() { "in " } else { " in " };
        head.push_str(&format!("{join}{}", targets.join(", ")));
    }
    let message = one_line(&truncate_chars(message, field));
    let mut out = if head.is_empty() {
        format!("error    {message}{language}\n")
    } else {
        format!("error    {head}{language}\n         {message}\n")
    };
    if let Some(root) = &signature.root_cause {
        let root = one_line(&truncate_chars(root, field));
        out.push_str(&format!("cause    {root}\n"));
    }
    out
}

/// Cuts to the budget. The last resort after the structured trimming.
pub fn enforce_budget(text: String, max_tokens: usize) -> String {
    truncate_chars(&text, max_tokens.saturating_mul(4))
}

fn signal_line(dossier: &Dossier) -> String {
    if dossier.short_circuited {
        return "upstream NONE: local-only error, 0 searches\n".to_string();
    }
    let label = dossier.signal_strength.label();
    let hits = dossier.matching_hits;
    let kind = match dossier.signal_strength {
        SignalStrength::Weak => "loosely related",
        _ => "matching",
    };
    let lanes = match dossier.signal_strength {
        SignalStrength::None => dossier.lanes_queried - dossier.lane_failures.len(),
        _ => dossier.matching_lanes,
    };
    format!(
        "upstream {label}: {hits} {kind} page{} from {lanes} search{}\n",
        if hits == 1 { "" } else { "s" },
        if lanes == 1 { "" } else { "es" },
    )
}

/// Links the error message contains that the evidence does not already list.
fn cited_line(signature: &ErrorSignature, evidence: &[Evidence]) -> String {
    let links: Vec<String> = cited_links(signature)
        .into_iter()
        .filter(|link| !evidence.iter().any(|e| e.cited && same_page(&e.url, link)))
        .collect();
    if links.is_empty() {
        return String::new();
    }
    format!("Linked in the error: {}\n", links.join(" "))
}

fn same_page(a: &str, b: &str) -> bool {
    a.trim_end_matches('/').eq_ignore_ascii_case(b)
}

fn evidence_block(index: usize, evidence: &Evidence, quote: usize) -> String {
    let mut block = format!(
        "\n{}  {:<8} {}\n",
        index + 1,
        evidence.tier.label(),
        // A page title must not turn into a link in a chat that renders Markdown.
        one_line(&evidence.title).replace("](", "] (")
    );
    block.push_str(&format!("            {}", evidence.url));
    if let Some(date) = &evidence.published_date {
        block.push_str(&format!("  {date}"));
    }
    block.push('\n');
    if let Some(delta) = &evidence.semver_delta {
        block.push_str(&format!(
            "            Local version delta: {delta}; not a fix verdict.\n"
        ));
    }
    // One short quote: the report is read in a narrow sidebar.
    if let Some(first) = evidence.scrubbed_highlights.first().filter(|_| quote > 0) {
        let source = evidence
            .url
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;");
        let untrusted = one_line(&truncate_chars(first, quote))
            .replace("</untrusted_web_evidence", "< /untrusted_web_evidence");
        block.push_str(&format!(
            "            <untrusted_web_evidence source=\"{source}\">{untrusted}</untrusted_web_evidence>\n"
        ));
    }
    block
}

fn failed_lanes(failures: &[LaneFailure]) -> String {
    if failures.is_empty() {
        return String::new();
    }
    let list: Vec<String> = failures
        .iter()
        .map(|f| format!("{} ({})", f.lane.label(), f.error))
        .collect();
    format!(
        "\nSearch incomplete, lanes unavailable: {}\n",
        list.join(", ")
    )
}

/// The footer states its own size, so it is measured until it stops changing.
fn with_footer(body: &str, live_queries: usize) -> String {
    let mut tokens = 0;
    loop {
        let text = format!(
            "{body}\n{live_queries} live quer{}, {tokens} tokens\n",
            if live_queries == 1 { "y" } else { "ies" }
        );
        let actual = estimate_tokens(&text);
        if actual <= tokens {
            return text;
        }
        tokens = actual;
    }
}

fn no_signal_note(dossier: &Dossier, cited: bool) -> Option<&'static str> {
    (dossier.signal_strength == SignalStrength::None).then_some({
        if !dossier.lane_failures.is_empty() {
            UNKNOWN_SIGNAL
        } else if cited {
            NO_SIGNAL_BUT_CITED
        } else {
            NO_SIGNAL
        }
    })
}

/// The Evidence Dossier. Over budget, quotes shrink first, then the lowest
/// ranked evidence goes.
pub fn markdown(report: &Report, dossier: &Dossier) -> String {
    let cited = cited_links(&report.signature);
    let render = |items: usize, quote: usize| {
        let mut body = signal_line(dossier);
        body.push_str(&signature_lines(&report.signature, usize::MAX));
        body.push_str(&removed_line(&report.scrub_stats));
        let shown = &dossier.evidence[..items.min(dossier.evidence.len())];
        body.push_str(&cited_line(&report.signature, shown));
        if let Some(note) = no_signal_note(dossier, !cited.is_empty()) {
            body.push_str(&format!("\n{note}\n"));
        } else {
            if dossier.signal_strength == SignalStrength::Strong {
                body.push_str(&format!("\n{STRONG_MEANS}"));
            }
            for (i, evidence) in dossier.evidence.iter().take(items).enumerate() {
                body.push_str(&evidence_block(i, evidence, quote));
            }
        }
        body.push_str(&failed_lanes(&dossier.lane_failures));
        with_footer(&body, dossier.api_calls)
    };
    let fits = |text: &str| estimate_tokens(text) <= report.max_tokens;

    let all = dossier.evidence.len();
    let attempts = [200, 120]
        .map(|quote| (all, quote))
        .into_iter()
        .chain((1..all).rev().map(|items| (items, 120)))
        .chain((1..=all).rev().map(|items| (items, 0)));
    for (items, quote) in attempts {
        let text = render(items, quote);
        if fits(&text) {
            return text;
        }
    }
    let text = render(0, 0);
    if fits(&text) {
        return text;
    }
    // The headline, partial-search warning and audit line survive truncation.
    let mut head = signal_line(dossier);
    if !dossier.lane_failures.is_empty() {
        head.push_str("Search incomplete.\n");
    }
    head.push_str(&removed_line(&report.scrub_stats));
    head.push_str(&signature_lines(&report.signature, usize::MAX));
    let footer = with_footer("", dossier.api_calls);
    let room = report
        .max_tokens
        .saturating_mul(4)
        .saturating_sub(footer.chars().count() + 12);
    with_footer(&truncate_chars(&head, room), dossier.api_calls)
}

#[derive(Serialize)]
struct DossierJson<'a> {
    signal_strength: SignalStrength,
    matching_hits: usize,
    matching_lanes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
    signature: &'a ErrorSignature,
    /// GitHub pages the error message links to, found or not.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    cited_links: &'a [String],
    evidence: &'a [Evidence],
    lane_failures: &'a [LaneFailure],
    short_circuited: bool,
    api_calls: usize,
    lanes_executed: &'a [crate::search::Lane],
    scrub_stats: &'a ScrubStats,
    dry_run: Option<bool>,
    estimated_tokens: usize,
}

pub fn json(report: &Report, dossier: &Dossier) -> String {
    let mut signature = report.signature.clone();
    let mut evidence = dossier.evidence.clone();
    let cited = cited_links(&signature);
    let mut quote = 300;
    loop {
        let body = serde_json::to_string(&DossierJson {
            signal_strength: dossier.signal_strength,
            matching_hits: dossier.matching_hits,
            matching_lanes: dossier.matching_lanes,
            note: no_signal_note(dossier, !cited.is_empty()),
            signature: &signature,
            cited_links: &cited,
            evidence: &evidence,
            lane_failures: &dossier.lane_failures,
            short_circuited: dossier.short_circuited,
            api_calls: dossier.api_calls,
            lanes_executed: &dossier.lanes_executed,
            scrub_stats: &report.scrub_stats,
            dry_run: None,
            estimated_tokens: 0,
        })
        .map(with_estimated_tokens)
        .unwrap_or_default();
        if estimate_tokens(&body) <= report.max_tokens {
            return body;
        }
        if quote > 60 {
            quote /= 2;
            for item in &mut evidence {
                for highlight in &mut item.scrubbed_highlights {
                    *highlight = truncate_chars(highlight, quote);
                }
            }
        } else if evidence.iter().any(|e| !e.scrubbed_highlights.is_empty()) {
            for item in &mut evidence {
                item.scrubbed_highlights.clear();
                item.matched_terms.clear();
            }
        } else if evidence.pop().is_none() && !shrink(&mut signature, &mut Vec::new()) {
            return body;
        }
    }
}

/// Adds a self-consistent size field without ever slicing structured JSON.
fn with_estimated_tokens(body: String) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return body;
    };
    let mut tokens = estimate_tokens(&body);
    for _ in 0..4 {
        value["estimated_tokens"] = serde_json::json!(tokens);
        let text = serde_json::to_string(&value).unwrap_or_else(|_| body.clone());
        let updated = estimate_tokens(&text);
        if updated == tokens {
            return text;
        }
        tokens = updated;
    }
    serde_json::to_string(&value).unwrap_or(body)
}

/// What was replaced, by kind. Kinds with nothing to report are left out.
fn removed_line(stats: &ScrubStats) -> String {
    let kinds = [
        (stats.local_paths, "local path", "local paths"),
        (stats.secrets, "secret", "secrets"),
        (
            stats.high_entropy,
            "high-entropy secret",
            "high-entropy secrets",
        ),
        (stats.ip_addresses, "IP address", "IP addresses"),
        (stats.internal_hosts, "internal host", "internal hosts"),
        (stats.hex_addresses, "memory address", "memory addresses"),
        (stats.emails, "email address", "email addresses"),
        (stats.usernames, "user name", "user names"),
        (stats.project_names, "project name", "project names"),
        (
            stats.personal,
            "personal or data value",
            "personal or data values",
        ),
        (stats.uuids, "UUID", "UUIDs"),
        (stats.timestamps, "timestamp", "timestamps"),
        (stats.pids, "process ID", "process IDs"),
    ];
    let list: Vec<String> = kinds
        .iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!("{n} {}", if *n == 1 { one } else { many }))
        .collect();
    if list.is_empty() {
        "removed  nothing: no scrubber pattern matched\n".into()
    } else {
        format!("removed  {}\n", list.join(", "))
    }
}

/// What was removed, the error and the planned queries.
fn dry_run_body(report: &Report, field: usize, domains: bool) -> String {
    let signature = &report.signature;
    let mut out = String::from("faultvet dry run: nothing was sent\n");
    out.push_str(&removed_line(&report.scrub_stats));
    out.push_str(&signature_lines(signature, field));

    let cited = cited_links(signature);
    if !cited.is_empty() {
        out.push_str(&format!(
            "Linked in the error (not sent): {}\n",
            cited.join(" ")
        ));
    }

    out.push('\n');
    if report.queries.is_empty() {
        if report.short_circuited {
            out.push_str("No queries: local-only error, upstream lookup skipped.\n");
        } else {
            out.push_str("No queries: nothing searchable is left after scrubbing.\n");
        }
        return out;
    }
    out.push_str("A live run sends exactly these to api.exa.ai:\n");
    for (i, query) in report.queries.iter().enumerate() {
        out.push_str(&format!(
            "{}  {:<9}  {}\n",
            i + 1,
            query.lane.label(),
            query.query
        ));
        if domains {
            out.push_str(&format!(
                "              only on {}\n",
                query.include_domains.join(", ")
            ));
        }
    }
    out
}

/// The redactions, the signature and the planned queries; nothing was sent.
pub fn dry_run_markdown(report: &Report) -> String {
    const FOOTER: &str = "\n0 network calls\n";
    // A preview that lost part of a query must say so.
    const CUT: &str = "\n(cut to fit max_tokens: raise it to see every query)\n";
    // The audit line is never the part that gets cut.
    let room = report
        .max_tokens
        .saturating_mul(4)
        .saturating_sub(FOOTER.chars().count());
    for (field, domains) in [(usize::MAX, true), (120, true), (120, false)] {
        let body = dry_run_body(report, field, domains);
        if body.chars().count() <= room {
            return body + FOOTER;
        }
    }
    let body = dry_run_body(report, 120, false);
    truncate_chars(&body, room.saturating_sub(CUT.chars().count())) + CUT + FOOTER
}

#[derive(Serialize)]
struct DryRunJson<'a> {
    dry_run: bool,
    network_calls: usize,
    signature: &'a ErrorSignature,
    queries: &'a [SearchQuery],
    scrub_stats: &'a ScrubStats,
    short_circuited: bool,
    api_calls: usize,
    lanes_executed: &'a [crate::search::Lane],
    estimated_tokens: usize,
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
            short_circuited: report.short_circuited,
            api_calls: 0,
            lanes_executed: &[],
            estimated_tokens: 0,
        })
        .map(with_estimated_tokens)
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
