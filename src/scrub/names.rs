//! Reads a field name word by word to tell what its value is. The last word is
//! the noun: `MAX_TOKENS` is a number, `secretName` a reference, and only
//! `db_password` a password.

use std::sync::LazyLock;

use regex::Regex;

/// How sure a name makes us that its value is a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Holds {
    /// Whatever the value is, unless it plainly is not one.
    Credential,
    /// Only if the value looks like one as well.
    Perhaps,
    Nothing,
}

/// Say where, which or for what, after the word that matters.
const QUALIFIERS: &[&str] = &[
    "again",
    "base",
    "base64",
    "b64",
    "confirm",
    "confirmation",
    "confirmed",
    "current",
    "default",
    "dev",
    "live",
    "new",
    "old",
    "plain",
    "prod",
    "production",
    "raw",
    "repeat",
    "repeated",
    "sandbox",
    "staging",
    "string",
    "test",
    "text",
    "value",
    "verify",
];
/// The value describes a credential or says where it is.
const ABOUT: &[&str] = &[
    "algorithm",
    "arn",
    "checksum",
    "count",
    "digest",
    "enabled",
    "endpoint",
    "env",
    "expiration",
    "expires",
    "expiry",
    "field",
    "fingerprint",
    "file",
    "filename",
    "format",
    "hash",
    "hashes",
    "hint",
    "id",
    "index",
    "key_id",
    "kind",
    "length",
    "limit",
    "manager",
    "name",
    "param",
    "parameter",
    "path",
    "policy",
    "ref",
    "reference",
    "regex",
    "rotation",
    "selector",
    "size",
    "setting",
    "settings",
    "status",
    "strength",
    "type",
    "uri",
    "url",
    "version",
];
/// Before the noun: something counted, or a setting.
const NOT_A_VALUE: &[&str] = &[
    "allow",
    "from",
    "cache",
    "cached",
    "completion",
    "count",
    "disable",
    "enable",
    "eos",
    "foreign",
    "has",
    "input",
    "is",
    "max",
    "min",
    "next",
    "no",
    "num",
    "output",
    "pad",
    "page",
    "partition",
    "primary",
    "prompt",
    "public",
    "publishable",
    "reasoning",
    "require",
    "requires",
    "skip",
    "sort",
    "special",
    "stop",
    "total",
    "use",
];
const PASSWORDS: &[&str] = &[
    "bindpw",
    "pass",
    "passcode",
    "passphrase",
    "passwd",
    "password",
    "passwort",
    "psk",
    "psw",
    "pw",
    "pwd",
    "requirepass",
    "rootpw",
    "nonce",
    "otp",
    "verifier",
];
/// A `key` of these opens something. Any other may be a key in a map.
const KEYS: &[&str] = &[
    "access",
    "account",
    "admin",
    "api",
    "app",
    "auth",
    "client",
    "decryption",
    "encryption",
    "hmac",
    "jwt",
    "license",
    "master",
    "private",
    "secret",
    "service",
    "shared",
    "signing",
    "ssh",
    "storage",
    "subscription",
];
/// The same, written as one word.
const ONE_WORD: &[&str] = &[
    "accesskey",
    "accesstoken",
    "accountkey",
    "apikey",
    "apisecret",
    "apitoken",
    "appsecret",
    "authkey",
    "authtoken",
    "clientsecret",
    "encryptionkey",
    "jwtsecret",
    "masterkey",
    "privatekey",
    "refreshtoken",
    "secretkey",
    "sessiontoken",
    "sharedaccesskey",
    "signingkey",
];

pub(super) fn holds(name: &str) -> Holds {
    let words = words(name);
    let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
    while let Some(last) = words.last() {
        let counter = last.bytes().all(|b| b.is_ascii_digit());
        if words.len() > 1 && (counter || QUALIFIERS.contains(last)) {
            words.pop();
        } else {
            break;
        }
    }
    let Some((last, before)) = words.split_last() else {
        return Holds::Nothing;
    };
    let last = last.trim_end_matches(|c: char| c.is_ascii_digit());
    // `accessKeyId` and `password_file`.
    if ABOUT.contains(&last) || before.iter().any(|w| NOT_A_VALUE.contains(w)) {
        return Holds::Nothing;
    }
    let one = match last.strip_suffix('s') {
        Some(one) if !one.ends_with('s') => one,
        _ => last,
    };
    let previous = before.last().copied().unwrap_or("");
    if PASSWORDS.contains(&one)
        || PASSWORDS.contains(&last)
        || ONE_WORD.contains(&one)
        || one.ends_with("password")
        || one == "secret"
        || (one == "key" && KEYS.contains(&previous))
        || (one == "token" && !before.is_empty())
    {
        Holds::Credential
    } else {
        // `token`, `auth`, `session`, and names with the noun further ahead.
        Holds::Perhaps
    }
}

