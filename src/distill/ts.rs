//! Node, Bun, TypeScript, Vite, Next.js, esbuild and webpack.

use std::sync::LazyLock;

use regex::Regex;

use super::{Distilled, Language, LogDistiller};

pub struct TsDistiller;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("js regex")
}

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| re($pattern));
        &*RE
    }};
}

const NODE_BUILTINS: &[&str] = &[
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "crypto",
    "dgram",
    "dns",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "repl",
    "stream",
    "string_decoder",
    "timers",
    "tls",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "worker_threads",
    "zlib",
];

/// Their frames show who reported a failure, not what failed.
const BUNDLERS: &[&str] = &["vite", "rollup", "webpack", "esbuild", "rolldown"];

/// What the headline finders agree on.
#[derive(Default)]
struct Headline {
    message: String,
    code: Option<String>,
    /// Module specifiers the headline names.
    specifiers: Vec<String>,
    symbols: Vec<String>,
}

impl LogDistiller for TsDistiller {
    fn language(&self) -> Language {
        Language::JsTs
    }

    fn distill(&self, log: &str) -> Distilled {
        let headline = find_headline(log);
        let message = tidy(&headline.message);

        let mut packages: Vec<String> = Vec::new();
        for specifier in &headline.specifiers {
            add(&mut packages, package_of(specifier));
        }
        for name in node_modules_packages(&headline.message) {
            add(&mut packages, Some(name));
        }
        let named = !packages.is_empty();
        let mut frames: Vec<String> = Vec::new();
        let mut mentions: Vec<String> = Vec::new();
        // Resolver traces list every file name they tried; those are not packages.
        for line in log.lines().filter(|l| !l.ends_with("doesn't exist")) {
            let sink = if line.trim_start().starts_with("at ") {
                &mut frames
            } else {
                &mut mentions
            };
            for name in node_modules_packages(line) {
                add(sink, Some(name));
            }
        }
        // Once the headline names a package, only stack frames add to it.
        if named {
            mentions.clear();
        }
        for name in frames.into_iter().chain(mentions) {
            if !(named && BUNDLERS.contains(&name.as_str())) {
                add(&mut packages, Some(name));
            }
        }
        add(&mut packages, raising_plugin(log, &headline.message));
        if packages.is_empty() {
            add(&mut packages, framework(log, &message));
        }

        let mut symbols = headline.symbols;
        symbols.extend(symbols_in(&message));
        symbols.retain(|s| !packages.iter().any(|p| p == s));

        let has_third_party_frame = log.lines().any(|line| {
            let t = line.trim_start();
            t.starts_with("at ")
                && (line.contains("node_modules/")
                    || line.contains("node_modules\\")
                    || line.contains(".pnpm/"))
        });

        Distilled {
            error_code: headline.code,
            message,
            root_cause: None,
            symbols,
            packages,
            import_names: false,
            runtime: runtime(log),
            has_third_party_frame,
        }
    }
}

fn find_headline(log: &str) -> Headline {
    peers(log)
        .or_else(|| typescript(log))
        .or_else(|| bundler(log))
        .or_else(|| node_coded(log))
        .or_else(|| typed(log))
        .or_else(|| prefixed(log))
        .unwrap_or_else(|| Headline {
            message: fallback_line(log),
            code: system_code(log),
            ..Headline::default()
        })
}

/// A failed install names its conflict deep in a dependency tree: that line is
/// the error, and the package asking for the peer is the one to fix.
fn peers(log: &str) -> Option<Headline> {
    if regex!(r"(?m)^npm (?:error|ERR!) (?:code )?ERESOLVE").is_match(log) {
        let c = regex!(
            r#"(?m)^npm (?:error|ERR!) (peer(?:Optional)? (@?[\w.\-/]+)@"[^"\n]*" from (@?[\w.\-/]+)@\S+)"#
        )
        .captures(log)?;
        return Some(Headline {
            message: c[1].to_string(),
            code: Some("ERESOLVE".into()),
            specifiers: vec![c[3].to_string(), c[2].to_string()],
            symbols: Vec::new(),
        });
    }
    if !log.contains("ERR_PNPM_PEER_DEP_ISSUES") {
        return None;
    }
    let c = regex!(r"✕ ((?:unmet|missing) peer (@?[\w.\-/]+)@[^\n]*)").captures(log)?;
    let above = &log[..c.get(0)?.start()];
    let requirer = regex!(r"─┬ (@?[\w.\-/]+) \d").captures_iter(above).last();
    let specifiers = requirer
        .iter()
        .map(|r| r[1].to_string())
        .chain([c[2].to_string()])
        .collect();
    Some(Headline {
        message: c[1].to_string(),
        code: Some("ERR_PNPM_PEER_DEP_ISSUES".into()),
        specifiers,
        symbols: Vec::new(),
    })
}

