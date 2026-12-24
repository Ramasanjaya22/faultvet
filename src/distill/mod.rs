//! Turns scrubbed stderr into an [`ErrorSignature`].
//!
//! Distillers only ever receive scrubbed text, so everything they extract is
//! safe to put in a query.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

pub mod python;
pub mod ts;
pub mod version;

/// Longest error headline kept, in bytes (so never more characters either).
pub const MAX_MESSAGE_BYTES: usize = 180;
pub const MAX_SYMBOLS: usize = 3;
/// A longer name is left out: it is usually a chain of private identifiers.
pub(crate) const MAX_SYMBOL_CHARS: usize = 61;
pub const MAX_TARGETS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Language {
    JsTs,
    Python,
    Unknown,
}

/// Caller preference; `Auto` detects from the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LangHint {
    #[default]
    Auto,
    Ts,
    Python,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionSource {
    /// Read from the installed package.
    Installed,
    /// The constraint written in the project manifest.
    Declared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TargetLib {
    /// As the log names it: `cv2`.
    pub name: String,
    /// What installs it, when that is a different word: `opencv-python`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distribution: Option<String>,
    pub version: Option<String>,
    pub version_source: Option<VersionSource>,
}

impl TargetLib {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            distribution: None,
            version: None,
            version_source: None,
        }
    }

    /// The name package indexes, manifests and releases know it by.
    pub fn registry_name(&self) -> &str {
        self.distribution.as_deref().unwrap_or(&self.name)
    }

    /// `name@1.2.3` when installed, `name ^1 (declared)` from a manifest.
    pub fn label(&self) -> String {
        let name = self.registry_name();
        match (&self.version, self.version_source) {
            (Some(v), Some(VersionSource::Declared)) => format!("{name} {v} (declared)"),
            (Some(v), _) => format!("{name}@{v}"),
            (None, _) => name.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnvSignal {
    pub os: String,
    pub arch: String,
    pub runtime: Option<String>,
}

impl EnvSignal {
    fn current(runtime: Option<String>) -> Self {
        Self {
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            runtime,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorSignature {
    pub language: Language,
    /// `TS2345`, `ERR_MODULE_NOT_FOUND`, `ModuleNotFoundError`, ...
    pub error_code: Option<String>,
    pub core_message: String,
    /// The first exception of a chain, when it differs from the final one.
    pub root_cause: Option<String>,
    pub symbols: Vec<String>,
    pub upstream_targets: Vec<TargetLib>,
    pub env_signal: EnvSignal,
    /// A frame resolved inside an installed dependency, not application code.
    pub has_third_party_frame: bool,
}

/// What a language distiller extracts; `distill` normalises and bounds it.
#[derive(Debug, Default)]
pub struct Distilled {
    pub error_code: Option<String>,
    pub message: String,
    pub root_cause: Option<String>,
    pub symbols: Vec<String>,
    pub packages: Vec<String>,
    /// `packages` were read as Python import names, not distribution names.
    pub import_names: bool,
    pub runtime: Option<String>,
    /// A stack frame from an installed third-party package.
    pub has_third_party_frame: bool,
}

pub trait LogDistiller: Sync {
    fn language(&self) -> Language;
    /// `log` is ANSI-free and scrubbed.
    fn distill(&self, log: &str) -> Distilled;
}

/// Picks a language from the markers in the log.
pub fn detect(log: &str) -> Language {
    static PYTHON: LazyLock<Vec<(Regex, u32)>> = LazyLock::new(|| {
        weighted(&[
            (r"Traceback \(most recent call last\)", 10),
            (r#"(?m)^\s*File "[^"\n]+", line \d+"#, 6),
            (r"site-packages/|dist-packages/", 5),
            (r"No solution found when resolving dependencies", 10),
            (
                r"ResolutionImpossible|Could not find a version that satisfies|metadata-generation-failed",
                10,
            ),
            (r"externally-managed-environment|ERROR: Cannot install ", 8),
            (r"(?m)^E\s+\w*(?:Error|Exception)\b", 4),
            (
                r"\b(?:ModuleNotFoundError|ImportError|KeyError|ValueError|AttributeError|IndentationError)\b",
                4,
            ),
            (r"\bpytest\b|\bpip\b|\buv\b|\.py\b", 2),
        ])
    });
    static JSTS: LazyLock<Vec<(Regex, u32)>> = LazyLock::new(|| {
        weighted(&[
            (r"\bTS\d{4}\b", 10),
            (r"node_modules/", 5),
            (r"(?m)^\s+at .+(?::\d+:\d+\)?|\(native\))", 6),
            (
                r"node:internal|node:async_hooks|bun:main|Node\.js v\d|Bun v\d",
                8,
            ),
            (r"\bERR_[A-Z_]+\b", 6),
            // Package manager logs carry no frames or file names.
            (
                r"(?m)^[ \t]*(?:npm (?:error|ERR!|warn)|pnpm |yarn (?:error|install)|\u{27a4} YN\d{4})|ERESOLVE",
                8,
            ),
            (
                r"\[vite\]|\bvite v\d|Rollup|\besbuild\b|\[ERROR\]|webpack|Next\.js|next build|Turbopack|Failed to compile",
                6,
            ),
            // Vite and Rollup failures whose frames were cut off.
            (
                r"(?m)^error during build:|Build failed in \d|\[(?:vite|rollup|commonjs)[\w:-]*\]",
                6,
            ),
            (
                r"Module not found|Cannot find (?:module|package)|does not provide an export named ",
                4,
            ),
            (r"\.(?:tsx?|jsx?|mjs|cjs)\b", 2),
        ])
    });
    let score = |set: &[(Regex, u32)]| -> u32 {
        set.iter()
            .filter(|(re, _)| re.is_match(log))
            .map(|(_, w)| w)
            .sum()
    };
    let (python, jsts) = (score(&PYTHON), score(&JSTS));
    if python == 0 && jsts == 0 {
        Language::Unknown
    } else if python > jsts {
        Language::Python
    } else {
        Language::JsTs
    }
}

fn weighted(patterns: &[(&str, u32)]) -> Vec<(Regex, u32)> {
    patterns
        .iter()
        .map(|(p, w)| (Regex::new(p).expect("detect regex"), *w))
        .collect()
}

/// Distills `log`, which must already be ANSI-free and scrubbed.
///
/// `cwd` is only read locally: see [`apply_project`].
pub fn distill(log: &str, hint: Option<LangHint>, cwd: Option<&Path>) -> ErrorSignature {
    let mut signature = extract(log, hint.unwrap_or_default());
    if let Some(cwd) = cwd {
        apply_project(&mut signature, cwd);
    }
    signature
}

/// Drops targets that belong to the project at `cwd` and probes the versions of
/// the rest. Returns the project's own names, which must not reach a query.
pub fn apply_project(signature: &mut ErrorSignature, cwd: &Path) -> Vec<String> {
    let language = signature.language;
    let mut private = version::local_names(cwd, language);
    for target in &signature.upstream_targets {
        if version::is_local_package(cwd, language, target.registry_name()) {
            private.push(target.name.clone());
        }
    }
    signature.upstream_targets.retain(|t| {
        !private
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&t.name) || p.eq_ignore_ascii_case(t.registry_name()))
    });
    version::probe(cwd, language, &mut signature.upstream_targets);
    private
}

/// The signature from the log alone.
fn extract(log: &str, hint: LangHint) -> ErrorSignature {
    let language = match hint {
        LangHint::Auto => detect(log),
        LangHint::Ts => Language::JsTs,
        LangHint::Python => Language::Python,
    };
    let found = match language {
        Language::Python => python::PythonDistiller.distill(log),
        Language::JsTs => ts::TsDistiller.distill(log),
        Language::Unknown => generic(log),
    };

    let mut symbols: Vec<String> = Vec::new();
    for symbol in found.symbols {
        if symbols.len() < MAX_SYMBOLS && !symbol.is_empty() && !symbols.contains(&symbol) {
            symbols.push(symbol);
        }
    }
    let mut targets: Vec<TargetLib> = Vec::new();
    for name in found.packages {
        let mut target = TargetLib::new(name);
        if found.import_names {
            target.distribution = python::distribution_of(&target.name).map(str::to_string);
        }
        let known = targets
            .iter()
            .any(|t| t.registry_name() == target.registry_name());
        if targets.len() < MAX_TARGETS && !known {
            targets.push(target);
        }
    }
    let message = headline(&found.message);
    ErrorSignature {
        language,
        error_code: found.error_code,
        root_cause: found
            .root_cause
            .map(|r| headline(&r))
            .filter(|r| !r.is_empty() && *r != message),
        core_message: message,
        symbols,
        upstream_targets: targets,
        env_signal: EnvSignal::current(found.runtime),
        has_third_party_frame: found.has_third_party_frame,
    }
}

/// Fallback for logs neither distiller recognises.
fn generic(log: &str) -> Distilled {
    let lines = || log.lines().map(str::trim).filter(|l| !l.is_empty());
    let message = lines()
        .rfind(|l| {
            let l = l.to_ascii_lowercase();
            ["error", "fatal", "panic", "failed", "exception"]
                .iter()
                .any(|w| l.contains(w))
        })
        .or_else(|| lines().next_back())
        .unwrap_or("");
    // Even a bare exception line is recognisable without a runtime banner or
    // stack frame. This lets the pre-wire gate protect a local syntax error.
    let code = Regex::new(r"^(?:[A-Za-z_]\w*\.)*([A-Za-z_]\w*(?:Error|Exception))\b")
        .expect("generic error-class regex")
        .captures(message)
        .map(|captures| captures[1].to_string());
    Distilled {
        error_code: code,
        message: message.to_string(),
        ..Distilled::default()
    }
}

/// One line, without location noise, at most [`MAX_MESSAGE_BYTES`] long.
pub fn headline(message: &str) -> String {
    // `imported from <LOCAL_PATH>` and friends say nothing once scrubbed.
    static TRAILING_PATH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)[ \t]+(?:imported from|imported by|required from|from|in|at)[ \t]+["'`]?<LOCAL_PATH>(?:/[^\s"'`]*)?["'`]?(?::\d+)*\.?"#,
        )
        .expect("trailing path regex")
    });
    let joined = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = TRAILING_PATH.replace_all(&joined, "");
    truncate_bytes(
        cleaned.trim().trim_end_matches([':', ';', ',']),
        MAX_MESSAGE_BYTES,
    )
}

/// Like [`truncate_chars`], with `max` counting UTF-8 bytes.
fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mark = '…';
    let mut end = max.saturating_sub(mark.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{mark}", &text[..end])
}

/// Cuts on a character boundary and marks the cut, staying within `max`.
pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    if max > 0 {
        out.push('…');
    }
    out
}
