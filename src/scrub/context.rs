//! What no shape gives away on its own: credentials written in prose or in a
//! command line, hosts and repositories in network errors, and personal data.
//! Each rule needs the words around a value to decide.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::names::reads_as_words;
use super::{
    is_mangled_symbol, is_placeholder, is_type_word, re, replace_counted, ScrubStats, SECRET,
};

const PII: &str = "<PII>";

/// Words that follow "password is" in a sentence rather than give one away.
const NOT_A_VALUE: &[&str] = &[
    "a",
    "about",
    "already",
    "also",
    "an",
    "and",
    "are",
    "argument",
    "at",
    "authentication",
    "be",
    "been",
    "being",
    "blank",
    "but",
    "by",
    "can",
    "cannot",
    "check",
    "correct",
    "could",
    "currently",
    "did",
    "does",
    "either",
    "empty",
    "expired",
    "failed",
    "field",
    "file",
    "for",
    "format",
    "from",
    "has",
    "have",
    "if",
    "in",
    "incorrect",
    "invalid",
    "is",
    "long",
    "mandatory",
    "manager",
    "mismatch",
    "missing",
    "must",
    "name",
    "necessary",
    "needed",
    "neither",
    "nil",
    "no",
    "none",
    "not",
    "now",
    "null",
    "of",
    "on",
    "option",
    "or",
    "parameter",
    "please",
    "property",
    "required",
    "reset",
    "revoked",
    "set",
    "short",
    "should",
    "supplied",
    "the",
    "to",
    "too",
    "type",
    "undefined",
    "unset",
    "valid",
    "value",
    "was",
    "weak",
    "when",
    "with",
    "wrong",
];

/// Hosts anyone's build talks to: naming one says nothing about the user.
const PUBLIC_HOSTS: &[&str] = &[
    "localhost",
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "registry.npmmirror.com",
    "npmjs.org",
    "nodejs.org",
    "pypi.org",
    "files.pythonhosted.org",
    "download.pytorch.org",
    "huggingface.co",
    "github.com",
    "api.github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    "crates.io",
    "index.crates.io",
    "fonts.googleapis.com",
    "fonts.gstatic.com",
    "api.openai.com",
    "api.anthropic.com",
];

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| re($pattern));
        &*RE
    }};
}

