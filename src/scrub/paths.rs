//! Path detection by hand-written scanner.
//!
//! Paths contain spaces, parentheses, apostrophes and non-ASCII names, which a
//! single regular expression handles badly. Everything absolute, home-relative
//! or project-relative goes; only the tail below `node_modules/` or
//! `site-packages/` survives, because it names a third-party package.

use std::sync::LazyLock;

use regex::Regex;

use super::{ScrubStats, LOCAL_PATH};

/// Longest quoted or parenthesised run searched for its closing character.
const CLOSE_SEARCH: usize = 1024;

const PACKAGE_ROOTS: &[&str] = &["node_modules/", "site-packages/", "dist-packages/"];

enum Start {
    /// A path begins here; this many bytes of prefix are already consumed.
    Path(usize),
    /// A remote URL of this length, to be left as it is.
    Url(usize),
}

/// The file name of a platform build such as `../pkg.linux-x64-gnu.node`, when
/// it is named after the dependency that asked for it (`pkg`, `@pkg/core` or
/// `@scope/pkg` as `scope-pkg`). That name is already kept as part of the
/// `node_modules/` path, so nothing new is shown. The directories still go.
fn dependency_binary<'a>(path: &'a str, requirer: &str) -> Option<&'a str> {
    static BINARY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^\.\.?[/\\](?:.*[/\\])?",
            r"(([\w\-.]+?)[.\-](?:darwin|linux|win32|freebsd|android)-[a-z0-9_\-]+\.node)$",
        ))
        .expect("native binary regex")
    });
    let captures = BINARY.captures(path)?;
    let stem = captures.get(2)?.as_str();
    let (scope, name) = match requirer.strip_prefix('@') {
        Some(scoped) => scoped.split_once(['/', '\\'])?,
        None => ("", requirer),
    };
    let named_after = stem == name || stem == scope || stem == format!("{scope}-{name}");
    named_after.then(|| captures.get(1).map(|file| file.as_str()))?
}

/// The package of the first file in a Node require stack, if it is a dependency.
fn requiring_package(text: &str) -> Option<&str> {
    static REQUIRER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"Require stack:[ \t]*\n[ \t]*- [^\n]*node_modules[/\\]",
            r"((?:@[\w\-.]+[/\\])?[\w\-.]+)",
        ))
        .expect("require regex")
    });
    Some(REQUIRER.captures(text)?.get(1)?.as_str())
}

pub(super) fn scrub_paths(text: &str, stats: &mut ScrubStats) -> String {
    let requirer = requiring_package(text);
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        let scanned = scan_line(body, requirer, stats);
        out.push_str(&relative_tokens(&scanned, stats));
        out.push_str(newline);
    }
    out
}