fn typescript(log: &str) -> Option<Headline> {
    let caps = regex!(r"(?m)\b(TS\d{4,5}):[ \t]*(.+)$").captures(log)?;
    let message = caps[2].to_string();
    let specifiers =
        regex!(r#"(?:Cannot find module|Module|declaration file for module) '"?([^'"]+)"?'"#)
            .captures_iter(&message)
            .map(|c| c[1].to_string())
            .collect();
    let symbols = regex!(r"(?:no exported member|Property|Cannot find name) '([^']+)'")
        .captures_iter(&message)
        .map(|c| c[1].to_string())
        .collect();
    Some(Headline {
        code: Some(caps[1].to_string()),
        message,
        specifiers,
        symbols,
    })
}

/// Unresolved imports and missing exports, as each bundler words them.
fn bundler(log: &str) -> Option<Headline> {
    let unresolved = regex!(concat!(
        r#"(?m)(?:Rollup failed to resolve import|Failed to resolve import|Failed to resolve entry for package|Could not resolve|Can't resolve)"#,
        r#":?[ \t]+["']([^"'\n]+)["'][^\n]*"#,
    ));
    let missing_export = regex!(concat!(
        r#"(?m)(?:["']([\w$]+)["'] is not exported (?:by|from) ["']([^"'\n]+)["'][^\n]*"#,
        r#"|does not provide an export named ["']([\w$]+)["'][^\n]*"#,
        r#"|Export ([\w$]+) doesn't exist in target module[^\n]*)"#,
    ));
    let not_found = regex!(r#"(?m)Cannot find (?:module|package) ["']([^"'\n]+)["'][^\n]*"#);

    if let Some(c) = missing_export.captures(log) {
        let whole = c.get(0)?;
        let line = line_around(log, whole.start());
        // Node puts the class and the module specifier on the same line.
        let specifiers = c
            .get(2)
            .map(|m| m.as_str().to_string())
            .or_else(|| {
                regex!(r#"(?:[Tt]he requested module|from) ["']([^"'\n]+)["']"#)
                    .captures(line)
                    .map(|m| m[1].to_string())
            })
            .into_iter()
            .collect();
        let symbol = c.get(1).or_else(|| c.get(3)).or_else(|| c.get(4))?;
        return Some(Headline {
            message: line.to_string(),
            code: Some("MISSING_EXPORT".into()),
            specifiers,
            symbols: vec![symbol.as_str().to_string()],
        });
    }
    if let Some(c) = unresolved.captures(log) {
        let whole = c.get(0)?;
        return Some(Headline {
            message: whole.as_str().to_string(),
            code: Some("MODULE_NOT_FOUND".into()),
            specifiers: vec![c[1].to_string()],
            symbols: Vec::new(),
        });
    }
    let c = not_found.captures(log)?;
    // A logger that escapes newlines puts the require stack on the same line.
    let whole = c.get(0)?.as_str();
    let whole = whole
        .split_once("\\nRequire stack:")
        .or_else(|| whole.split_once(" Require stack:"))
        .map_or(whole, |(message, _)| message);
    let explicit = regex!(r"\bERR_[A-Z0-9_]+\b").find(log);
    Some(Headline {
        message: whole.to_string(),
        code: Some(explicit.map_or("MODULE_NOT_FOUND".into(), |m| m.as_str().into())),
        specifiers: vec![c[1].to_string()],
        symbols: Vec::new(),
    })
}

/// `Error [ERR_X]: message`
fn node_coded(log: &str) -> Option<Headline> {
    let caps =
        regex!(r"(?m)^[ \t]*(?:Uncaught )?\w*(?:Error|Exception) \[(ERR_[A-Z0-9_]+)\]:[ \t]*(.+)$")
            .captures(log)?;
    let message = caps[2].to_string();
    let specifiers = regex!(r#"(?:Package subpath|require\(\) of ES Module|Cannot use)[^\n]*"#)
        .find(&message)
        .map(|m| node_modules_packages(m.as_str()))
        .unwrap_or_default();
    Some(Headline {
        code: Some(caps[1].to_string()),
        message,
        specifiers,
        symbols: Vec::new(),
    })
}

/// `TypeError: message`, including the `Error:   x message` of Next.js.
fn typed(log: &str) -> Option<Headline> {
    let line = regex!(concat!(
        r"(?m)^[ \t]*(?:\[?Error: )?(?:Uncaught (?:\(in promise\) )?)?",
        r"((?:[A-Z]\w*)?(?:Error|Exception)|Type error)(?: \[[^\]\n]*\])?:[ \t]*(?:[x×⨯][ \t]+)?(.*)$",
    ));
    let caps = line.captures(log)?;
    let class = caps[1].to_string();
    let mut message = caps[2].trim().to_string();
    if message.is_empty() {
        let after = &log[caps.get(0)?.end()..];
        message = after
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();
    }
    // esbuild counts the errors first and lists them below.
    if message.ends_with(':') {
        let after = &log[caps.get(0)?.end()..];
        let next = after.lines().map(str::trim).find(|l| !l.is_empty());
        if let Some(next) = next.filter(|l| !l.starts_with("at ")) {
            let detail = next
                .split_once("ERROR: ")
                .map_or(next, |(_, detail)| detail);
            message = format!("{message} {detail}");
        }
    }
    // ZodError prints its issues as JSON, so the line itself says only `[`.
    if matches!(message.as_str(), "[" | "[{") {
        if let Some(issue) = first_issue(&log[caps.get(0)?.end()..]) {
            message = issue;
        }
    }
    let code = system_code(log)
        .or_else(|| (class != "Error" && class != "Type error").then(|| class.clone()));
    let message = if class == "Error" {
        message
    } else {
        format!("{class}: {message}")
    };
    Some(Headline {
        message,
        code,
        ..Headline::default()
    })
}

/// The first entry of a JSON issue list, as `invalid_type: Required`.
fn first_issue(json: &str) -> Option<String> {
    let message = regex!(r#""message":[ \t]*"((?:[^"\\\n]|\\.)*)""#).captures(json)?;
    // A quoted part is the user's field name or value: stop before it.
    let message = message[1]
        .split(['\'', '\\'])
        .next()?
        .trim_end_matches([' ', ',', ':']);
    let code = regex!(r#""code":[ \t]*"(\w+)""#).captures(json);
    Some(match code {
        Some(code) => format!("{}: {message}", &code[1]),
        None => message.to_string(),
    })
}

/// `error: message` (Bun), `✘ [ERROR] message` (esbuild), `ERROR in …` (webpack).
fn prefixed(log: &str) -> Option<Headline> {
    // Vite and Rollup print the error itself right under their banner.
    let caps = regex!(r"(?m)^[ \t]*(?:✘ \[ERROR\]|\[ERROR\]|error:|⨯)[ \t]+(.+)$")
        .captures(log)
        .or_else(|| regex!(r"(?m)^error during build:[ \t]*\n[ \t]*(\S.*)$").captures(log));
    let message = match caps {
        Some(c) => c[1].to_string(),
        None => {
            let c = regex!(r"(?m)^ERROR(?:\[\w+\])? in [^\n]*\n(.+)$").captures(log)?;
            c[1].to_string()
        }
    };
    Some(Headline {
        code: system_code(&message).or_else(|| system_code(log)),
        message,
        ..Headline::default()
    })
}

/// Error codes Node reports in messages or `code:` properties.
fn system_code(log: &str) -> Option<String> {
    regex!(r"\b(ERR_[A-Z0-9_]+|E(?:ADDRINUSE|ADDRNOTAVAIL|CONNREFUSED|CONNRESET|NOENT|ACCES|PERM|NOTFOUND|MFILE|NOSPC|TIMEDOUT|PIPE|RESOLVE|BADENGINE|LIFECYCLE))\b")
        .find(log)
        .map(|m| m.as_str().to_string())
}

fn fallback_line(log: &str) -> String {
    let lines = || log.lines().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .find(|l| {
            let lower = l.to_ascii_lowercase();
            // Not a setting such as `warnOnError: true`.
            regex!(r"\b(?:[A-Z]\w*)?(?:[Ee]rror|ERROR|ERR)s?\b|(?i:\bfailed\b)").is_match(l)
                && !lower.starts_with("at ")
                && lower.trim_end_matches([':', '.']) != "failed to compile"
                && lower != "error during build:"
                && !lower.contains("build failed in ")
        })
        .or_else(|| lines().next_back())
        .unwrap_or("")
        .to_string()
}

fn line_around(log: &str, at: usize) -> &str {
    let start = log[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = log[at..].find('\n').map_or(log.len(), |i| at + i);
    log[start..end].trim()
}

/// Drops the location prefix bundlers put before the sentence.
fn tidy(message: &str) -> String {
    let prefix = regex!(
        r"^(?:\[vite\]:?[ \t]*)?(?:<LOCAL_PATH>(?:/\S+)?|\./\S+)?(?:[ \t]*\(\d+:\d+\))?(?::\d+)*:[ \t]+"
    );
    let message = message.trim();
    let message = prefix.replace(message, "");
    message.trim_start_matches("[vite]: ").trim().to_string()
}

/// `@scope/name/sub` to `@scope/name`; relative paths and built-ins to nothing.
pub fn package_of(specifier: &str) -> Option<String> {
    if let Some((_, rest)) = specifier.split_once("node_modules/") {
        return package_of(rest.rsplit("node_modules/").next().unwrap_or(rest));
    }
    if specifier.starts_with(['.', '/', '\\', '<', '~', '#', '$'])
        || specifier.starts_with("@/")
        || specifier.contains(':')
        // A compiled addon is a file, not a package.
        || specifier.ends_with(".node")
    {
        return None;
    }
    let mut parts = specifier.split('/');
    let first = parts.next()?;
    let name = match first.strip_prefix('@') {
        Some(_) => format!("{first}/{}", parts.next()?),
        None => first.to_string(),
    };
    (is_package_name(&name) && !NODE_BUILTINS.contains(&name.as_str())).then_some(name)
}

/// An npm name that is also safe to join onto a directory.
pub fn is_package_name(name: &str) -> bool {
    name.len() <= 214
        && regex!(r"^(?:@[A-Za-z0-9~\-][A-Za-z0-9._~\-]*/)?[A-Za-z0-9~\-][A-Za-z0-9._~\-]*$")
            .is_match(name)
}

fn node_modules_packages(text: &str) -> Vec<String> {
    regex!(r"node_modules/((?:@[\w.~\-]+/)?[\w.~\-]+)")
        .captures_iter(text)
        .filter_map(|c| package_of(c[1].trim_end_matches('.')))
        .collect()
}

fn add(list: &mut Vec<String>, name: Option<String>) {
    if let Some(name) = name {
        if !list.contains(&name) {
            list.push(name);
        }
    }
}

/// The bundler whose own plugin raised the headline, as in `[vite:resolve] …`.
/// It is named in the error, so it takes a free slot after the other packages.
fn raising_plugin(log: &str, headline: &str) -> Option<String> {
    let at = log.find(headline).filter(|_| !headline.is_empty())?;
    let tag = regex!(r"\[(?:plugin[: ])?(vite|rollup|webpack|esbuild|rolldown):[\w\-]+\]");
    Some(tag.captures(line_around(log, at))?[1].to_string())
}

/// The framework itself, when the failure names no package.
fn framework(log: &str, message: &str) -> Option<String> {
    let name = if regex!(r"Next\.js \d|nextjs\.org|\bnext build\b|\bnext dev\b").is_match(log) {
        "next"
    } else if regex!(r"\bvite v\d|\[vite\]").is_match(log) {
        "vite"
    } else if regex!(r"\bHydration\b|hydrat(?:ion|ing)|\bReact\b").is_match(message) {
        "react"
    } else if regex!(r"(?m)^webpack \d").is_match(log) {
        "webpack"
    } else {
        return None;
    };
    Some(name.to_string())
}

fn symbols_in(message: &str) -> Vec<String> {
    const NOISE: &[&str] = &[
        "string",
        "number",
        "boolean",
        "object",
        "undefined",
        "null",
        "never",
        "any",
        "unknown",
        "void",
        "exports",
        "imports",
        "default",
        "function",
        "Error",
    ];
    // The length limit is applied below: a bounded repeat of `\w` takes tens of
    // milliseconds to compile.
    let pattern = regex!(concat!(
        r#"[`'"]([A-Za-z_$][\w$.]+)(?:<[^`'"]*>)?(?:\(\))?[`'"]"#,
        r"|\b([A-Za-z_$][\w$.]+) is not (?:a function|a constructor|defined|iterable)",
    ));
    pattern
        .captures_iter(message)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .filter(|m| m.as_str().chars().count() <= super::MAX_SYMBOL_CHARS)
        .map(|m| m.as_str().trim_end_matches('.').to_string())
        .filter(|s| !NOISE.contains(&s.as_str()))
        .collect()
}

fn runtime(log: &str) -> Option<String> {
    if let Some(c) = regex!(r"\bBun v(\d+\.\d+\.\d+)").captures(log) {
        return Some(format!("bun {}", &c[1]));
    }
    if let Some(c) = regex!(r"\bNode\.js v(\d+\.\d+\.\d+)").captures(log) {
        return Some(format!("node {}", &c[1]));
    }
    if log.contains("node:internal") {
        return Some("node".into());
    }
    None
}
