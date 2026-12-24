//! Path detection by hand-written scanner.
//!
//! Paths contain spaces, parentheses, apostrophes and non-ASCII names, which a
//! single regular expression handles badly. Everything absolute, home-relative
//! or project-relative goes; only the tail below `node_modules/` or
//! `site-packages/` survives, because it names a third-party package.

use std::sync::LazyLock;

use regex::Regex;

use super::{ScrubStats, LOCAL_PATH};

/// Longest URL scheme looked for.
const MAX_SCHEME: usize = 32;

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
            r"(([\w\-.]+?)[.\-](?:darwin|linux|win32|freebsd|android|openharmony)",
            r"-(?:x64|arm64|arm|ia32|ppc64|s390x|riscv64|loong64|universal)",
            r"(?:-(?:gnu|musl|msvc|eabi|gnueabi|gnueabihf|musleabi|musleabihf|androideabi))?",
            r"\.node)$",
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

/// `is_local` says whether a package name is the project's own.
pub(super) fn scrub_paths(
    text: &str,
    stats: &mut ScrubStats,
    is_local: &dyn Fn(&str) -> bool,
) -> String {
    let requirer = requiring_package(text).filter(|name| !is_local(name));
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        let scanned = scan_line(body, requirer, stats);
        let scanned = quoted_relative(&scanned, stats);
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
        let name = head
            .bytes()
            .rev()
            .take_while(|b| b.is_ascii_uppercase() || *b == b'_')
            .count();
        name > 0 && head[..head.len() - name].ends_with('<')
    })
}

/// The end of `text`, at most `max` bytes of it.
fn tail(text: &str, max: usize) -> &str {
    let mut from = text.len().saturating_sub(max);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

/// A compiler flag (`-I/opt/x`) or an escape left in serialised text
/// (`boom\n/srv/x`): a path written straight after either is still a path.
fn glued_lead(before: &str) -> bool {
    static LEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:(?:^|[^A-Za-z0-9_\-./\\])-[A-Za-z]{1,16}|\\[nrt])$").expect("lead regex")
    });
    LEAD.is_match(tail(before, 24))
}

fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

fn start_at(line: &str, i: usize) -> Option<Start> {
    let before = &line[..i];
    let rest = &line[i..];
    let bytes = rest.as_bytes();
    let first = *bytes.first()?;
    let glued = matches!(first, b'/' | b'~' | b'.' | b'$' | b'%') || first.is_ascii_alphabetic();
    let glued = glued && glued_lead(before);
    let after_word = !glued
        && before
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
    let bounded = || glued || boundary(before);

    if first.is_ascii_alphabetic() && !after_word {
        // `C:\`, `c:/`
        if bytes.get(1) == Some(&b':') && matches!(bytes.get(2), Some(b'/' | b'\\')) {
            return Some(Start::Path(3));
        }
        // Bounded, or a long run of `a.a.a.` is rescanned from every letter.
        let scheme_len = bytes
            .iter()
            .take(MAX_SCHEME)
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            .count();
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
            // Checked first, so a long run of `////` is not rescanned.
            if !bounded() {
                return None;
            }
            let slashes = rest.len() - rest.trim_start_matches('/').len();
            let next = rest[slashes..].chars().next()?;
            let named = next.is_alphanumeric()
                || matches!(
                    next,
                    '_' | '.' | '@' | '~' | '$' | '[' | '(' | '%' | '{' | '-' | '+' | '\u{fffd}'
                );
            named.then_some(Start::Path(slashes))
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
            (tail[len..].starts_with(is_separator) && bounded()).then_some(Start::Path(2 + len))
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
            (bounded() && !export).then_some(Start::Path(prefix.len()))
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
        .unwrap_or_else(|| trailing_words(line, start, unquoted_end(line, start, body)));
    trim_location(line, body, end)
}

/// `report.csv`, `.env` and `page.tsx` are whole file names; `clients` and
/// `app-1.2` may be the first word of a longer one.
fn has_extension(path: &str) -> bool {
    let name = path.rsplit(is_separator).next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(_, e)| {
        (1..=8).contains(&e.len())
            && e.bytes().all(|b| b.is_ascii_alphanumeric())
            && e.bytes().any(|b| b.is_ascii_alphabetic())
    })
}