fn scan_line(line: &str, requirer: Option<&str>, stats: &mut ScrubStats) -> String {
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    let mut i = 0;
    while let Some(c) = line[i..].chars().next() {
        match start_at(line, i) {
            Some(Start::Url(len)) => i += len.max(1),
            Some(Start::Path(prefix)) => {
                let end = path_end(line, i, prefix);
                out.push_str(&line[copied..i]);
                let path = &line[i..end];
                match requirer.and_then(|package| dependency_binary(path, package)) {
                    Some(name) => out.push_str(name),
                    None => out.push_str(&replacement(path)),
                }
                stats.local_paths += 1;
                copied = end;
                i = end;
            }
            None => i += c.len_utf8(),
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// Whether a path may begin right after the text `before`.
fn boundary(before: &str) -> bool {
    match before.chars().next_back() {
        None => true,
        Some(c) if c.is_alphanumeric() => false,
        Some('>') => !ends_with_placeholder(before),
        Some(c) => !matches!(
            c,
            '.' | '_' | '-' | '/' | '\\' | '~' | '$' | '}' | ')' | ']' | '<' | '@' | '%' | '#'
        ),
    }
}

fn ends_with_placeholder(before: &str) -> bool {
    before.strip_suffix('>').is_some_and(|head| {
        head.rfind('<').is_some_and(|open| {
            let name = &head[open + 1..];
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        })
    })
}

fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

fn start_at(line: &str, i: usize) -> Option<Start> {
    let before = &line[..i];
    let rest = &line[i..];
    let bytes = rest.as_bytes();
    let first = *bytes.first()?;
    let after_word = before
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric);

    if first.is_ascii_alphabetic() && !after_word {
        // `C:\`, `c:/`
        if bytes.get(1) == Some(&b':') && matches!(bytes.get(2), Some(b'/' | b'\\')) {
            return Some(Start::Path(3));
        }
        let scheme_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .unwrap_or(rest.len());
        if rest[scheme_len..].starts_with(":/") {
            let scheme = rest[..scheme_len].to_ascii_lowercase();
            if matches!(
                scheme.as_str(),
                "file"
                    | "webpack"
                    | "webpack-internal"
                    | "turbopack"
                    | "vscode"
                    | "vscode-remote"
                    | "rsc"
                    | "vite-node"
            ) {
                return Some(Start::Path(scheme_len + 2));
            }
            if rest[scheme_len..].starts_with("://") {
                let len = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>'))
                    .unwrap_or(rest.len());
                return Some(Start::Url(len));
            }
        }
        return None;
    }

    match first {
        b'/' => {
            let slashes = rest.len() - rest.trim_start_matches('/').len();
            let next = rest[slashes..].chars().next()?;
            let named = next.is_alphanumeric()
                || matches!(
                    next,
                    '_' | '.' | '@' | '~' | '$' | '[' | '(' | '%' | '{' | '-' | '+' | '\u{fffd}'
                );
            (named && boundary(before)).then_some(Start::Path(slashes))
        }
        // UNC: `\\server\share`, `\\?\C:\`, `\\wsl$\`.
        b'\\' => {
            let host = rest.strip_prefix(r"\\")?;
            let len = host
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '?' | '.' | '$' | '_' | '-')))
                .unwrap_or(host.len());
            (len > 0 && host[len..].starts_with('\\') && !before.ends_with('\\'))
                .then_some(Start::Path(2))
        }
        b'~' => {
            let tail = &rest[1..];
            let len = tail
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.')))
                .unwrap_or(tail.len());
            (tail[len..].starts_with(is_separator) && boundary(before))
                .then_some(Start::Path(2 + len))
        }
        b'$' | b'%' => {
            static ENV_HOME: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"(?i)^(?:\$\{?(?:env:)?(?:HOME|USERPROFILE|APPDATA|LOCALAPPDATA|PWD)\}?|%(?:HOME|HOMEPATH|USERPROFILE|APPDATA|LOCALAPPDATA|TEMP|TMP)%)[/\\]")
                    .expect("env path regex")
            });
            ENV_HOME.find(rest).map(|m| Start::Path(m.end()))
        }
        b'.' | b'@' | b'[' => {
            let prefix = ["./", r".\", "../", r"..\", "@/", "[project]/"]
                .iter()
                .find(|p| rest.starts_with(*p))?;
            // `Package subpath './x'` names a third-party export, not a file.
            let export = ["subpath '", "subpath \"", "Missing \""]
                .iter()
                .any(|lead| before.ends_with(lead));
            (boundary(before) && !export).then_some(Start::Path(prefix.len()))
        }
        _ => None,
    }
}

/// Finds where the path starting at `start` ends.
fn path_end(line: &str, start: usize, prefix: usize) -> usize {
    let body = (start + prefix).min(line.len());
    let opener = line[..start].chars().next_back();
    let quote = match opener {
        Some(q @ ('"' | '\'' | '`')) => Some(q),
        Some('‘') => Some('’'),
        Some('“') => Some('”'),
        _ => None,
    };
    let end = quote
        .and_then(|q| closing_quote(line, body, q))
        .or_else(|| {
            (opener == Some('('))
                .then(|| closing_paren(line, body))
                .flatten()
        })
        .unwrap_or_else(|| unquoted_end(line, start, body));
    trim_location(line, body, end)
}

/// A quote followed by a letter is an apostrophe, as in `O'Brien`.
fn closing_quote(line: &str, from: usize, quote: char) -> Option<usize> {
    line[from..]
        .char_indices()
        .take_while(|(i, _)| *i < CLOSE_SEARCH)
        .find(|(i, c)| {
            *c == quote && !line[from + i + c.len_utf8()..].starts_with(char::is_alphanumeric)
        })
        .map(|(i, _)| from + i)
}

