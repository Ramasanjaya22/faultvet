//! Turns search hits into evidence: URL dedupe, noise filtering and objective
//! tiering, all in memory. It reports what matches; it never says what to do.

use std::cmp::Reverse;
use std::sync::LazyLock;

use regex::Regex;
use reqwest::Url;
use serde::Serialize;

use crate::ansi;
use crate::distill::{python, truncate_chars, ErrorSignature};
use crate::scrub::Scrubber;
use crate::search::{without_placeholders, Lane, LaneResult, SearchHit};

pub const MAX_EVIDENCE: usize = 5;
const MAX_CITED: usize = 3;
const MAX_TITLE_CHARS: usize = 120;
const MAX_HIGHLIGHT_CHARS: usize = 300;
const MAX_HIGHLIGHTS: usize = 2;
const MAX_URL_CHARS: usize = 300;

/// What kind of page a hit is, judged by its address alone. Declared in the
/// order evidence is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum EvidenceTier {
    ReleaseOrChangelog,
    PullRequest,
    Issue,
    EcosystemDoc,
    ForumQA,
    /// None of the above, such as a source file or a blog.
    Other,
}

impl EvidenceTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReleaseOrChangelog => "RELEASE",
            Self::PullRequest => "PR",
            Self::Issue => "ISSUE",
            Self::EcosystemDoc => "DOCS",
            Self::ForumQA => "FORUM",
            Self::Other => "PAGE",
        }
    }

    /// The tiers that can make a signal strong.
    fn is_upstream(self) -> bool {
        matches!(
            self,
            Self::ReleaseOrChangelog | Self::PullRequest | Self::Issue
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SignalStrength {
    Strong,
    Weak,
    None,
}

impl SignalStrength {
    pub fn label(self) -> &'static str {
        match self {
            Self::Strong => "STRONG",
            Self::Weak => "WEAK",
            Self::None => "NONE",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Evidence {
    pub tier: EvidenceTier,
    pub title: String,
    pub url: String,
    /// `YYYY-MM-DD`
    pub published_date: Option<String>,
    pub matched_terms: Vec<String>,
    #[serde(rename = "highlights")]
    pub scrubbed_highlights: Vec<String>,
    /// Names both the primary package and the error.
    pub direct: bool,
    /// The error message itself links to this page.
    pub cited: bool,
    /// The explicit package/code/message overlap rules, before tiering.
    #[serde(skip)]
    pub strict_match: bool,
    /// Installation version deltas derived from URLs, never a claim of novelty.
    pub semver_delta: Option<String>,
    #[serde(skip)]
    pub lanes: Vec<Lane>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LaneFailure {
    pub lane: Lane,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Dossier {
    pub signal_strength: SignalStrength,
    /// Direct issue, PR and release hits when `Strong`; related hits when
    /// `Weak`. Counted before the evidence cap.
    pub matching_hits: usize,
    /// Lanes those hits came from.
    pub matching_lanes: usize,
    pub evidence: Vec<Evidence>,
    pub lanes_queried: usize,
    pub lane_failures: Vec<LaneFailure>,
    /// A pre-wire local-only signature returns this without a network call.
    pub short_circuited: bool,
    pub api_calls: usize,
    pub lanes_executed: Vec<Lane>,
}

impl Default for Dossier {
    fn default() -> Self {
        Self {
            signal_strength: SignalStrength::None,
            matching_hits: 0,
            matching_lanes: 0,
            evidence: Vec::new(),
            lanes_queried: 0,
            lane_failures: Vec::new(),
            short_circuited: false,
            api_calls: 0,
            lanes_executed: Vec::new(),
        }
    }
}

pub fn build(signature: &ErrorSignature, results: Vec<LaneResult>, scrubber: &Scrubber) -> Dossier {
    let lanes_queried = results.len();
    let results_lanes = results.iter().map(|result| result.lane).collect();
    let mut lane_failures = Vec::new();
    // Keyed by canonical URL, in arrival order.
    let mut merged: Vec<(String, Url, SearchHit, Vec<Lane>)> = Vec::new();
    for result in results {
        let hits = match result.outcome {
            Ok(hits) => hits,
            Err(error) => {
                let (error, _) = scrubber.scrub(&error);
                lane_failures.push(LaneFailure {
                    lane: result.lane,
                    error: truncate_chars(&error, 120),
                });
                continue;
            }
        };
        for hit in hits {
            let Some(url) = web_url(&hit.url) else {
                continue;
            };
            let key = canonical_url(&url);
            match merged.iter_mut().find(|(k, ..)| *k == key) {
                Some((_, _, first, lanes)) => {
                    first.highlights.extend(hit.highlights);
                    if first.published_date.is_none() {
                        first.published_date = hit.published_date;
                    }
                    if !lanes.contains(&result.lane) {
                        lanes.push(result.lane);
                    }
                }
                None => merged.push((key, url, hit, vec![result.lane])),
            }
        }
    }

    let terms = Terms::of(signature);
    let cited = cited_links(signature);
    let mut evidence: Vec<Evidence> = merged
        .into_iter()
        .filter_map(|(key, url, hit, lanes)| {
            let highlights = clean_highlights(&hit.highlights, scrubber);
            let title = clean_text(&hit.title, scrubber, MAX_TITLE_CHARS);
            let found = terms.find(&url, &title, &highlights);
            let cited = cited
                .iter()
                .any(|link| web_url(link).is_some_and(|link| canonical_url(&link) == key));
            if !found.relevant && !cited {
                return None;
            }
            let address = display_url(&url);
            Some(Evidence {
                tier: classify(&url),
                title: if title.is_empty() {
                    truncate_chars(&address, MAX_TITLE_CHARS)
                } else {
                    title
                },
                url: address.clone(),
                published_date: hit.published_date.as_deref().and_then(date_only),
                matched_terms: found.matched,
                scrubbed_highlights: highlights,
                direct: found.direct,
                cited,
                strict_match: found.strong_match || cited,
                semver_delta: release_delta(signature, &address),
                lanes,
            })
        })
        .collect();

    // Stable, so ties keep the provider's ranking.
    evidence.sort_by_key(|e| {
        (
            !e.cited,
            !e.direct,
            e.tier,
            Reverse(e.matched_terms.len()),
            Reverse(e.published_date.clone()),
        )
    });

    let strong = |e: &&Evidence| e.strict_match && e.tier.is_upstream();
    let signal_strength = if evidence.iter().any(|e| strong(&e)) {
        SignalStrength::Strong
    } else if evidence.is_empty() {
        SignalStrength::None
    } else {
        SignalStrength::Weak
    };
    let counted: Vec<&Evidence> = if signal_strength == SignalStrength::Strong {
        evidence.iter().filter(strong).collect()
    } else {
        evidence.iter().collect()
    };
    let matching_hits = counted.len();
    let mut lanes: Vec<Lane> = Vec::new();
    for lane in counted.iter().flat_map(|e| &e.lanes) {
        if !lanes.contains(lane) {
            lanes.push(*lane);
        }
    }
    evidence.truncate(MAX_EVIDENCE);

    Dossier {
        signal_strength,
        matching_hits,
        matching_lanes: lanes.len(),
        evidence,
        lanes_queried,
        lane_failures,
        api_calls: lanes_queried,
        lanes_executed: results_lanes,
        ..Dossier::default()
    }
}

/// GitHub issues, pull requests, discussions and releases that the error message
/// links to, such as npm's own bug report in a rollup failure. Links elsewhere in
/// a log are not evidence: in real logs they are source comments and changelogs.
/// They stay local; queries are built without URLs.
pub fn cited_links(signature: &ErrorSignature) -> Vec<String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"https://github\.com/[\w.\-]+/[\w.\-]+/",
            r"(?:(?:issues|pull|discussions)/\d+|releases/tag/[\w.@+\-]*\w)",
        ))
        .expect("link regex")
    });
    let mut links: Vec<String> = Vec::new();
    for text in std::iter::once(&signature.core_message).chain(&signature.root_cause) {
        for link in LINK.find_iter(text) {
            if !links.iter().any(|known| known == link.as_str()) {
                links.push(link.as_str().to_string());
            }
        }
    }
    links.truncate(MAX_CITED);
    links
}

/// Only web addresses become links, and never with credentials in them.
fn web_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    (url.as_str().len() <= MAX_URL_CHARS).then_some(url)
}