/// Nothing marks where `/srv/clients/globex merger plan` ends, so the words that
/// follow an unquoted path go with it, up to punctuation or to a word that
/// plainly starts the rest of the sentence.
fn trailing_words(line: &str, start: usize, mut end: usize) -> usize {
    const SENTENCE: &[&str] = &[
        "already", "are", "because", "but", "can't", "cannot", "could", "couldn't", "did", "do",
        "does", "doesn't", "exists", "exited", "failed", "fails", "has", "have", "is", "isn't",
        "line", "no", "not", "returned", "returns", "then", "was",
    ];
    let path = &line[start..end];
    let system = [
        "/usr/", "/bin/", "/sbin/", "/lib/", "/lib64/", "/etc/", "/dev/", "/proc/",
    ]
    .iter()
    .any(|root| path.starts_with(root));
    if system || has_extension(path) || PACKAGE_ROOTS.iter().any(|root| path.contains(root)) {
        return end;
    }
    while let Some(rest) = line[end..].strip_prefix(' ') {
        if !rest.starts_with(char::is_alphanumeric) {
            break;
        }
        let stop = rest.find(|c: char| {
            c.is_whitespace()
                || matches!(c, ':' | ',' | ';' | '(' | ')' | '<' | '>' | '"' | '|' | '=')
        });
        let word = &rest[..stop.unwrap_or(rest.len())];
        // `spawn /x/tool ENOENT` keeps its code.
        let errno = word.len() >= 4
            && word.starts_with('E')
            && word.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
        if errno || SENTENCE.contains(&word) {
            break;
        }
        end += 1 + word.len();
    }
    end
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
                // `/srv/globex:app/dir` goes on; `/x/y.js:12:5` does not.
                let more = next.is_some_and(|n| !n.is_whitespace())
                    && line[i + 1..]
                        .chars()
                        .take(256)
                        .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`' | ')'))
                        .any(is_separator);
                if !drive && !more {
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
    let path = &line[start..space];
    if let Some((at, sep)) = rest
        .char_indices()
        .take(128)
        .find(|(_, c)| is_separator(*c))
    {
        let chunk = &rest[..at];
        let plain = !chunk.is_empty()
            && !chunk.ends_with(char::is_whitespace)
            && !chunk.contains([':', '"', '<', '>', '|', ',', ';', '=', '`'])
            // After a whole file name, many words are more likely prose.
            && (!has_extension(path) || chunk.split_whitespace().nth(4).is_none());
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
    // Read from the end: splitting the whole path at every space is quadratic.
    let mut segments = path.rsplit(is_separator).filter(|s| !s.is_empty());
    let last = segments.next();
    let parent = segments.next();

    // The path stops at the account name: `C:\Users\John Smith`.
    let at_user = parent.is_some_and(|p| p.eq_ignore_ascii_case("users") || p == "home");
    if at_user
        && last.is_some_and(|s| s.split_whitespace().nth(2).is_none())
        && (capitalized || ends_line)
    {
        return Some(space + gap + word_len);
    }

    // A final name with a space in it: `/x/My Documents`, `/x/My File.txt`.
    let unfinished = parent.is_some() && last.is_some_and(|s| !s.contains('.'));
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

/// Files that hold data or keys, whose names say what a project is about.
const DATA_EXTENSIONS: &[&str] = &[
    "bak", "csv", "db", "doc", "docx", "dump", "kdbx", "key", "ods", "p12", "parquet", "pdf",
    "pem", "pfx", "pptx", "sqlite", "sqlite3", "tsv", "xls", "xlsx",
];

fn extension_of(path: &str) -> String {
    let name = path.rsplit(is_separator).next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or_else(String::new, |(_, e)| e.to_ascii_lowercase())
}

/// A quoted file name with directories (`'data/acme/customers.csv'`), or a
/// quoted data file. `'react-dom/client'` has no extension and stays.
fn quoted_relative(line: &str, stats: &mut ScrubStats) -> String {
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    let mut i = 0;
    while let Some(c) = line[i..].chars().next() {
        let at = i;
        i += c.len_utf8();
        if !matches!(c, '"' | '\'' | '`')
            || line[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            continue;
        }
        let Some(end) = closing_quote(line, i, c) else {
            continue;
        };
        let inside = &line[i..end];
        if is_private_file(&line[..at], inside) {
            out.push_str(&line[copied..i]);
            out.push_str(LOCAL_PATH);
            copied = end;
            stats.local_paths += 1;
        }
        i = end + c.len_utf8();
    }
    out.push_str(&line[copied..]);
    out
}

fn is_private_file(before: &str, inside: &str) -> bool {
    if inside.starts_with(['/', '\\', '<', '@', ' '])
        || inside.contains("://")
        || inside.contains('<')
        || PACKAGE_ROOTS.iter().any(|root| inside.contains(root))
        || !has_extension(inside)
    {
        return false;
    }
    let extension = extension_of(inside);
    if DATA_EXTENSIONS.contains(&extension.as_str()) {
        return true;
    }
    if !inside.contains(is_separator) {
        return false;
    }
    // `Cannot find module 'lodash/fp.js'` names a package's own file.
    let lead = before.trim_end().to_ascii_lowercase();
    let module = ["module", "package", "resolve", "import", "from", "subpath"]
        .iter()
        .any(|word| lead.ends_with(word));
    !(module && ["cjs", "css", "js", "json", "less", "mjs", "scss"].contains(&extension.as_str()))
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
    // `data/acme/q3.csv`, or any file two directories down.
    let data = DATA_EXTENSIONS.contains(&extension);
    let nested = normal.matches('/').nth(1).is_some() && has_extension(&normal);
    (source || (asset && project_dir) || own_tree || data || nested).then(|| LOCAL_PATH.to_string())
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
        let behind = tail(&text[..m.start()], 512);
        let lead = behind
            .rsplit(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`'))
            .next()
            .unwrap_or("");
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