fn closing_paren(line: &str, from: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in line[from..].char_indices() {
        if i >= CLOSE_SEARCH {
            break;
        }
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(from + i),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn unquoted_end(line: &str, start: usize, body: usize) -> usize {
    let mut i = body;
    let mut depth = 0usize;
    while let Some(c) = line[i..].chars().next() {
        let next = line[i + c.len_utf8()..].chars().next();
        match c {
            c if c.is_whitespace() => match continuation(line, start, i) {
                Some(resume) => {
                    i = resume;
                    continue;
                }
                None => break,
            },
            ':' => {
                // Only a drive letter's colon belongs to a path.
                let head = &line[..i];
                let drive = next.is_some_and(is_separator)
                    && head.ends_with(|c: char| c.is_ascii_alphabetic())
                    && head[..head.len() - 1].ends_with(is_separator);
                if !drive {
                    break;
                }
            }
            '"' | '<' | '>' | '|' | '`' | '”' => break,
            '\'' | '’' if !next.is_some_and(char::is_alphanumeric) => break,
            ',' | ';' if next.is_none_or(char::is_whitespace) => break,
            '(' => {
                static POSITION: LazyLock<Regex> =
                    LazyLock::new(|| Regex::new(r"^\(\d+(?:,\d+)?\)").expect("position regex"));
                if POSITION.is_match(&line[i..]) {
                    break;
                }
                depth += 1;
            }
            ')' if depth == 0 => break,
            ')' => depth -= 1,
            _ => {}
        }
        i += c.len_utf8();
    }
    i
}

/// Decides whether the space at `space` sits inside a directory or user name.
/// Returns where to resume scanning when it does.
fn continuation(line: &str, start: usize, space: usize) -> Option<usize> {
    let tail = &line[space..];
    let rest = tail.trim_start_matches(' ');
    let gap = tail.len() - rest.len();
    let drive = rest.as_bytes().get(1) == Some(&b':');
    if gap == 0
        || drive
        || rest.starts_with(['-', '/', '\\', '<', '~', '$', '%', '"', '\'', '`', '.', '@'])
    {
        return None;
    }

    // A later separator means these words are a middle segment: `My Project/src`.
    if let Some((at, sep)) = rest.char_indices().take(64).find(|(_, c)| is_separator(*c)) {
        let chunk = &rest[..at];
        let plain = !chunk.is_empty()
            && !chunk.ends_with(char::is_whitespace)
            && !chunk.contains([':', '"', '<', '>', '|', ',', ';', '=', '`'])
            && chunk.split_whitespace().count() <= 4;
        if plain {
            return Some(space + gap + at + sep.len_utf8());
        }
    }

    let word_len = rest
        .find(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    ':' | ',' | ';' | ')' | '"' | '\'' | '<' | '>' | '|' | '(' | '/' | '\\'
                )
        })
        .unwrap_or(rest.len());
    let word = &rest[..word_len];
    if word.is_empty() {
        return None;
    }
    let ends_line = rest[word_len..].trim().is_empty()
        || rest[word_len..].starts_with([':', ',', ';', ')', '"', '\'']);
    let capitalized = word.starts_with(char::is_uppercase);
    let path = &line[start..space];
    let segments: Vec<&str> = path.split(is_separator).filter(|s| !s.is_empty()).collect();

    // The path stops at the account name: `C:\Users\John Smith`.
    let at_user = segments.len() >= 2 && {
        let parent = segments[segments.len() - 2];
        parent.eq_ignore_ascii_case("users") || parent == "home"
    };
    let user_words = segments.last().map_or(0, |s| s.split_whitespace().count());
    if at_user && user_words <= 2 && (capitalized || ends_line) {
        return Some(space + gap + word_len);
    }

    // A final name with a space in it: `/x/My Documents`, `/x/My File.txt`.
    let unfinished = segments.len() >= 2 && segments.last().is_some_and(|s| !s.contains('.'));
    (unfinished && ends_line && (capitalized || word.contains('.')))
        .then_some(space + gap + word_len)
}

/// Leaves `:line:column` and trailing punctuation outside the replaced span.
fn trim_location(line: &str, body: usize, end: usize) -> usize {
    static LOCATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?::\d+){1,2}$").expect("location regex"));
    let mut path = line[body..end].trim_end_matches(['.', '!', '?', ':', ' ']);
    if let Some(m) = LOCATION.find(path) {
        path = &path[..m.start()];
    }
    body + path.len()
}

/// `<LOCAL_PATH>`, keeping only a package tail.
fn replacement(path: &str) -> String {
    match package_tail(path) {
        Some(tail) => format!("{LOCAL_PATH}/{tail}"),
        None => LOCAL_PATH.to_string(),
    }
}

fn package_tail(path: &str) -> Option<String> {
    let mut normal = path.replace('\\', "/").replace("%40", "@");
    while normal.contains("//") {
        normal = normal.replace("//", "/");
    }
    // The last root wins: pnpm store names can encode local directories.
    let (at, root) = PACKAGE_ROOTS
        .iter()
        .filter_map(|root| normal.rfind(root).map(|at| (at, *root)))
        .filter(|(at, _)| *at == 0 || normal[..*at].ends_with('/'))
        .max_by_key(|(at, _)| *at)?;
    let inside = &normal[at + root.len()..];
    let inside = inside
        .find(|c: char| !(c.is_ascii_alphanumeric() || "@._+-/[]()".contains(c)))
        .map_or(inside, |cut| &inside[..cut])
        .trim_end_matches(['/', '.']);
    if inside.is_empty() || inside.starts_with(".pnpm") {
        return None;
    }
    let root = if root == "dist-packages/" {
        "site-packages/"
    } else {
        root
    };
    Some(format!("{root}{inside}"))
}