/// Parentheses would end a Markdown link early.
fn display_url(url: &Url) -> String {
    url.as_str().replace('(', "%28").replace(')', "%29")
}

/// The dedupe key: scheme, `www.`, fragments, tracking parameters, trailing
/// slashes and title slugs do not make a different page.
pub fn canonical_url(url: &Url) -> String {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let mut segments: Vec<String> = url
        .path()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if host == "github.com" {
        for part in segments.iter_mut().take(2) {
            part.make_ascii_lowercase();
        }
    }
    if host == "stackoverflow.com" && segments.first().is_some_and(|s| s == "questions") {
        segments.truncate(2);
    }
    let query: Vec<String> = url
        .query()
        .unwrap_or("")
        .split('&')
        .filter(|p| {
            let name = p.split('=').next().unwrap_or("");
            !p.is_empty()
                && !name.starts_with("utm_")
                && !matches!(name, "ref" | "source" | "fbclid" | "gclid")
        })
        .map(str::to_string)
        .collect();
    format!("{host}/{}?{}", segments.join("/"), query.join("&"))
}

pub fn classify(url: &Url) -> EvidenceTier {
    static CHANGELOG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)/(?:changelog|change-log|changes|history|news|releases?|release-notes|whatsnew)(?:[/._\-]|$)")
            .expect("changelog regex")
    });
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let forum = [
        "stackoverflow.com",
        "stackexchange.com",
        "reddit.com",
        "serverfault.com",
    ]
    .iter()
    .any(|d| host == *d || host.ends_with(&format!(".{d}")))
        || host.starts_with("discuss.")
        || host.starts_with("forum.");
    if forum {
        return EvidenceTier::ForumQA;
    }
    if host == "github.com" {
        // /{owner}/{repo}/{kind}/...
        return match url.path().split('/').filter(|s| !s.is_empty()).nth(2) {
            Some("pull") => EvidenceTier::PullRequest,
            Some("issues" | "discussions") => EvidenceTier::Issue,
            Some("releases") => EvidenceTier::ReleaseOrChangelog,
            Some("blob" | "tree") if CHANGELOG.is_match(url.path()) => {
                EvidenceTier::ReleaseOrChangelog
            }
            _ => EvidenceTier::Other,
        };
    }
    if CHANGELOG.is_match(url.path()) {
        return EvidenceTier::ReleaseOrChangelog;
    }
    let official = [
        "nextjs.org",
        "vite.dev",
        "vitejs.dev",
        "bun.sh",
        "bun.com",
        "nodejs.org",
        "typescriptlang.org",
        "react.dev",
        "python.org",
        "pypi.org",
        "pydantic.dev",
        "pytorch.org",
        "astral.sh",
    ];
    if official
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
    {
        EvidenceTier::EcosystemDoc
    } else {
        EvidenceTier::Other
    }
}

