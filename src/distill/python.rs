//! Tracebacks (chained ones too), pytest failure lines and pip/uv resolver
//! errors.

use std::sync::LazyLock;

use regex::Regex;

use super::version::normalize;
use super::{Distilled, Language, LogDistiller};

pub struct PythonDistiller;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("python regex")
}

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| re($pattern));
        &*RE
    }};
}

const TRACEBACK: &str = "Traceback (most recent call last):";
const CHAIN_MARKERS: &[&str] = &[
    "The above exception was the direct cause of the following exception",
    "During handling of the above exception, another exception occurred",
];

/// uv's verdict. It heads every resolver failure, so it says nothing about
/// which one this is.
pub const NO_SOLUTION: &str = "No solution found when resolving dependencies";

/// Import names that differ from the distribution on PyPI.
const DISTRIBUTIONS: &[(&str, &str)] = &[
    ("bs4", "beautifulsoup4"),
    ("cv2", "opencv-python"),
    ("Crypto", "pycryptodome"),
    ("dotenv", "python-dotenv"),
    ("jwt", "PyJWT"),
    ("PIL", "pillow"),
    ("pydantic_core", "pydantic-core"),
    ("pydantic_settings", "pydantic-settings"),
    ("sklearn", "scikit-learn"),
    ("yaml", "PyYAML"),
    ("_pytest", "pytest"),
];

const LAUNCHER_ERRORS: &[&str] = &["ChildFailedError", "CalledProcessError"];

/// Lines without what a log viewer put before each of them, such as `web-1  | `:
/// whatever stands before the traceback header.
fn without_log_prefix(log: &str) -> Vec<&str> {
    let prefix = log
        .lines()
        .find_map(|l| l.split_once(TRACEBACK))
        .map_or("", |(before, _)| before.trim_end());
    if !prefix.ends_with(['|', ']']) {
        return log.lines().collect();
    }
    log.lines()
        .map(|line| match line.strip_prefix(prefix) {
            Some(rest) => rest.strip_prefix(' ').unwrap_or(rest),
            None => line,
        })
        .collect()
}

/// One exception, with the lines that led to it.
struct Exception<'a> {
    /// Last path segment: `ValidationError`.
    class: String,
    message: String,
    /// The lines between the traceback header and the exception line.
    frames: Vec<&'a str>,
}

impl Exception<'_> {
    fn headline(&self) -> String {
        if self.message.is_empty() {
            self.class.clone()
        } else {
            format!("{}: {}", self.class, self.message)
        }
    }
}

impl LogDistiller for PythonDistiller {
    fn language(&self) -> Language {
        Language::Python
    }

    fn distill(&self, log: &str) -> Distilled {
        if let Some(found) = failed_build(log) {
            return found;
        }
        if let Some(found) = resolver(log) {
            return found;
        }
        // An exception group draws a gutter down the left of its tracebacks.
        let flat = log.contains("Exception Group Traceback").then(|| {
            let gutter = regex!(r"(?m)^[ \t]*(?:\+[-+][-+ \d]*$|\+ |\| ?)");
            gutter.replace_all(log, "").into_owned()
        });
        let log = flat.as_deref().unwrap_or(log);
        let lines = without_log_prefix(log);
        let exceptions = exceptions(&lines);
        // A launcher only reports that its child failed; the child's own
        // traceback, printed earlier, is the error.
        let own = exceptions
            .iter()
            .rfind(|e| !LAUNCHER_ERRORS.contains(&e.class.as_str()));
        let Some(last) = own.or(exceptions.last()) else {
            return Distilled {
                message: last_error_line(&lines),
                runtime: Some("python".into()),
                ..Distilled::default()
            };
        };
        let chained = CHAIN_MARKERS.iter().any(|m| log.contains(m));
        let root = (chained && exceptions.len() > 1).then(|| &exceptions[0]);

        let mut packages = Vec::new();
        for exception in [Some(last), root].into_iter().flatten() {
            for module in named_modules(&exception.message) {
                add(&mut packages, &module);
            }
        }
        // Bottom-up: the final exception first, the frame nearest the raise first.
        let frames: Vec<&str> = exceptions
            .iter()
            .rev()
            .flat_map(|e| e.frames.iter().rev().copied())
            .collect();
        let (helpers, libraries): (Vec<String>, Vec<String>) = frames
            .iter()
            .filter_map(|line| site_package(line))
            .partition(|name| matches!(name.as_str(), "_pytest" | "pluggy" | "_virtualenv"));
        let has_third_party_frame = !libraries.is_empty();
        for module in libraries {
            add(&mut packages, &module);
        }
        if packages.is_empty() {
            for module in helpers {
                add(&mut packages, &module);
            }
        }

        let mut symbols = symbols_in(&last.message);
        symbols.retain(|s| !packages.iter().any(|p| p.eq_ignore_ascii_case(s)));

        Distilled {
            error_code: Some(last.class.clone()),
            message: last.headline(),
            root_cause: root.map(Exception::headline),
            symbols,
            packages,
            import_names: true,
            runtime: Some("python".into()),
            has_third_party_frame,
        }
    }
}