/// Relative paths with no `./`: `src/app/page.tsx`, `packages/web/node_modules/x`.
fn relative_tokens(line: &str, stats: &mut ScrubStats) -> String {
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"[^\s"'`()<>|,;:=\[\]{}*?]+"#).expect("token regex"));
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    for m in TOKEN.find_iter(line) {
        let token = m.as_str().trim_end_matches(['.', '!']);
        if !token.contains(is_separator)
            || token.starts_with(['/', '\\', '.', '@'])
            || ends_with_placeholder(&line[..m.start()])
        {
            continue;
        }
        let Some(replaced) = classify_relative(token) else {
            continue;
        };
        out.push_str(&line[last..m.start()]);
        out.push_str(&replaced);
        last = m.start() + token.len();
        stats.local_paths += 1;
    }
    out.push_str(&line[last..]);
    out
}

fn classify_relative(token: &str) -> Option<String> {
    let normal = token.replace('\\', "/");
    let rooted = PACKAGE_ROOTS
        .iter()
        .filter_map(|root| normal.find(root))
        .filter(|at| *at == 0 || normal[..*at].ends_with('/'))
        .min();
    match rooted {
        // Already starts at the package root.
        Some(0) => return None,
        Some(_) => return Some(replacement(&normal)),
        None => {}
    }
    let (first, _) = normal.split_once('/')?;
    let last = normal.rsplit('/').next().unwrap_or("");
    let extension = last.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let extension = extension.as_deref().unwrap_or("");

    let source = matches!(
        extension,
        "ts" | "tsx" | "jsx" | "mts" | "cts" | "vue" | "svelte" | "astro" | "py" | "pyi" | "ipynb"
    );
    let asset = matches!(
        extension,
        "js" | "mjs"
            | "cjs"
            | "json"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "md"
            | "mdx"
            | "html"
            | "toml"
            | "yaml"
            | "yml"
            | "env"
            | "sql"
            | "txt"
            | "lock"
    );
    let project_dir = matches!(
        first,
        "src"
            | "app"
            | "pages"
            | "components"
            | "lib"
            | "libs"
            | "utils"
            | "server"
            | "client"
            | "tests"
            | "test"
            | "spec"
            | "scripts"
            | "config"
            | "packages"
            | "apps"
            | "services"
            | "modules"
            | "features"
            | "hooks"
            | "store"
            | "api"
            | "routes"
            | "views"
            | "models"
            | "backend"
            | "frontend"
            | "public"
            | "styles"
            | "assets"
            | "internal"
            | "web"
    );
    let own_tree = matches!(first, "src" | "components" | "pages" | "features");
    (source || (asset && project_dir) || own_tree).then(|| LOCAL_PATH.to_string())
}

/// Account names appearing in home paths, so bare mentions can be removed too.
pub(super) fn collect_user_names(text: &str, sink: &mut dyn FnMut(&str)) {
    static HOME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:(?:^|[^A-Za-z0-9._\-])(?:/home/|/Users/)|@fs/(?:home|Users)/|[A-Za-z]:[/\\]+(?i:users)[/\\]+|/mnt/[a-z]/(?i:users)/|\\+(?i:users)\\+)([^/\\:"'`<>()\n]{1,64})"#)
            .expect("home regex")
    });
    for caps in HOME.captures_iter(text) {
        let Some(name) = caps.get(1) else { continue };
        let bounded = text[name.end()..].starts_with(['/', '\\', '"', '\'']);
        let segment = name.as_str().trim();
        if bounded {
            sink(segment);
            segment.split_whitespace().for_each(&mut *sink);
        } else if let Some(word) = segment.split([' ', ',', ';']).next() {
            sink(word);
        }
    }
}

/// Last line of defence for home directories the scanner did not anchor on,
/// such as `-I/home/x` or percent-encoded URLs.
pub(super) fn sweep(text: &str, stats: &mut ScrubStats) -> String {
    static ENCODED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:%2F|%5C)(?:home|users|root)(?:%2F|%5C)[^\s"'&<>]*"#)
            .expect("encoded path regex")
    });
    static HOMES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:[/\\]+home[/\\]+|[/\\]+Users[/\\]+|\\+users\\+)[^\s"'`<>:()]+"#)
            .expect("home sweep regex")
    });
    let mut count = 0;
    let text = ENCODED.replace_all(text, |_: &regex::Captures<'_>| {
        count += 1;
        LOCAL_PATH
    });
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in HOMES.find_iter(&text) {
        let token_start = text[..m.start()]
            .rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`'))
            .map_or(0, |i| i + 1);
        let lead = &text[token_start..m.start()];
        // Kept package tails and public URLs are intentional.
        if lead.contains("<LOCAL_PATH>/") || lead.contains("://") {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(LOCAL_PATH);
        last = m.end();
        count += 1;
    }
    out.push_str(&text[last..]);
    stats.local_paths += count;
    out
}