fn date_only(raw: &str) -> Option<String> {
    static DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}").expect("date regex"));
    DATE.find(raw).map(|m| m.as_str().to_string())
}

/// A comment that only says somebody else has the problem too.
pub fn is_noise(line: &str) -> bool {
    static NOISE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:(?:\+1|👍|:\+1:)(?: (?:for|on) this| from me| here| too)?",
            r"|same(?: here| issue| problem| error)?(?: for me| too)?",
            r"|me too|bump(?:ing)?(?: this)?|following(?: this)?|subscribed?",
            r"|any (?:updates?|news|progress)(?: (?:on this|here))?",
            r"|still (?:happening|an issue|broken)(?: for me)?",
            r"|(?:i am |i'm |we are )?(?:also )?(?:facing|having|seeing|getting|experiencing) ",
            r"(?:the same|this)(?: issue| problem| error)?(?: too| here)?)$",
        ))
        .expect("noise regex")
    });
    let line = line.to_lowercase();
    let line = line
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '>' | '*' | '-' | '#'))
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '!' | '?' | '*'));
    let line = line.trim_end_matches(['👍', '🙏']).trim_end();
    // An emoji-only line trims to nothing.
    line.is_empty() || NOISE.is_match(line)
}

/// Web text is untrusted: no escape codes, no local-looking data, no images.
fn clean_text(text: &str, scrubber: &Scrubber, max: usize) -> String {
    let (scrubbed, _) = scrubber.scrub(&ansi::strip_ansi(text));
    let line = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&line.replace("![", "["), max)
}