/// Replaces only the `v` group of each match that `keep` does not spare.
fn replace_value(
    text: &str,
    regex: &Regex,
    count: &mut usize,
    placeholder: &str,
    keep: impl Fn(&Captures<'_>, &str) -> bool,
) -> String {
    replace_counted(text, regex, count, |c| {
        let whole = c.get(0)?;
        let value = c.name("v")?;
        let bare = value.as_str().trim_matches(['"', '\'', '`']);
        let bare = bare.trim_end_matches(['.', ':', '!', '?']);
        if bare.is_empty() || is_placeholder(bare) || keep(c, bare) {
            return None;
        }
        // Keep the quotes and the sentence's full stop around the value.
        let start = value.start() - whole.start();
        let end = value.end() - whole.start();
        let found = value.as_str().find(bare)?;
        Some(format!(
            "{}{}{placeholder}{}{}",
            &whole.as_str()[..start],
            &value.as_str()[..found],
            &value.as_str()[found + bare.len()..],
            &whole.as_str()[end..],
        ))
    })
}

/// Long enough, with a digit: more likely generated than a word.
fn looks_random(value: &str) -> bool {
    value.len() >= 8 && value.bytes().any(|b| b.is_ascii_digit())
}

/// `setPassword("...")`, `StringCredentialValue("...")`: the literal argument
/// of a call whose name says it takes or returns a credential.
fn call_literals(text: &str, count: &mut usize) -> String {
    let call = regex!(concat!(
        r#"(?i)\b[A-Za-z_][A-Za-z0-9_:.\-]*?"#,
        r#"(?:password|passwd|passphrase|passcode|secret|token|credential|api_?key|access_?key|totp|hotp|otp)"#,
        r#"[A-Za-z0-9_:.\-]*[ \t]*\([^)\n]{0,300}\)"#,
    ));
    let literal = regex!(r#""(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'"#);
    replace_counted(text, call, count, |c| {
        let whole = &c[0];
        let replaced = literal.replace_all(whole, |l: &Captures| {
            let raw = &l[0];
            let bare = raw.trim_matches(['"', '\'']);
            let lower = bare.to_ascii_lowercase();
            let encoding = matches!(
                lower.as_str(),
                "utf-8"
                    | "utf8"
                    | "ascii"
                    | "base64"
                    | "hex"
                    | "json"
                    | "text"
                    | "latin-1"
                    | "binary"
                    | "pem"
            ) || lower.starts_with("sha")
                || lower.starts_with("md5")
                || lower.starts_with("blake")
                || lower == "counter"
                || lower == "issuer"
                || lower == "interval";
            if bare.is_empty()
                || is_placeholder(bare)
                || is_type_word(bare)
                || encoding
                || lower.contains("password")
                || super::names::is_stand_in(bare)
                || super::names::is_reference(bare)
            {
                return raw.to_string();
            }
            format!("{}{SECRET}{}", &raw[..1], &raw[raw.len() - 1..])
        });
        (replaced != whole).then(|| replaced.into_owned())
    })
}

/// `password is x`, `invalid password 'x'`, `API key provided: x`, XML tags,
/// credential tuples and the password flags of common clients.
pub(super) fn credentials(text: &str, stats: &mut ScrubStats) -> String {
    let count = &mut stats.secrets;
    let text = call_literals(text, count);
    let prose = regex!(concat!(
        r"(?i)\b(?P<key>password|passwd|passphrase|passcode|pwd|secret|credential",
        r"|api[ _\-]?key|access[ _\-]?key|private[ _\-]?key|token)s?",
        r"(?P<mid>(?:[ \t]+(?:is|was|provided|given|supplied|used|sent|received))*",
        r"(?:[ \t]*:[ \t]*|[ \t]+))",
        r#"(?P<v>'[^'\n]*'|"[^"\n]*"|`[^`\n]*`|[^\s'"`,;(){}\[\]<>=]+)"#,
    ));
    let text = replace_value(&text, prose, count, SECRET, |c, value| {
        let lower = value.to_ascii_lowercase();
        if NOT_A_VALUE.contains(&lower.as_str())
            || is_type_word(value)
            || super::names::is_reference(value)
        {
            return true;
        }
        // `Unexpected token 'export'` is a parser talking.
        if c["key"].eq_ignore_ascii_case("token") {
            return !looks_random(value);
        }
        let quoted = c["v"].starts_with(['"', '\'', '`']);
        let stated = c["mid"].trim() != "";
        // `invalid password format` has neither.
        !quoted && !stated && !value.bytes().any(|b| !b.is_ascii_alphabetic())
    });
    let xml = regex!(concat!(
        r"(?i)<[\w:.\-]*(?:password|passwd|pwd|secret|token|api[_\-]?key|credential)[\w:.\-]*",
        r"(?:[ \t][^<>\n]*)?>(?P<v>[^<\n]+)</",
    ));
    let text = replace_value(&text, xml, count, SECRET, |_, _| false);
    let short = regex!(r#"(?i)\b(?:pass|pw)[ \t]*=[ \t]*(?P<v>[^\s,;&"'<]+)"#);
    let text = replace_value(&text, short, count, SECRET, |_, _| false);
    let glued = regex!(concat!(
        r"\b(?:mysql|mysqldump|mysqladmin|mariadb)\b[^\n]*?[ \t]-p",
        r#"(?P<v>'[^'\n]*'|"[^"\n]*"|[^\s'"<]+)"#,
    ));
    let text = replace_value(&text, glued, count, SECRET, |_, _| false);
    let spaced = regex!(concat!(
        r"\b(?:sshpass|(?:docker|podman|helm registry) login)\b[^\n]*?[ \t]-p[ \t]+",
        r#"(?P<v>'[^'\n]*'|"[^"\n]*"|[^\s'"<]+)"#,
    ));
    let text = replace_value(&text, spaced, count, SECRET, |_, _| false);
    tuples(&text, count)
}

/// `login failed for ('admin','x')`: two or more quoted values on such a line.
fn tuples(text: &str, count: &mut usize) -> String {
    let about = regex!(r"(?i)log[ \-]?in|sign[ \-]?in|auth|credential|password");
    let tuple = regex!(concat!(
        r#"\([ \t]*(?:'[^'\n]*'|"[^"\n]*")"#,
        r#"(?:[ \t]*,[ \t]*(?:'[^'\n]*'|"[^"\n]*"))+[ \t]*\)"#,
    ));
    text.split_inclusive('\n')
        .map(|line| {
            if !about.is_match(line) {
                return line.to_string();
            }
            replace_counted(line, tuple, count, |_| Some(format!("({SECRET})")))
        })
        .collect()
}

/// Keys with no label and no known prefix: long, with a digit, and not words.
pub(super) fn bare_tokens(text: &str, stats: &mut ScrubStats) -> String {
    let has = |token: &str, class: fn(&u8) -> bool| token.as_bytes().iter().any(class);
    // With `_` and `-` as letters, a token needs both cases: this spares wheel
    // tags and package names.
    let mixed = regex!(r"[A-Za-z0-9_\-]{20,}");
    let text = replace_counted(text, mixed, &mut stats.secrets, |c| {
        (has(&c[0], u8::is_ascii_uppercase)
            && has(&c[0], u8::is_ascii_lowercase)
            && has(&c[0], u8::is_ascii_digit)
            && !reads_as_words(&c[0])
            && !is_mangled_symbol(&c[0]))
        .then(|| SECRET.into())
    });
    // `_` is matched so that a mangled name is seen whole.
    let run = regex!(r"_Z\w{18,}|[A-Za-z0-9]{20,}");
    replace_counted(&text, run, &mut stats.secrets, |c| {
        let token = &c[0];
        let letters = token.bytes().filter(u8::is_ascii_alphabetic).count();
        // Below the length of a digest, hex numbers a device or a build.
        let number = token.bytes().all(|b| b.is_ascii_hexdigit());
        (letters >= 4
            && letters < token.len()
            && !number
            && !reads_as_words(token)
            && !is_mangled_symbol(token))
        .then(|| SECRET.into())
    })
}

/// Hosts named by network errors, and repositories named by git.
pub(super) fn remotes(text: &str, stats: &mut ScrubStats) -> String {
    let host = regex!(concat!(
        r"(?i)(?:(?P<errno>\b(?:ENOTFOUND|EAI_AGAIN|ECONNREFUSED|ECONNRESET|ECONNABORTED",
        r"|ETIMEDOUT|EHOSTUNREACH|ENETUNREACH)[ \t]+)",
        r"|\b(?:resolve host:?|translate host name|connect to(?: host| server)?",
        r"|connection to|unknown host)[ \t]+",
        r"|\bhost(?:name)?[ \t]*[=:][ \t]*)",
        r#"["']?(?P<v>[A-Za-z0-9][A-Za-z0-9._\-]*)"#,
    ));
    let text = replace_value(
        text,
        host,
        &mut stats.internal_hosts,
        "<INTERNAL_HOST>",
        |c, value| {
            let lower = value.to_ascii_lowercase();
            // IP addresses have their own rule.
            if PUBLIC_HOSTS.contains(&lower.as_str())
                || value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            {
                return true;
            }
            let shaped = value
                .bytes()
                .any(|b| matches!(b, b'.' | b'-') || b.is_ascii_digit());
            if shaped {
                return false;
            }
            // A plain word is a host only where an error code puts one, with a
            // port or nothing after it.
            let after = c.get(0).map_or(0, |m| m.end());
            let rest = c.name("errno").map(|_| after);
            !rest.is_some_and(|at| {
                text[at..].is_empty() || text[at..].starts_with([':', '\n', '"', '\''])
            })
        },
    );
    let repository = regex!(r#"(?i)\brepository[ \t]+(?P<v>'[^'\n]+'|"[^"\n]+")"#);
    replace_value(
        &text,
        repository,
        &mut stats.internal_hosts,
        "<PRIVATE_REPO>",
        |_, _| false,
    )
}

/// Phone, card and national ID numbers, street addresses, account names in
/// database errors, `KeyError` keys that are data, and TypeScript string types.
pub(super) fn personal(text: &str, stats: &mut ScrubStats) -> String {
    let account = regex!(r#"'[^'\n]*'@'[^'\n]*'"#);
    let text = replace_counted(text, account, &mut stats.usernames, |c| {
        (!c[0].contains('<')).then(|| "'<USER>'@'<HOST>'".into())
    });
    let named = regex!(concat!(
        r"(?i)\b(?:for user|as user|username|user name|login failed for)[ \t]+",
        r#"(?P<v>'[^'\n]+'|"[^"\n]+")"#,
    ));
    let text = replace_value(&text, named, &mut stats.usernames, "<USER>", |_, _| false);
    let local_mail = regex!(r"[\w.%+\-]+@localhost\b");
    let text = replace_counted(&text, local_mail, &mut stats.emails, |_| {
        Some("<EMAIL>".into())
    });

    let count = &mut stats.personal;
    let national = regex!(r"\b\d{3}-\d{2}-\d{4}\b");
    let text = replace_counted(&text, national, count, |_| Some(PII.into()));
    let card = regex!(r"\b\d(?:[ \-]?\d){12,18}\b");
    let text = replace_counted(&text, card, count, |c| luhn(&c[0]).then(|| PII.into()));
    let phone = regex!(concat!(
        r"\+\d{1,3}(?:[ .\-]?\(?\d{2,4}\)?){2,5}",
        r"|(?:\(\d{3}\)[ .\-]?|\b\d{3}[.\- ])\d{3}[.\- ]\d{4}\b",
    ));
    let text = replace_counted(&text, phone, count, |_| Some(PII.into()));
    let street = regex!(concat!(
        r"\b\d{1,5}[ \t]+(?:[A-Z][\w']*[ \t]+){1,3}",
        r"(?:Street|St|Road|Rd|Avenue|Ave|Boulevard|Blvd|Lane|Drive|Court)\b",
    ));
    let text = replace_counted(&text, street, count, |_| Some(PII.into()));
    // `KeyError: 'choices'` names a field; `KeyError: 'jane.doe-x1'` is a record.
    let key = regex!(r#"\bKeyError:[ \t]*(?P<v>'[^'\n]*'|"[^"\n]*")"#);
    let text = replace_value(&text, key, count, PII, |_, value| {
        value.len() <= 40 && value.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
    });
    // `'"Acme Corp"'` is a literal type: the user's own string.
    let literal = regex!(r#"'"(?P<v>[^"'\n]+)"'"#);
    replace_value(&text, literal, count, PII, |_, value| {
        value.len() <= 60
            && value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"@._/-".contains(&b))
    })
}

/// The check digit every payment card number satisfies.
fn luhn(candidate: &str) -> bool {
    let digits: Vec<u32> = candidate.chars().filter_map(|c| c.to_digit(10)).collect();
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| match (i % 2, d * 2) {
            (0, _) => d,
            (_, double) if double > 9 => double - 9,
            (_, double) => double,
        })
        .sum();
    // All zeros passes the sum and is nobody's card.
    sum > 0 && matches!(sum % 10, 0)
}