/// pip boxes a failed build's own traceback, indented, above a verdict that
/// only says which package failed. The traceback is the error.
fn failed_build(log: &str) -> Option<Distilled> {
    let (_, after) = log.split_once("lines of output]")?;
    let (block, _) = after.split_once("[end of output]")?;
    if !block.contains(TRACEBACK) {
        return None;
    }
    let indent = block
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(' ').len())
        .min()?;
    let inner: Vec<&str> = block
        .lines()
        .map(|l| l.get(indent..).unwrap_or(""))
        .collect();
    let mut found = PythonDistiller.distill(&inner.join("\n"));
    found.error_code.as_ref()?;

    let failed = regex!(concat!(
        r"Failed to build '([\w.\-]+)|Failed building wheel for ([\w.\-]+)",
        r"|(?m:^Collecting ([\w.\-]+))",
    ));
    let built = failed
        .captures_iter(log)
        .last()
        .and_then(|c| c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)));
    // pip only ran the build; its frames are in every such traceback.
    found.packages.retain(|p| p != "pip");
    if let Some(built) = built {
        let mut packages = Vec::new();
        add(&mut packages, built.as_str());
        for package in found.packages {
            add(&mut packages, &package);
        }
        found.packages = packages;
        found.import_names = false;
    }
    Some(found)
}

/// The PyPI name of an import whose distribution is a different word.
pub fn distribution_of(module: &str) -> Option<&'static str> {
    DISTRIBUTIONS
        .iter()
        .find(|(import, dist)| *import == module && normalize(import) != normalize(dist))
        .map(|(_, dist)| *dist)
}

/// Every exception in the log, in the order Python printed them.
fn exceptions<'a>(lines: &[&'a str]) -> Vec<Exception<'a>> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].contains(TRACEBACK) {
            i += 1;
            continue;
        }
        let start = i + 1;
        // Frames are indented; the exception line is the first that is not.
        let end = (start..lines.len())
            .find(|&j| !lines[j].trim().is_empty() && !lines[j].starts_with([' ', '\t', '|', '+']))
            .unwrap_or(lines.len());
        if let Some(exception) = lines
            .get(end)
            .and_then(|_| parse(lines, end, lines[start..end].to_vec()))
            .or_else(|| cut_off(lines, &lines[start..end]))
        {
            found.push(exception);
        }
        i = end;
    }
    if !found.is_empty() {
        return found;
    }

    // No traceback header: pytest's `E   Error: …`, or a bare `SyntaxError:`.
    let typed = regex!(
        r"^(?:E\s+)?(?:[A-Za-z_]\w*\.)*[A-Za-z_]\w*(?:Error|Exception|Exit|Interrupt|Group)\b:?"
    );
    let hit = lines.iter().rposition(|l| typed.is_match(l));
    if let Some(at) = hit {
        let frames = lines[..at].to_vec();
        found.extend(parse(lines, at, frames));
    }
    found
}