fn clean_highlights(raw: &[String], scrubber: &Scrubber) -> Vec<String> {
    static SHELL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(?:\b(?:curl|wget)\b[^\n]*\|\s*(?:sudo\s+)?(?:ba|z|k)?sh\b",
            r"|\birm\b[^\n]*\|\s*iex\b|\brm\s+-[a-z]*r[a-z]*f[a-z]*\s+/(?:\s|$))",
        ))
        .expect("unverified shell regex")
    });
    // The header fields of a GitHub issue page, which say nothing of the fix.
    static METADATA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(^|\s)-[ \t]+(?:State Reason|State|Author|Created|Updated|Closed|Merged|Repository|Number):",
            r"[ \t]*\S*(?:[ \t]+\([^)\n]*\))?",
            r"(?:[ \t]+\d{2}:\d{2}(?::\d{2})?(?:[ \t]*(?:UTC|Z|[+\-]\d{2}:?\d{2}))?)?",
        ))
        .expect("metadata regex")
    });
    let mut out: Vec<String> = Vec::new();
    for highlight in raw {
        let highlight = METADATA.replace_all(highlight, "${1}");
        let kept: Vec<&str> = highlight
            .lines()
            .flat_map(|l| l.split("[...]"))
            .filter(|l| !is_noise(l))
            .collect();
        let mut text = clean_text(&kept.join("\n"), scrubber, MAX_HIGHLIGHT_CHARS);
        if SHELL.is_match(&text) && !text.starts_with("[UNVERIFIED SHELL CMD]") {
            text = truncate_chars(
                &format!("[UNVERIFIED SHELL CMD] {text}"),
                MAX_HIGHLIGHT_CHARS,
            );
        }
        if !text.is_empty() && !out.contains(&text) && out.len() < MAX_HIGHLIGHTS {
            out.push(text);
        }
    }
    out
}