/// `dbPassword`, `DB_PASSWORD` and `db-password` are two words each.
fn words(name: &str) -> Vec<String> {
    let bytes = name.as_bytes();
    let mut words = vec![String::new()];
    for (i, &b) in bytes.iter().enumerate() {
        if !b.is_ascii_alphanumeric() {
            words.push(String::new());
            continue;
        }
        let after_lower = i > 0 && !bytes[i - 1].is_ascii_uppercase();
        let before_lower = bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase);
        if b.is_ascii_uppercase() && (after_lower || before_lower) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.push(char::from(b.to_ascii_lowercase()));
        }
    }
    words.retain(|w| !w.is_empty());
    words
}

/// A value that stands for a credential kept elsewhere, or for none at all.
pub(super) fn is_stand_in(value: &str) -> bool {
    // `Password Reset Request for {name}`: a template, filled in later,
    // rather than a JSON object such as `{\"user\":\"…\"}`.
    static TEMPLATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{[A-Za-z_][A-Za-z0-9_]*\}").expect("template regex"));
    if TEMPLATE.is_match(value) {
        return true;
    }
    static SHAPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            // Filled in by a shell, a template or a format string.
            r"^(?:\$\{[^}]*\}|\$\([^)]*\)|\$[A-Z_][A-Z0-9_]*|\{\{.*\}\}|%\(\w+\)s|%[A-Z_]+%|%[sdvq])$",
            // Already masked.
            r"|^(?:[*•.]+|[xX]{3,})$",
            // An address or an object that a program printed.
            r"|^0[xX][0-9a-fA-F]+$|^[A-Za-z_][\w.$]*[{(]",
        ))
        .expect("stand-in regex")
    });
    const WORDS: &[&str] = &[
        "denied",
        "disabled",
        "empty",
        "enabled",
        "example",
        "expired",
        "failed",
        "false",
        "hidden",
        "ignored",
        "invalid",
        "masked",
        "missing",
        "nil",
        "omitted",
        "optional",
        "placeholder",
        "redacted",
        "rejected",
        "required",
        "revoked",
        "sanitized",
        "scrubbed",
        "true",
        "unknown",
        "unset",
    ];
    SHAPE.is_match(value) || WORDS.iter().any(|w| value.eq_ignore_ascii_case(w))
}

/// Whether at least half of `text` is words, as in an identifier. Random text
/// has few runs of letters in one case. In a single case every letter is part of
/// a run, so there it is the digits that tell.
pub(super) fn reads_as_words(text: &str) -> bool {
    static WORD: LazyLock<Regex> = LazyLock::new(|| {
        // Three capitals in a row are common in random text, so short acronyms
        // are listed.
        Regex::new(concat!(
            r"API|CPU|EXT|GPU|HTTP|JSON|RSA|SHA|SSH|SSL|SUN|TLS|URL|UTF|XML",
            r"|[A-Za-z][a-z]{2,}|[A-Z]{4,}",
        ))
        .expect("word regex")
    });
    // `job_1445144423722_0020`: a long number at the end of a part counts or
    // dates something.
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[0-9]{4,}(?:[_\-]|$)|[_\-]").expect("number regex"));
    let text = &*NUMBER.replace_all(text, "");
    let has = |class: fn(&u8) -> bool| text.as_bytes().iter().any(class);
    if !(has(u8::is_ascii_lowercase) && has(u8::is_ascii_uppercase)) {
        return text.bytes().filter(u8::is_ascii_digit).count() < 3;
    }
    let (mut lower, mut all) = (0, 0);
    for word in WORD.find_iter(text) {
        all += word.len();
        if word.as_str().ends_with(|c: char| c.is_ascii_lowercase()) {
            lower += word.len();
        }
    }
    // Capitals alone prove little: a key can hold a long run of them.
    all * 2 >= text.len() && lower * 3 >= text.len()
}

/// A value that names something in code rather than holding a secret:
/// `GH_ENTERPRISE_TOKEN`, `httpsOptions.passphrase`, `fscrypt:`.
pub(super) fn is_reference(value: &str) -> bool {
    if value.is_empty() || value.len() > 72 || value.contains(|c: char| c.is_whitespace()) {
        return false;
    }
    if !reads_as_words(value) {
        return false;
    }
    let has_digit = value.bytes().any(|b| b.is_ascii_digit());
    let has_lower = value.bytes().any(|b| b.is_ascii_lowercase());
    // `fscrypt:` is a label.
    if value.ends_with(':') && !has_digit {
        return true;
    }
    // `GH_ENTERPRISE_TOKEN`: words in capitals separated by underscores.
    if !has_lower && value.contains('_') {
        return true;
    }
    if has_digit {
        return false;
    }
    // `httpsOptions.passphrase`, `req.body.token`: a dotted code path.
    let first = value.chars().next().unwrap_or(' ');
    value.contains('.') && !first.is_ascii_digit()
}