/// A traceback copied without its last line still shows the `raise`. Poetry and
/// other cleo programs print the message above it, under `[RuntimeError]`.
fn cut_off<'a>(lines: &[&'a str], frames: &[&'a str]) -> Option<Exception<'a>> {
    let raise = frames.iter().rfind(|l| !l.trim().is_empty())?;
    let class = regex!(r"^\s+raise (?:\w+\.)*([A-Z]\w*)\(").captures(raise)?[1].to_string();
    let boxed = format!("[{class}]");
    let message = lines
        .iter()
        .skip_while(|l| l.trim() != boxed)
        .skip(1)
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string();
    Some(Exception {
        class,
        message,
        frames: frames.to_vec(),
    })
}

/// Parses the exception line at `at`, pulling in detail from the lines below.
fn parse<'a>(lines: &[&'a str], at: usize, frames: Vec<&'a str>) -> Option<Exception<'a>> {
    let line = lines[at];
    let line = line.strip_prefix('E').map_or(line, |rest| {
        if rest.starts_with(char::is_whitespace) {
            rest.trim_start()
        } else {
            line
        }
    });
    let caps =
        regex!(r"^((?:[A-Za-z_]\w*\.)*[A-Za-z_]\w*)(?::[ \t]?(.*))?$").captures(line.trim_end())?;
    let class = caps[1].rsplit('.').next()?.to_string();
    let mut message = caps.get(2).map_or("", |m| m.as_str()).trim().to_string();

    let below = &lines[at + 1..];
    if regex!(r"^\d+ validation errors? for ").is_match(&message) {
        // Field name, then an indented reason. The bracket repeats user input.
        let mut detail = below.iter().take_while(|l| !l.trim().is_empty());
        if let (Some(field), Some(reason)) = (detail.next(), detail.next()) {
            message = format!("{message}: {}: {}", field.trim(), reason.trim());
        }
    } else if message.ends_with(':') {
        if let Some(next) = below.iter().map(|l| l.trim()).find(|l| !l.is_empty()) {
            message = format!("{message} {next}");
        }
    }
    let message = without_input_values(&message);
    Some(Exception {
        class,
        message,
        frames,
    })
}

/// Pydantic echoes the rejected value, which is user data: drop the bracket.
pub(crate) fn without_input_values(message: &str) -> String {
    let bracket = regex!(r"[ \t]*\[type=\w+.*$");
    let message = bracket.replace(message, "");
    regex!(r"input_value=.*$")
        .replace(&message, "")
        .trim()
        .to_string()
}

fn site_package(line: &str) -> Option<String> {
    let caps = regex!(r"(?:site|dist)-packages/([A-Za-z0-9_][\w\-]*)").captures(line)?;
    // An egg is a directory named after its version: `Sphinx-1.2.2-py2.7.egg`.
    let name = regex!(r"-\d.*$").replace(&caps[1], "");
    Some(name.into_owned())
}

/// Modules the message itself names.
fn named_modules(message: &str) -> Vec<String> {
    let patterns = [
        regex!(r"No module named '([A-Za-z_]\w*)"),
        regex!(r"cannot import name '\w+' from (?:partially initialized module )?'([A-Za-z_]\w*)"),
        regex!(r"module '([A-Za-z_]\w*)(?:\.\w+)*' has no attribute"),
        regex!(r"the `([A-Za-z][\w\-]*)` package"),
    ];
    let mut modules = Vec::new();
    for pattern in patterns {
        modules.extend(pattern.captures_iter(message).map(|c| c[1].to_string()));
    }
    modules
}

fn add(packages: &mut Vec<String>, module: &str) {
    const STDLIB: &[&str] = &[
        "abc",
        "argparse",
        "ast",
        "asyncio",
        "builtins",
        "collections",
        "concurrent",
        "contextlib",
        "csv",
        "ctypes",
        "dataclasses",
        "datetime",
        "email",
        "enum",
        "functools",
        "http",
        "importlib",
        "inspect",
        "io",
        "itertools",
        "json",
        "logging",
        "math",
        "multiprocessing",
        "os",
        "pathlib",
        "pickle",
        "re",
        "shutil",
        "socket",
        "sqlite3",
        "ssl",
        "string",
        "subprocess",
        "sys",
        "tempfile",
        "threading",
        "time",
        "tomllib",
        "typing",
        "unittest",
        "urllib",
        "uuid",
        "xml",
        "zipfile",
    ];
    if STDLIB.contains(&module) {
        return;
    }
    // `pydantic_core` and `pydantic-core` are one name: use the published one.
    let name = DISTRIBUTIONS
        .iter()
        .find(|(import, dist)| *import == module && normalize(import) == normalize(dist))
        .map_or(module, |(_, dist)| dist);
    if is_distribution_name(name) && !packages.iter().any(|p| p == name) {
        packages.push(name.to_string());
    }
}