/// Links are addresses, not words: two pages citing the same documentation
/// need not be about the same error.
fn without_urls(text: &str) -> std::borrow::Cow<'_, str> {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\b(?:https?|wss?|ftp)://[^\s)\]>"'`]+"#).expect("url regex")
    });
    URL.replace_all(text, " ")
}

/// Specific codes that still usually mean a mistake in one's own code, so
/// without a package they prove nothing.
const EVERYDAY_CODES: &[&str] = &[
    "TS1005",
    "TS1109",
    "TS1128",
    "TS2304",
    "TS2305",
    "TS2307",
    "TS2322",
    "TS2339",
    "TS2345",
    "TS2532",
    "TS2551",
    "TS2554",
    "TS2741",
    "TS2769",
    "TS7006",
    "TS18046",
    "TS18047",
    "TS18048",
    "EACCES",
    "EADDRINUSE",
    "ECONNREFUSED",
    "ECONNRESET",
    "EEXIST",
    "ENOENT",
    "ENOTFOUND",
    "EPERM",
    "ETIMEDOUT",
    "ERR_MODULE_NOT_FOUND",
];

/// Codes so common that sharing one says little.
const GENERIC_CODES: &[&str] = &[
    "Error",
    "Exception",
    "TypeError",
    "ValueError",
    "KeyError",
    "IndexError",
    "SyntaxError",
    "ImportError",
    "RuntimeError",
    "AttributeError",
    "ReferenceError",
    "RangeError",
    "OSError",
    "AssertionError",
    "ModuleNotFoundError",
    "MODULE_NOT_FOUND",
    "ValidationError",
];
const STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "are",
    "not",
    "with",
    "this",
    "that",
    "from",
    "you",
    "your",
    "can",
    "has",
    "have",
    "was",
    "were",
    "does",
    "did",
    "will",
    "been",
    "use",
    "used",
    "using",
    "see",
    "its",
    "than",
    "then",
    "else",
    "but",
    "error",
    "errors",
    "failed",
    "cannot",
    "module",
    "found",
    "file",
    "line",
    "type",
    "unexpected",
    "invalid",
    "because",
    "which",
    "when",
    "only",
    // "visit <link> for the full message" is in every such error.
    "visit",
    "full",
    "message",
];
/// Package names that are also ordinary English words.
const WORDLIKE: &[&str] = &[
    "next", "debug", "path", "send", "open", "glob", "once", "form", "test", "colors", "request",
    "build", "core", "server", "client", "config",
];

/// What a hit is compared against.
struct Terms {
    packages: Vec<String>,
    code: Option<(String, Regex)>,
    tokens: Vec<String>,
}

struct Found {
    matched: Vec<String>,
    direct: bool,
    relevant: bool,
    strong_match: bool,
}

/// `_` and `-` are interchangeable in Python package names.
fn fold(text: &str) -> String {
    text.to_lowercase().replace('_', "-")
}

impl Terms {
    fn of(signature: &ErrorSignature) -> Self {
        static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
            // A numbered error such as React's `#418` is its number.
            Regex::new(r"[a-z_$][a-z0-9_$]*(?:[.\-][a-z0-9_$]+)*|#\d{2,}").expect("term regex")
        });
        let packages: Vec<String> = signature
            .upstream_targets
            .iter()
            .flat_map(|t| [Some(&t.name), t.distribution.as_ref()])
            .flatten()
            .map(|name| fold(name))
            .collect();
        let code = signature.error_code.as_ref().and_then(|code| {
            Regex::new(&format!(r"(?i)\b{}\b", regex::escape(code)))
                .ok()
                .map(|re| (code.clone(), re))
        });
        let lower_code = signature
            .error_code
            .as_deref()
            .map(str::to_lowercase)
            .unwrap_or_default();
        // Every uv failure shares its verdict sentence: matching it proves nothing.
        let message = signature.core_message.replacen(python::NO_SOLUTION, "", 1);
        let message = without_urls(&without_placeholders(&message)).to_lowercase();
        let mut tokens: Vec<String> = Vec::new();
        for token in TOKEN.find_iter(&message).map(|m| m.as_str()) {
            if token.len() >= 3
                && token != lower_code
                && !STOPWORDS.contains(&token)
                && !packages.contains(&fold(token))
                && !tokens.iter().any(|t| t == token)
                && tokens.len() < 10
            {
                tokens.push(token.to_string());
            }
        }
        Self {
            packages,
            code,
            tokens,
        }
    }

    fn find(&self, url: &Url, title: &str, highlights: &[String]) -> Found {
        let text = format!("{title}\n{}\n{}", url.path(), highlights.join("\n")).to_lowercase();
        let folded = fold(&text);
        let prose = format!(
            "{}\n{}\n{}",
            without_urls(title),
            url.path(),
            without_urls(&highlights.join("\n"))
        )
        .to_lowercase();
        let mut matched = Vec::new();

        let mentioned: Vec<bool> = self
            .packages
            .iter()
            .map(|name| names_package(&folded, url, name))
            .collect();
        for (name, _) in self.packages.iter().zip(&mentioned).filter(|(_, m)| **m) {
            matched.push(name.clone());
        }

        let mut specific_code = false;
        if let Some((code, re)) = &self.code {
            if re.is_match(&prose) {
                matched.push(code.clone());
                specific_code = !GENERIC_CODES.contains(&code.as_str());
            }
        }

        let tokens: Vec<&String> = self
            .tokens
            .iter()
            .filter(|t| contains_word(&prose, t))
            .collect();
        let needed = match self.tokens.len() {
            n @ 0..=2 => n,
            // Three fifths, rounded up.
            n => (n * 3).div_ceil(5).max(2),
        };
        let enough_tokens = needed > 0 && tokens.len() >= needed;
        let matched_token_count = tokens.len();
        matched.extend(tokens.into_iter().cloned());

        let same_error = specific_code || enough_tokens;
        // With no package to name, the code and the words must both agree.
        let unpackaged = self.packages.is_empty()
            && specific_code
            && enough_tokens
            && self.tokens.len() >= 3
            && !self
                .code
                .as_ref()
                .is_some_and(|(code, _)| EVERYDAY_CODES.contains(&code.as_str()));
        let primary_package = mentioned.first() == Some(&true);
        // `direct` is a broader relevance ranking: generic local failures
        // without a package need both a specific code and message overlap.
        // Only this explicit predicate can produce a strong upstream signal.
        let strong_match = if self.packages.is_empty() {
            unpackaged
        } else {
            primary_package && (specific_code || matched_token_count >= 2)
        };
        Found {
            direct: unpackaged || (same_error && primary_package),
            relevant: same_error || mentioned.contains(&true),
            matched,
            strong_match,
        }
    }
}

/// `word` with no letter or digit on either side.
fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
        edge(text[..at].chars().next_back()) && edge(text[at + word.len()..].chars().next())
    })
}

/// Whether the page is about `name`, which is folded.
fn names_package(folded: &str, url: &Url, name: &str) -> bool {
    let in_repo_path = url.host_str() == Some("github.com")
        && url
            .path()
            .split('/')
            .filter(|s| !s.is_empty())
            .take(2)
            .any(|s| {
                let s = fold(s);
                s == name || s.strip_suffix(".js") == Some(name)
            });
    if in_repo_path {
        return true;
    }
    if WORDLIKE.contains(&name) {
        // "next" alone is prose; it has to be written as a package.
        return [
            format!("{name}.js"),
            format!("{name}js"),
            format!("{name}@"),
            format!("`{name}`"),
            format!("'{name}'"),
            format!("\"{name}\""),
            format!("/{name}/"),
        ]
        .iter()
        .any(|form| folded.contains(form.as_str()));
    }
    // `react` must not match inside `react-dom`.
    folded.match_indices(name).any(|(at, _)| {
        let part = |c: char| c.is_alphanumeric() || c == '-';
        !folded[..at].chars().next_back().is_some_and(part)
            && !folded[at + name.len()..].chars().next().is_some_and(part)
    })
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct OverlapAudit {
    pub retired_candidates: usize,
    pub retired_strong: usize,
    pub current_candidates: usize,
    pub current_strong: usize,
}

/// Re-evaluate the retired `direct` predicate and the explicit strong predicate
/// on identical saved hits. The retired predicate intentionally reuses current
/// tokenization, so stopword changes are not misreported as a separate effect.
pub fn audit_overlap(signature: &ErrorSignature, hits: &[SearchHit]) -> OverlapAudit {
    let terms = Terms::of(signature);
    let mut audit = OverlapAudit {
        retired_candidates: 0,
        retired_strong: 0,
        current_candidates: 0,
        current_strong: 0,
    };
    for hit in hits {
        let Some(url) = web_url(&hit.url) else {
            continue;
        };
        let found = terms.find(&url, &hit.title, &hit.highlights);
        let upstream = classify(&url).is_upstream();
        audit.retired_candidates += usize::from(found.relevant);
        audit.retired_strong += usize::from(found.direct && upstream);
        audit.current_candidates += usize::from(found.relevant);
        audit.current_strong += usize::from(found.strong_match && upstream);
    }
    audit
}

/// A release tag can prove a direction-safe version delta. This says nothing
/// about whether that release fixes the error or is the newest release.
fn release_delta(signature: &ErrorSignature, raw_url: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    if url.host_str() != Some("github.com") {
        return None;
    }
    let version = url.path().split("/releases/tag/").nth(1)?;
    if version.contains('/') {
        return None;
    }
    // An adjacent package name (pydantic-core versus pydantic) is not proof
    // that this monorepo's tag applies to the installed package. Only match
    // the repository itself; no network lookup is performed to expand aliases.
    let repo = url
        .path_segments()?
        .nth(1)?
        .to_lowercase()
        .replace('_', "-");
    let local = signature.upstream_targets.iter().find_map(|target| {
        let normalized = target
            .registry_name()
            .to_ascii_lowercase()
            .replace('_', "-");
        let name = normalized.rsplit('/').next().unwrap_or(&normalized);
        target
            .version
            .as_deref()
            .filter(|_| repo == name || repo.strip_suffix(".js") == Some(name))
    })?;
    parse_semver_delta(local, version)
}

/// Compare two exact semantic versions and describe only a forward delta.
/// Build metadata does not affect precedence; prereleases sort before finals.
pub fn parse_semver_delta(local: &str, latest: &str) -> Option<String> {
    let local = local.trim().strip_prefix('v').unwrap_or(local.trim());
    let latest = latest.trim().strip_prefix('v').unwrap_or(latest.trim());
    let local_release = parse_release_version(local)?;
    let latest_release = parse_release_version(latest)?;
    (latest_release > local_release).then(|| format!("{local} -> {latest}"))
}

#[derive(Debug, PartialEq, Eq)]
struct Release {
    core: [u64; 3],
    prerelease: Vec<String>,
}

impl PartialOrd for Release {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Release {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        self.core.cmp(&other.core).then_with(|| {
            match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (true, true) => Ordering::Equal,
                (false, false) => self
                    .prerelease
                    .iter()
                    .zip(&other.prerelease)
                    .map(|(a, b)| match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(a), Ok(b)) => a.cmp(&b),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    })
                    .find(|order| *order != Ordering::Equal)
                    .unwrap_or_else(|| self.prerelease.len().cmp(&other.prerelease.len())),
            }
        })
    }
}

fn parse_release_version(text: &str) -> Option<Release> {
    let without_build = text.split_once('+').map_or(text, |(head, _)| head);
    let (core, prerelease) = without_build
        .split_once('-')
        .map_or((without_build, ""), |(head, tail)| (head, tail));
    let numbers: Vec<&str> = core.split('.').collect();
    if numbers.len() != 3 || numbers.iter().any(|part| part.is_empty()) {
        return None;
    }
    if !prerelease.is_empty()
        && prerelease.split('.').any(|part| {
            part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(Release {
        core: [
            numbers[0].parse().ok()?,
            numbers[1].parse().ok()?,
            numbers[2].parse().ok()?,
        ],
        prerelease: prerelease
            .split('.')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect(),
    })
}