/// A PyPI name that is also safe to join onto a directory.
pub fn is_distribution_name(name: &str) -> bool {
    name.len() <= 214 && regex!(r"^[A-Za-z0-9_](?:[A-Za-z0-9._\-]*[A-Za-z0-9_])?$").is_match(name)
}

fn symbols_in(message: &str) -> Vec<String> {
    // The length limit is applied below: `\w{1,60}` in the pattern takes tens of
    // milliseconds to compile.
    let quoted = regex!(
        r#"(?:cannot import name|has no attribute|unexpected keyword argument|name) '([A-Za-z_]\w+)'|`([A-Za-z_][\w.]+)(?:\(\))?`"#
    );
    quoted
        .captures_iter(message)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .filter(|m| m.as_str().chars().count() <= super::MAX_SYMBOL_CHARS)
        .map(|m| m.as_str().to_string())
        .collect()
}

fn last_error_line(lines: &[&str]) -> String {
    let nonempty = || lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
    nonempty()
        .rfind(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("error") || l.contains("failed")
        })
        .or_else(|| nonempty().next_back())
        .unwrap_or("")
        .to_string()
}

/// pip and uv failures have no traceback; the sentence is the evidence.
fn resolver(log: &str) -> Option<Distilled> {
    let (code, message, cause) = if log.contains(NO_SOLUTION) {
        let (_, after) = log.split_once(NO_SOLUTION)?;
        // uv wraps one argument over several lines behind a box drawing gutter.
        // `for split (python_full_version == '3.13.*'):` only says where.
        let after = match after.split_once('\n') {
            Some((scope, rest)) if scope.starts_with(" for ") && scope.ends_with(':') => rest,
            _ => after,
        };
        let prose = after
            .lines()
            .map(|l| l.trim_start_matches(|c: char| c.is_whitespace() || "│╰╭├─▶×:".contains(c)))
            .take_while(|l| !l.starts_with("hint:"))
            .collect::<Vec<_>>()
            .join(" ");
        let prose = prose.split_whitespace().collect::<Vec<_>>().join(" ");
        let first = prose
            .split_once(". ")
            .map_or(prose.as_str(), |(first, _)| first)
            .trim_end_matches('.');
        let message = format!("{NO_SOLUTION}: {first}");
        ("NoSolutionFound", message, None)
    } else if let Some(c) = regex!(r"(?m)^ERROR: (Cannot install .+?)\.?$").captures(log) {
        let cause = regex!(r"(?m)^[ \t]+([A-Za-z0-9._\-]+ \S+ depends on .+)$")
            .captures(log)
            .map(|c| c[1].to_string());
        ("ResolutionImpossible", c[1].to_string(), cause)
    } else if let Some(c) =
        regex!(r"(?m)^ERROR: (Could not find a version that satisfies the requirement \S+)")
            .captures(log)
    {
        ("NoMatchingDistribution", c[1].to_string(), None)
    } else if log.contains("externally-managed-environment") {
        (
            "externally-managed-environment",
            "pip refused to install: externally-managed-environment (PEP 668)".to_string(),
            None,
        )
    } else {
        let c =
            regex!(r"(?m)^[ \t]*(?:×|error:)[ \t]*(Failed to (?:build|download|prepare)[^\n]+)$")
                .captures(log)?;
        ("BuildFailed", c[1].to_string(), None)
    };

    let requirement = regex!(concat!(
        r"(?:requirement |Failed to (?:build|download|prepare)[^`\n]*`)([A-Za-z0-9][\w.\-]*)",
        r"|\b([A-Za-z][\w.\-]*)(?:\[[\w,\-]+\])?[ \t]?(?:==|>=|<=|~=|!=|<|>)[ \t]?\d",
    ));
    let mut packages = Vec::new();
    for text in [Some(message.as_str()), cause.as_deref()]
        .into_iter()
        .flatten()
    {
        for c in requirement.captures_iter(text) {
            let Some(name) = c.get(1).or_else(|| c.get(2)) else {
                continue;
            };
            let name = name.as_str();
            if !matches!(name.to_ascii_lowercase().as_str(), "python" | "pip") {
                add(&mut packages, name);
            }
        }
    }
    Some(Distilled {
        error_code: Some(code.into()),
        message,
        root_cause: cause,
        symbols: Vec::new(),
        packages,
        import_names: false,
        runtime: Some("python".into()),
        has_third_party_frame: false,
    })
}
