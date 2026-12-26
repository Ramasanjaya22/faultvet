//! The trust boundary: deterministic scrubbing of local paths, identities,
//! addresses and credentials. Nothing reaches a query or the output without
//! passing through here.
//!
//! The bias is to over-scrub. A lost word costs a little search quality; a
//! leaked path or key cannot be taken back.

use std::collections::{BTreeSet, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use regex::{Captures, Regex};
use serde::Serialize;

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| re($pattern));
        &*RE
    }};
}

mod issued;
mod names;
mod paths;

use crate::distill::version;
use names::Holds;

pub const LOCAL_PATH: &str = "<LOCAL_PATH>";
pub const SECRET: &str = "<SECRET>";

/// How many replacements of each kind were made.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ScrubStats {
    pub local_paths: usize,
    pub secrets: usize,
    pub ip_addresses: usize,
    pub internal_hosts: usize,
    pub hex_addresses: usize,
    pub emails: usize,
    pub usernames: usize,
    /// The project's own folder name.
    pub project_names: usize,
    /// Phone, card and ID numbers, addresses, data keys and string literals.
    pub personal: usize,
    pub uuids: usize,
    pub timestamps: usize,
    pub pids: usize,
    /// Tokens caught by the scoped Shannon entropy gate.
    pub high_entropy: usize,
}

impl ScrubStats {
    /// Every replacement of any kind.
    pub fn total(&self) -> usize {
        self.local_paths + self.secrets_and_addresses() + self.uuids + self.timestamps + self.pids
    }

    /// Everything that is neither a path nor a run identifier.
    pub fn secrets_and_addresses(&self) -> usize {
        self.secrets
            + self.high_entropy
            + self.ip_addresses
            + self.internal_hosts
            + self.hex_addresses
            + self.emails
            + self.usernames
            + self.project_names
            + self.personal
    }
}

/// Account names too common to redact as bare words.
const GENERIC_NAMES: &[&str] = &[
    "admin",
    "administrator",
    "app",
    "apps",
    "build",
    "builder",
    "bun",
    "ci",
    "code",
    "data",
    "debian",
    "default",
    "dev",
    "developer",
    "docker",
    "git",
    "guest",
    "home",
    "jenkins",
    "localhost",
    "name",
    "next",
    "node",
    "npm",
    "nobody",
    "public",
    "python",
    "react",
    "root",
    "runner",
    "shared",
    "test",
    "ubuntu",
    "user",
    "username",
    "users",
    "vagrant",
    "vite",
    "web",
    "work",
    "www",
];

/// Holds what is known about this machine so it can be removed literally.
#[derive(Debug, Clone, Default)]
pub struct Scrubber {
    roots: Vec<String>,
    names: BTreeSet<String>,
    /// Project directories, read to tell its own packages from dependencies.
    projects: Vec<PathBuf>,
    /// Their folder names, which say what the user is working on.
    folders: BTreeSet<String>,
}

impl Scrubber {
    pub fn new() -> Self {
        Self::default()
    }

    /// Learns the home directory, account and host name. None of it is sent.
    pub fn from_env() -> Self {
        let mut scrubber = Self::new();
        for var in ["HOME", "USERPROFILE"] {
            if let Ok(value) = std::env::var(var) {
                scrubber.add_root(&value);
            }
        }
        for var in ["USER", "USERNAME", "LOGNAME", "HOSTNAME", "COMPUTERNAME"] {
            if let Ok(value) = std::env::var(var) {
                scrubber.add_name(&value);
            }
        }
        if let Ok(value) = std::fs::read_to_string("/etc/hostname") {
            scrubber.add_name(value.trim());
        }
        scrubber
    }

    /// Treats the workspace root as a local path prefix, spaces and all.
    pub fn with_cwd(mut self, cwd: &Path) -> Self {
        self.projects.push(cwd.to_path_buf());
        let real = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        if let Some(folder) = real.file_name().and_then(|n| n.to_str()) {
            if folder.len() >= 4
                && !is_generic(folder)
                && !is_common_folder(folder)
                && !version::is_dependency(cwd, folder)
            {
                self.folders.insert(folder.to_string());
            }
        }
        if let Some(cwd) = cwd.to_str() {
            self.add_root(cwd);
        }
        if let Ok(real) = cwd.canonicalize() {
            if let Some(real) = real.to_str() {
                self.add_root(real.trim_start_matches(r"\\?\"));
            }
        }
        self
    }

    pub fn add_root(&mut self, root: &str) {
        let root = root.trim_end_matches(['/', '\\']);
        let absolute = root.starts_with('/') || root.get(1..2) == Some(":");
        if absolute && root.len() > 3 && !self.roots.iter().any(|r| r == root) {
            self.roots.push(root.to_string());
            // Longest first, so a nested root wins over its parent.
            self.roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
        }
    }

    pub fn add_name(&mut self, name: &str) {
        let name = name.trim();
        if name.chars().count() >= 3 && !is_generic(name) {
            self.names.insert(name.to_string());
        }
    }

    pub fn scrub(&self, input: &str) -> (String, ScrubStats) {
        let mut stats = ScrubStats::default();
        // JSON writes `/` as `\/`, which would hide a path from every rule below.
        let input = &input.replace(r"\/", "/");
        let mut names = self.names.clone();
        // Containers run a service under its own name: in `/home/airflow/` next
        // to `site-packages/airflow/` it is the package, not a person.
        let installed: HashSet<&str> = regex!(r"(?:-packages|node_modules)/([\w.\-]+)/")
            .captures_iter(input)
            .filter_map(|c| c.get(1))
            .map(|name| name.as_str())
            .collect();
        paths::collect_user_names(input, &mut |name| {
            if name.chars().count() >= 3 && !is_generic(name) && !installed.contains(name) {
                names.insert(name.to_string());
            }
        });

        // Public keys are not secrets, and the base64 or hex in them looks random.
        let (text, public) = protect_public_keys(input);
        let text = private_keys(&text, &mut stats);
        let text = url_secrets(&text, &mut stats);
        let text = token_shapes(&text, &mut stats);
        let text = private_urls(&text, &mut stats);
        let text = self.mark_roots(&text);
        let is_local = |name: &str| {
            self.projects
                .iter()
                .any(|dir| version::is_local_name(dir, name))
        };
        let text = paths::scrub_paths(&text, &mut stats, &is_local);
        // Attribute scoped key/value entropy before broader credential rules.
        let text = entropy_gate(&text, &mut stats);
        let text = assignments(&text, &mut stats);
        let text = context::credentials(&text, &mut stats);
        let text = identities(&text, &mut stats);
        let text = run_identifiers(&text, &mut stats);
        let text = context::personal(&text, &mut stats);
        let text = context::remotes(&text, &mut stats);
        let text = network(&text, &mut stats);
        let text = opaque_blobs(&text, &mut stats);
        let text = context::bare_tokens(&text, &mut stats);
        let text = redact_names(&text, &names, "<USER>", &mut stats.usernames);
        let text = redact_names(&text, &self.folders, "<PROJECT>", &mut stats.project_names);
        let text = paths::sweep(&text, &mut stats);
        (restore_public_keys(&text, &public), stats)
    }

    /// Swaps each known root for a short one without spaces, keeping the path
    /// shape so the path scanner treats the remainder normally.
    fn mark_roots(&self, input: &str) -> String {
        let mut text = input.to_string();
        for root in &self.roots {
            let windows = root.get(1..2) == Some(":");
            let marker = if windows { r"C:\fvroot" } else { "/fvroot" };
            let forward = root.replace('\\', "/");
            let mut variants = vec![
                root.clone(),
                root.replace('\\', r"\\"),
                root.replace(' ', "%20"),
                forward.replace(' ', "%20"),
                forward,
            ];
            variants.dedup();
            for variant in variants {
                if text.contains(&variant) {
                    text = text.replace(&variant, marker);
                }
            }
        }
        text
    }
}

/// Scrubs with everything known about this machine and the current directory.
pub fn scrub(input: &str) -> (String, ScrubStats) {
    let mut scrubber = Scrubber::from_env();
    if let Ok(current) = std::env::current_dir() {
        scrubber = scrubber.with_cwd(&current);
    }
    scrubber.scrub(input)
}

fn is_generic(name: &str) -> bool {
    GENERIC_NAMES.iter().any(|g| g.eq_ignore_ascii_case(name))
}

/// Folder names that say nothing about the project in them.
fn is_common_folder(name: &str) -> bool {
    [
        "api",
        "apps",
        "backend",
        "client",
        "core",
        "demo",
        "docs",
        "example",
        "examples",
        "frontend",
        "libs",
        "main",
        "monorepo",
        "packages",
        "playground",
        "project",
        "projects",
        "repo",
        "repos",
        "sandbox",
        "scripts",
        "server",
        "service",
        "services",
        "site",
        "starter",
        "temp",
        "template",
        "tests",
        "tools",
        "worker",
        "workspace",
    ]
    .iter()
    .any(|common| name.eq_ignore_ascii_case(common))
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("scrub regex")
}

mod context;

/// Replaces every match and counts it; `f` returns `None` to leave a match alone.
fn replace_counted(
    text: &str,
    regex: &Regex,
    count: &mut usize,
    mut f: impl FnMut(&Captures<'_>) -> Option<String>,
) -> String {
    regex
        .replace_all(text, |caps: &Captures<'_>| match f(caps) {
            Some(replacement) => {
                *count += 1;
                replacement
            }
            None => caps[0].to_string(),
        })
        .into_owned()
}

/// Swaps public key material for placeholders that no rule matches. It is
/// put back as it was: a public key is no secret, and what looks random in it
/// is what a search needs to find.
fn protect_public_keys(text: &str) -> (String, Vec<String>) {
    let pem = regex!(concat!(
        r"(?s)-----BEGIN [A-Z0-9 ]*(?:PUBLIC KEY|CERTIFICATE(?: REQUEST)?)-----",
        r".*?(?:-----END [A-Z0-9 ]*(?:PUBLIC KEY|CERTIFICATE(?: REQUEST)?)-----|\z)",
    ));
    let openssh = regex!(concat!(
        r"(?:ssh-(?:rsa|ed25519|dss)|ecdsa-sha2-nistp(?:256|384|521)|sk-ssh-ed25519@openssh\.com)",
        r"[ \t]+AAAA[A-Za-z0-9+/=]{16,}",
    ));
    let named = regex!(concat!(
        r#"(?i)(["']?[\w.\-]*(?:public|publishable)[\w.\-]*key["']?[ \t]*[:=][ \t]*["']?)"#,
        r#"([A-Za-z0-9+/=_.\-]{20,})"#,
    ));
    let mut saved: Vec<String> = Vec::new();
    let mut swap = |m: &str| {
        let mark = format!("\u{e000}{}\u{e001}", saved.len());
        saved.push(m.to_string());
        mark
    };
    let out = pem.replace_all(text, |c: &Captures| swap(&c[0]));
    let out = openssh.replace_all(&out, |c: &Captures| swap(&c[0]));
    // A field that says it holds a public key holds one, whatever its shape.
    let out = named.replace_all(&out, |c: &Captures| format!("{}{}", &c[1], swap(&c[2])));
    (out.into_owned(), saved)
}

fn restore_public_keys(text: &str, saved: &[String]) -> String {
    let mark = regex!(r"\x{e000}(\d+)\x{e001}");
    mark.replace_all(text, |c: &Captures| {
        c[1].parse::<usize>()
            .ok()
            .and_then(|i| saved.get(i))
            .cloned()
            .unwrap_or_else(|| c[0].to_string())
    })
    .into_owned()
}

fn private_keys(text: &str, stats: &mut ScrubStats) -> String {
    let block = regex!(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)"
    );
    replace_counted(text, block, &mut stats.secrets, |_| Some(SECRET.into()))
}

/// Credential headers and `user:password@` in URLs.
fn url_secrets(text: &str, stats: &mut ScrubStats) -> String {
    let header = regex!(
        r#"(?i)\b(authorization|x-api-key|x-auth-token|set-cookie|cookie)(["']?[ \t]*[:=][ \t]*)([^\n]+)"#
    );
    let text = replace_counted(text, header, &mut stats.secrets, |c| {
        let name = c[1].to_ascii_lowercase();
        let hidden = if name == "cookie" || name == "set-cookie" {
            hide_cookie(&c[3])
        } else {
            hide_header(&c[3])
        };
        hidden.map(|value| format!("{}{}{value}", &c[1], &c[2]))
    });
    let basic_auth = regex!(r#"(?i)\b([a-z][a-z0-9+.\-]*://)([^\s/"'`<>]+)@"#);
    replace_counted(&text, basic_auth, &mut stats.secrets, |c| {
        (&c[2] != SECRET).then(|| format!("{}{SECRET}@", &c[1]))
    })
}

/// Hides the value of each `name=value` pair of a cookie header, and leaves
/// the attributes a browser or server sets.
fn hide_cookie(value: &str) -> Option<String> {
    const ATTRIBUTES: &[&str] = &[
        "path",
        "domain",
        "expires",
        "max-age",
        "samesite",
        "secure",
        "httponly",
        "priority",
        "partitioned",
        "comment",
        "version",
    ];
    let mut out = String::with_capacity(value.len());
    let mut changed = false;
    for (i, part) in value.split(';').enumerate() {
        if i > 0 {
            out.push(';');
        }
        let Some((name, rest)) = part.split_once('=') else {
            out.push_str(part);
            continue;
        };
        let end = rest.find([' ', '\t']).unwrap_or(rest.len());
        let core = rest[..end].trim_matches(['"', '\'']);
        let lower_words = core
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_');
        let template = core.contains(['%', '{', '$']);
        let attribute = ATTRIBUTES
            .iter()
            .any(|a| a.eq_ignore_ascii_case(name.trim()));
        if core.len() >= 2 && !lower_words && !template && !attribute && !core.contains(SECRET) {
            out.push_str(name);
            out.push('=');
            out.push_str(SECRET);
            out.push_str(&rest[end..]);
            changed = true;
        } else {
            out.push_str(part);
        }
    }
    changed.then_some(out)
}

/// Hides the credential in a header value. A scheme word such as `Basic` stays,
/// and so does a value that is plainly a message, a template or words.
fn hide_header(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if matches!(bytes.first(), Some(b'"' | b'\'')) {
        let quote = bytes[0];
        let mut i = 1;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
            } else if bytes[i] == quote {
                break;
            } else {
                i += 1;
            }
        }
        if i < bytes.len() {
            let inner = hide_auth(&value[1..i])?;
            return Some(format!("{quote}{inner}{quote}{}", &value[i + 1..]));
        }
    }
    hide_auth(value)
}

fn hide_auth(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let delimiter = |b: u8| b.is_ascii_whitespace() || matches!(b, b',' | b';' | b'}' | b']');
    let end_of = |from: usize| {
        bytes[from..]
            .iter()
            .position(|b| delimiter(*b))
            .map_or(bytes.len(), |i| from + i)
    };
    let scheme_end = end_of(0);
    let scheme = &value[..scheme_end];
    let known = [
        "basic",
        "bearer",
        "token",
        "apikey",
        "api-key",
        "negotiate",
        "digest",
        "oauth",
        "ntlm",
        "ssws",
        "aws4-hmac-sha256",
    ]
    .iter()
    .any(|s| scheme.eq_ignore_ascii_case(s));
    let (start, end) = if known {
        let start = scheme_end
            + bytes[scheme_end..]
                .iter()
                .take_while(|b| **b == b' ' || **b == b'\t')
                .count();
        if start >= bytes.len() {
            return None;
        }
        let end = match bytes[start] {
            b'"' | b'\'' => {
                let quote = bytes[start];
                let mut i = start + 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i.min(bytes.len())
            }
            _ => end_of(start),
        };
        (start, end)
    } else {
        (0, scheme_end)
    };
    let credential = &value[start..end];
    let hidden = if credential.contains('=') && !known {
        let (name, rest) = credential.split_once('=')?;
        (!rest.is_empty() && hideable_auth_value(rest)).then(|| format!("{name}={SECRET}"))
    } else {
        hideable_auth_value(credential).then(|| SECRET.to_string())
    }?;
    Some(format!("{}{}{}", &value[..start], hidden, &value[end..]))
}

/// A value that is more likely a credential than a word: long enough, with a
/// digit or a capital, and no template in it.
fn hideable_auth_value(value: &str) -> bool {
    let lower_words = value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || matches!(b, b'-' | b'_'));
    let template =
        value.contains('%') || value.contains('{') || value.contains('$') || value.contains('(');
    !template
        && !lower_words
        && value.len() >= 6
        && value
            .bytes()
            .any(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
}

/// Credentials recognisable by their shape, wherever they appear.
fn token_shapes(text: &str, stats: &mut ScrubStats) -> String {
    let text = &issued::keys(text, &mut stats.secrets);
    let shaped = regex!(concat!(
        r"\bsk-[A-Za-z0-9_\-]{6,}",
        r"|\bgh[pousr]_[A-Za-z0-9]{10,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{10,}",
        r"|\b(?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{12,}",
        r"|\bxox[abeoprs]-[A-Za-z0-9\-]{8,}",
        r"|\bhf_[A-Za-z0-9]{30,}",
        // Telegram: `<bot id>:<key>`, and `/bot<bot id>:<key>/` in its URLs.
        r"|(?:\b|bot)\d{8,10}:[A-Za-z0-9_\-]{35}",
        // A webhook address is itself the credential.
        r"|(?:https?://)?\bhooks\.slack\.com/[A-Za-z0-9_/\-]+",
        r"|(?:https?://)?\bdiscord(?:app)?\.com/api/(?:v\d+/)?webhooks/[A-Za-z0-9_/\-]+",
        r"|https?://[\w.\-]+\.webhook\.office\.com/[\w@/\-]+",
        r"|https?://hooks\.zapier\.com/hooks/[\w/]+",
        r"|https?://[\w.\-]+\.tines\.com/webhook/[\w/]+",
        r"|\bpi_[A-Za-z0-9]{20,}_secret_[A-Za-z0-9]{20,}",
        r"|\bpat\.[A-Za-z0-9_\-]{22}\.[0-9a-f]{24}\.[A-Za-z0-9]{20}",
        r"|\b[0-9a-f]{32}-us\d{1,2}\b",
        // Asana, Airtable, Mapbox, Discord bots and password hashes.
        r"|\b[0-2]/1\d{13,}:[0-9a-fA-F]{32}",
        r"|\bpat[A-Za-z0-9]{14,}\.[0-9a-fA-F]{64}",
        r"|\b[sp]k\.eyJ[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{20,}",
        r"|\b[MNO][A-Za-z0-9_\-]{23,27}\.[A-Za-z0-9_\-]{6,7}\.[A-Za-z0-9_\-]{27,}",
        r"|\$2[abxy]\$\d\d\$[./A-Za-z0-9]{53}",
        r"|\$[156y]\$(?:rounds=\d+\$)?[./A-Za-z0-9]{1,16}\$[./A-Za-z0-9$]{22,}",
        // SendGrid. The minimum length is ASCII: `\w{16,}` is slow to compile.
        r"|\bSG\.[A-Za-z0-9_\-]{16,}[\w\-]*\.[A-Za-z0-9_\-]{16,}[\w\-]*",
        r"|\bSG\.[A-Za-z0-9_=.\-]{40,}",
        // Terraform Cloud, Azure AD, Facebook app, Hugging Face org, OpenShift.
        r"|\b[A-Za-z0-9]{10,}\.atlasv1\.[A-Za-z0-9_=\-]{40,}",
        r"|\b[A-Za-z0-9_~.]{3}[0-9]Q~[A-Za-z0-9_~.\-]{25,}",
        r"|\b\d{15,16}\|[A-Za-z0-9_\-]{27,}",
        r"|\beyJ[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]*",
        r"|\bey[A-Za-z0-9]{17,}\.ey[A-Za-z0-9/_\-]{17,}(?:\.[A-Za-z0-9/_\-]*)?",
    ));
    let text = replace_counted(text, shaped, &mut stats.secrets, |_| Some(SECRET.into()));
    // Azure and similar. Base64 has slashes, so this must precede the path rules.
    let labelled = regex!(concat!(
        r#"(?i)((?:account|shared|storage|access)[_\-]?key(?:\\?["'])?[ \t]*[:=][ \t]*(?:\\?["'])?)"#,
        r"[A-Za-z0-9+/]{20,}={0,2}",
    ));
    let text = replace_counted(&text, labelled, &mut stats.secrets, |c| {
        Some(format!("{}{SECRET}", &c[1]))
    });
    let text = aws_secret_keys(&text, stats);
    // `exa_provider` is an identifier; a key has a digit or is long.
    let exa = regex!(r"\bexa_[A-Za-z0-9_\-]{6,}");
    let text = replace_counted(&text, exa, &mut stats.secrets, |c| {
        let body = &c[0][4..];
        (body.len() >= 20 || body.bytes().any(|b| b.is_ascii_digit())).then(|| SECRET.into())
    });
    let bearer = regex!(r"(?i)\b(bearer)[ \t]+[A-Za-z0-9._~+/=\-]{6,}");
    let text = replace_counted(&text, bearer, &mut stats.secrets, |c| {
        Some(format!("{} {SECRET}", &c[1]))
    });
    let basic = regex!(r"\b(Basic)[ \t]+[A-Za-z0-9+/]{12,}={0,2}");
    replace_counted(&text, basic, &mut stats.secrets, |c| {
        Some(format!("{} {SECRET}", &c[1]))
    })
}

/// How often neighbouring characters change between upper case, lower case,
/// digits and the rest. Words and paths come in runs; random text does not.
fn class_switches(text: &str) -> usize {
    let class = |b: u8| match b {
        b'A'..=b'Z' => 0,
        b'a'..=b'z' => 1,
        b'0'..=b'9' => 2,
        _ => 3,
    };
    text.as_bytes()
        .windows(2)
        .filter(|pair| class(pair[0]) != class(pair[1]))
        .count()
}

/// A mangled C++ name, as in `undefined symbol: _ZN3c10...`. It looks random, but
/// it is public and often the only searchable part of a binary mismatch.
fn is_mangled_symbol(token: &str) -> bool {
    regex!(r"^_Z(?:T[VTIS]|GV)?(?:N[rVKRO]*(?:St|S[a-z0-9]_)?)?\d{1,3}[A-Za-z_]\w*$")
        .is_match(token)
}

/// An AWS secret access key without a label: exactly 40 base64 characters that
/// do not read like a path.
fn aws_secret_keys(text: &str, stats: &mut ScrubStats) -> String {
    let run = regex!(r"[A-Za-z0-9/+]{40,}");
    replace_counted(text, run, &mut stats.secrets, |c| {
        (c[0].len() == 40 && class_switches(&c[0]) >= 16).then(|| SECRET.into())
    })
}

/// Git remotes and URLs that point inside a private network.
fn private_urls(text: &str, stats: &mut ScrubStats) -> String {
    // `url_secrets` has already replaced any `user@`.
    let vcs = regex!(
        r#"(?i)\b(?:git\+[a-z]+|ssh|git|sftp|ftps?|smb|scp|rsync|nfs)://(?:<SECRET>@)?[^\s"'`<>)\]]+"#
    );
    let text = replace_counted(text, vcs, &mut stats.internal_hosts, |_| {
        Some("<PRIVATE_REPO>".into())
    });
    let scp = regex!(r"\b[\w.\-]+@[\w.\-]+\.[A-Za-z]{2,}:[\w.~\-]+(?:/[\w.~\-]+)+");
    let text = replace_counted(&text, scp, &mut stats.internal_hosts, |_| {
        Some("<PRIVATE_REPO>".into())
    });
    let url = regex!(
        r#"(?i)\b([a-z][a-z0-9+.\-]*)://((?:<SECRET>@)?)(\[[0-9a-f:.%]+\]|[^\s/:?#"'`<>()\[\]]+)((?::\d{1,5})?)([^\s"'`<>)\]]*)"#
    );
    replace_counted(&text, url, &mut stats.internal_hosts, |c| {
        let scheme = c[1].to_ascii_lowercase();
        if matches!(
            scheme.as_str(),
            "file"
                | "webpack"
                | "webpack-internal"
                | "turbopack"
                | "vscode"
                | "vscode-remote"
                | "rsc"
        ) {
            return None;
        }
        let database = matches!(
            scheme.as_str(),
            "postgres"
                | "postgresql"
                | "mysql"
                | "mongodb"
                | "mongodb+srv"
                | "redis"
                | "rediss"
                | "amqp"
                | "amqps"
        );
        let host = c[3].trim_matches(['[', ']']).to_ascii_lowercase();
        (database || is_private_host(&host))
            .then(|| format!("{}://{}<PRIVATE_HOST>{}", &c[1], &c[2], &c[4]))
    })
}

fn is_private_host(host: &str) -> bool {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        return ip.is_private()
            || ip.is_loopback()
            || ip.is_link_local()
            || ip.is_unspecified()
            || (a == 100 && (64..128).contains(&b));
    }
    if let Ok(ip) = host.split('%').next().unwrap_or("").parse::<Ipv6Addr>() {
        return is_private_v6(&ip);
    }
    // A single label (`db`, `redis`) only resolves on a private network.
    !host.starts_with('<')
        && (!host.contains('.')
            || [
                ".local",
                ".internal",
                ".corp",
                ".lan",
                ".intranet",
                ".localdomain",
                ".home.arpa",
            ]
            .iter()
            .any(|suffix| host.ends_with(suffix)))
}

fn is_private_v6(ip: &Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
        || ip.to_ipv4_mapped().is_some()
}

/// Replaces the secret-looking string literals inside a call expression.
fn call_literals(call: &str, key: &str) -> Option<String> {
    static CALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^([A-Za-z_][A-Za-z0-9_:.>\-]*)[ \t]*\("#).expect("call"));
    let name = CALL.captures(call)?.get(1)?.as_str().to_ascii_lowercase();
    // `loadFormat`, `packSSH2`, `Parameter(...)`, `dict(...)`: helpers, not
    // constructors of a credential.
    if [
        "format", "pack", "param", "dict", "decode", "encode", "parse", "hash", "digest", "serial",
        "load",
    ]
    .iter()
    .any(|word| name.contains(word))
    {
        return None;
    }
    let literal = regex!(r#""(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'"#);
    let key_name = key.trim_matches(['"', '\'', '`', '_']);
    let replaced = literal.replace_all(call, |l: &Captures| {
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
        );
        let constant = !bare.is_empty()
            && bare.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
            && bare.len() >= 4;
        let template = bare.contains(['{', '}', '%', '\\', '$', ' ', '\t']);
        if bare.is_empty()
            || is_placeholder(bare)
            || is_type_word(bare)
            || encoding
            || constant
            || template
            || lower.contains("password")
            || bare.eq_ignore_ascii_case(key_name)
            || names::is_stand_in(bare)
            || names::is_reference(bare)
        {
            return raw.to_string();
        }
        format!("{}{SECRET}{}", &raw[..1], &raw[raw.len() - 1..])
    });
    (replaced != call).then(|| replaced.into_owned())
}

/// `password=...`, `FOO_SECRET=...`, `"apiKey": "..."` and `--token ...`.
fn assignments(text: &str, stats: &mut ScrubStats) -> String {
    let pair = regex!(concat!(
        r"(?i)(?P<key>[A-Za-z0-9_.\-]*",
        r"(?:password|passwd|passphrase|pass|pwd|secret|token|nonce|verifier|otp|api[_\-]?key|access[_\-]?key|private[_\-]?key",
        r"|credential|auth|cookie|session|dsn|salt|_key|_pass|[_.\-]pw|psw|psk)",
        r"[A-Za-z0-9_.\-]*)",
        r#"(?P<sep>(?:\\?["'`])?[ \t]*(?:\][ \t]*)?(?:=>|={1,3}|:)[ \t]*)"#,
        r#"(?P<value>\$\{[^}\s]*\}|\\"[^"\n]*?\\"|@?"(?:[^"\\\n]|\\.)*"|[A-Za-z]?"(?:[^"\\\n]|\\.)*"|[A-Za-z]?'(?:[^'\\\n]|\\.)*'|`(?:[^`\\\n]|\\.)*`|[A-Za-z_][A-Za-z0-9_:.>\-]*[ \t]*\([^)\n]{0,300}\)|[^\s,;&)\]}"'`]+)"#,
    ));
    let text = replace_counted(text, pair, &mut stats.secrets, |c| {
        // `'Change password' => 'Verander wachtwoord'`: the key is a sentence,
        // and only its last word matched the field-name pattern.
        let mid_phrase = c.get(0).is_some_and(|m| {
            let sep = &c["sep"];
            text[..m.start()].ends_with(|ch: char| ch.is_whitespace())
                && (sep.starts_with('"') || sep.starts_with('\''))
        });
        if mid_phrase {
            return None;
        }
        let raw = &c["value"];
        // `@"TctzYW"`, `b'...'`, `r"..."`: a string literal with a prefix.
        let literal = ["@", "b", "r", "f", "u", "B", "R", "F", "U"]
            .iter()
            .find_map(|p| raw.strip_prefix(p))
            .filter(|rest| rest.starts_with(['"', '\'']))
            .unwrap_or(raw);
        let quoted = raw.starts_with(['"', '\'', '`']) || literal != raw;
        let value = literal.trim_matches(['"', '\'', '`', '\\']);
        // `client_secret: Union[str, None]` and `PASSWORD = os.environ.get(...)`:
        // a type or a call, not a value.
        let type_annotation =
            value.bytes().next().is_some_and(|b| b.is_ascii_uppercase()) && value.contains('[');
        // `password: hash.toString('ascii')`, `token: req.params.token`: code.
        // A dot in `547.n43h…` or an `!` in `!FdbjeuZf!` is a password, though.
        let dotted_name =
            value.contains('.') && !value.bytes().next().is_some_and(|b| b.is_ascii_digit());
        let paired =
            |open: char, close: char| value.find(open).is_some_and(|i| value[i..].contains(close));
        let code_like = paired('(', ')')
            || paired('{', '}')
            || paired('[', ']')
            || value.contains('?')
            || value.contains("::")
            || value.contains("->")
            || dotted_name;
        // `types.StringValue("qdspcg")`, `getenv("JWT_SECRET", "Guq…")`: the
        // literal arguments of a call assigned to a credential field.
        if !quoted && value.contains('(') && value.ends_with(')') {
            if names::holds(&c["key"]) == Holds::Credential {
                if let Some(call) = call_literals(value, &c["key"]) {
                    return Some(format!("{}{}{}", &c["key"], &c["sep"], call));
                }
            }
            return None;
        }
        if !quoted && (type_annotation || code_like) {
            return None;
        }
        if value.is_empty()
            || value.starts_with('=')
            || value.contains(SECRET)
            || is_placeholder(value)
            || is_type_word(value)
            || names::is_stand_in(value)
        {
            return None;
        }
        let looks_random = value.len() >= 8
            && value.bytes().any(|b| b.is_ascii_digit())
            && value.bytes().any(|b| b.is_ascii_alphabetic())
            && !names::reads_as_words(value);
        // `token: punc` is a parser talking; `TOKEN=x` is an assignment.
        let numeric = value.bytes().all(|b| b.is_ascii_digit());
        let secret = match names::holds(&c["key"]) {
            Holds::Credential => true,
            // `AUTH_ROLE_ADD = 1200` is a constant, not a short numeric token.
            Holds::Perhaps => !numeric && (c["sep"].contains('=') || looks_random),
            Holds::Nothing => false,
        };
        (secret && !names::is_reference(value))
            .then(|| format!("{}{}{SECRET}", &c["key"], &c["sep"]))
    });
    let flag = regex!(
        r#"(?i)(--(?:password|passwd|token|secret|api-?key|auth-?token|client-secret)[ \t]+)("[^"\n]*"|'[^'\n]*'|[^\s"'<\-][^\s"']*)"#
    );
    let text = replace_counted(&text, flag, &mut stats.secrets, |c| {
        Some(format!("{}{SECRET}", &c[1]))
    });
    let signature = regex!(
        r#"(?i)((?:[?&](?:sig|signature|key|code)|\bx-(?:amz|goog)-signature)=)([^\s&#"'<>]+)"#
    );
    let text = replace_counted(&text, signature, &mut stats.secrets, |c| {
        Some(format!("{}{SECRET}", &c[1]))
    });
    // The other fields of a line that carries a connection string password.
    let connection = regex!(
        r"(?im)^[^\n]*\b(?:password|pwd)=[^\n]*;[^\n]*$|^[^\n]*;[ \t]*(?:password|pwd)=[^\n]*$"
    );
    let field = regex!(
        r#"(?i)\b((?:user id|uid|user|server|data source|host|database|initial catalog)=)([^;"'\n<]+)"#
    );
    let mut fields = 0;
    let text = connection
        .replace_all(&text, |line: &Captures| {
            replace_counted(&line[0], field, &mut fields, |c| {
                Some(format!("{}{SECRET}", &c[1]))
            })
        })
        .into_owned();
    stats.secrets += fields;
    let curl_user = regex!(
        r#"(\bcurl\b[^\n]*?[ \t](?:-u|--user)[ \t]+)(?:"[^"\n]*:[^"\n]*"|'[^'\n]*:[^'\n]*'|[^\s:"'<]+:[^\s"']+)"#
    );
    replace_counted(&text, curl_user, &mut stats.secrets, |c| {
        Some(format!("{}{SECRET}", &c[1]))
    })
}

/// A value this scrubber already wrote.
fn is_placeholder(value: &str) -> bool {
    regex!(r"^<[A-Z_]+>(?:/(?:node_modules|site-packages)/\S*)?$").is_match(value)
        || value == "[REDACTED_HIGH_ENTROPY]"
        || value == "[REDACTED_HIGH_ENTROPY"
}

/// `password: string` in a type error is a type, not a password.
fn is_type_word(value: &str) -> bool {
    let value = value.trim_end_matches([':', '.', '|', '?']);
    [
        "string",
        "number",
        "boolean",
        "undefined",
        "null",
        "none",
        "any",
        "callable",
        "dict",
        "list",
        "literal",
        "optional",
        "set",
        "tuple",
        "typing",
        "union",
        "unknown",
        "never",
        "str",
        "int",
        "bytes",
        "object",
        "field",
        "secretstr",
        "required",
        "missing",
    ]
    .iter()
    .any(|word| value.eq_ignore_ascii_case(word))
}

/// Email addresses and `user@host` shell prompts.
fn identities(text: &str, stats: &mut ScrubStats) -> String {
    let email = regex!(r"[\p{L}\p{N}._%+\-]+@((?:[\p{L}\p{N}\-]+\.)+)\p{L}{2,}");
    let text = replace_counted(text, email, &mut stats.emails, |c| {
        // `pkg@1.0.0-rc.beta` is a version specifier, not an address.
        let first = c[1].split('.').next().unwrap_or("");
        (!first.bytes().all(|b| b.is_ascii_digit())).then(|| "<EMAIL>".into())
    });
    // `USER=name` in a printed environment, often from another machine.
    let variable = regex!(
        r#"\b((?:USER|USERNAME|LOGNAME|USERDOMAIN|COMPUTERNAME|HOSTNAME)["']?[ \t]*[=:][ \t]*["']?)[^\s"',;&\\}\]<>]+"#
    );
    let text = replace_counted(&text, variable, &mut stats.usernames, |c| {
        Some(format!("{}<USER>", &c[1]))
    });
    let prompt = regex!(r"\b[\p{L}\p{N}_.\-]+@[\p{L}\p{N}_.\-]+(:(?:[~/]|<LOCAL_PATH>))");
    replace_counted(&text, prompt, &mut stats.usernames, |c| {
        Some(format!("<USER>@<HOST>{}", &c[1]))
    })
}

fn run_identifiers(text: &str, stats: &mut ScrubStats) -> String {
    let uuid = regex!(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}");
    let text = replace_counted(text, uuid, &mut stats.uuids, |c| {
        let m = c.get(0)?;
        let before = &text[..m.start()];
        let start = before
            .rfind(|ch: char| {
                ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '{' | '}' | ',' | '<' | '>')
            })
            .map_or(0, |i| i + 1);
        // `arn:aws:kms:...:key/<uuid>` names an AWS resource, not a victim.
        (!before[start..].starts_with("arn:")).then(|| "<UUID>".into())
    });
    let iso = regex!(
        r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(?::\d{2}(?:[.,]\d+)?)?(?:Z\b|[ ]?[+\-]\d{2}:?\d{2}\b)?"
    );
    let text = replace_counted(&text, iso, &mut stats.timestamps, |_| Some("<TIME>".into()));
    let clock = regex!(r"\b\d{1,2}:\d{2}:\d{2}(?:[.,]\d+)?(?:[ \t]?[AP]M)?\b");
    let text = replace_counted(&text, clock, &mut stats.timestamps, |_| {
        Some("<TIME>".into())
    });
    let pid = regex!(r"(?i)\b(ppid|pid|process(?: id)?)([ \t]*[:=#]?[ \t]*)\d{2,10}\b");
    let text = replace_counted(&text, pid, &mut stats.pids, |c| {
        Some(format!("{}{}<PID>", &c[1], &c[2]))
    });
    let runtime_pid = regex!(r"\((node|bun|deno|python3?):\d+\)");
    replace_counted(&text, runtime_pid, &mut stats.pids, |c| {
        Some(format!("({}:<PID>)", &c[1]))
    })
}

/// IP addresses, MAC addresses, internal host names and pointer values.
fn network(text: &str, stats: &mut ScrubStats) -> String {
    let mac = regex!(r"(?i)\b[0-9a-f]{2}(?:[:\-][0-9a-f]{2}){5}\b");
    let text = replace_counted(text, mac, &mut stats.hex_addresses, |_| {
        Some("<MAC>".into())
    });
    let text = ipv6(&text, stats);
    let text = ipv4(&text, stats);
    let text = hosts(&text, stats);
    let hex = regex!(r"0[xX][0-9a-fA-F]{6,}");
    replace_counted(&text, hex, &mut stats.hex_addresses, |_| {
        Some("<ADDR>".into())
    })
}

fn ipv6(text: &str, stats: &mut ScrubStats) -> String {
    let candidate = regex!(
        r"[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,7}(?:(?:\.\d{1,3}){3})?(?:%[0-9A-Za-z]+)?"
    );
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in candidate.find_iter(text) {
        let before = text[..m.start()].chars().next_back();
        let after = text[m.end()..].chars().next();
        let glued = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if glued(before) || glued(after) {
            continue;
        }
        let Some(replacement) = classify_v6(m.as_str()) else {
            continue;
        };
        out.push_str(&text[last..m.start()]);
        out.push_str(&replacement);
        last = m.end();
        stats.ip_addresses += 1;
    }
    out.push_str(&text[last..]);
    out
}

fn classify_v6(found: &str) -> Option<String> {
    let parse = |s: &str| s.split('%').next().unwrap_or("").parse::<Ipv6Addr>().ok();
    // Node prints `::1:5432`: an address followed by a port.
    if let Some((head, port)) = found.rsplit_once(':') {
        let is_port =
            !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit());
        if is_port && parse(head).is_some_and(|ip| is_private_v6(&ip)) {
            return Some(format!("<PRIVATE_IP>:{port}"));
        }
    }
    let ip = parse(found)?;
    let groups = found.split(':').filter(|g| !g.is_empty()).count();
    if is_private_v6(&ip) {
        Some("<PRIVATE_IP>".into())
    } else {
        // Short forms such as the slice `[::2]` are code, not addresses.
        (groups >= 3).then(|| "<IP>".into())
    }
}

fn ipv4(text: &str, stats: &mut ScrubStats) -> String {
    let dotted = regex!(r"\b\d{1,3}(?:\.\d{1,3}){3}\b");
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in dotted.find_iter(text) {
        let before = &text[..m.start()];
        let after = &text[m.end()..];
        // Five or more dotted numbers make a version, not an address.
        let longer = (before.ends_with('.')
            && before[..before.len() - 1].ends_with(|c: char| c.is_ascii_digit()))
            || (after.starts_with('.') && after[1..].starts_with(|c: char| c.is_ascii_digit()));
        let Ok(ip) = m.as_str().parse::<Ipv4Addr>() else {
            continue;
        };
        if longer {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(if is_private_host(&ip.to_string()) {
            "<PRIVATE_IP>"
        } else {
            "<IP>"
        });
        last = m.end();
        stats.ip_addresses += 1;
    }
    out.push_str(&text[last..]);
    out
}

fn hosts(text: &str, stats: &mut ScrubStats) -> String {
    let hosted = regex!(concat!(
        r"(?i)\b[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?)*",
        r"\.(?:s3(?:[.\-][a-z0-9\-]+)?\.amazonaws\.com|firebaseio\.com|firebaseapp\.com|appspot\.com)\b",
    ));
    let text = replace_counted(text, hosted, &mut stats.internal_hosts, |_| {
        Some("<INTERNAL_HOST>".into())
    });
    let internal = regex!(
        r"(?i)\b[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?(?:\.[a-z0-9\-]+)*\.(?:local|internal|corp|lan|intranet|intra|svc|localdomain|home\.arpa)\b"
    );
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in internal.find_iter(&text) {
        let before = text[..m.start()].chars().next_back();
        let mut after = text[m.end()..].chars();
        let next = after.next();
        // `threading.local()`, `.env.local` and `config.local.json` are code and files.
        let code = next.is_some_and(|c| matches!(c, '(' | '_' | '-'))
            || (next == Some('.') && after.next().is_some_and(char::is_alphanumeric))
            || before.is_some_and(|c| matches!(c, '.' | '_' | '/'));
        let first = m
            .as_str()
            .split('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if code
            || matches!(
                first.as_str(),
                "threading" | "this" | "self" | "env" | "process"
            )
        {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str("<INTERNAL_HOST>");
        last = m.end();
        stats.internal_hosts += 1;
    }
    out.push_str(&text[last..]);
    out
}

/// Long hex and mixed-case strings: digests and keys with no known prefix.
fn opaque_blobs(text: &str, stats: &mut ScrubStats) -> String {
    let hex = regex!(r"\b[0-9a-fA-F]{32,}\b");
    let text = replace_counted(text, hex, &mut stats.secrets, |c| {
        let at = c.get(0).map_or(0, |m| m.start());
        (!named_as_hash(text, at)).then(|| "<HEX>".into())
    });
    let blob = regex!(r"\b[A-Za-z0-9+_=\-]{40,}");
    replace_counted(&text, blob, &mut stats.secrets, |c| {
        let s = &c[0];
        let digits = s.bytes().filter(u8::is_ascii_digit).count();
        (digits >= 3
            && !names::reads_as_words(s)
            && !is_mangled_symbol(s)
            && s.bytes().any(|b| b.is_ascii_uppercase())
            && s.bytes().any(|b| b.is_ascii_lowercase()))
        .then(|| SECRET.into())
    })
}

/// Whether the field that holds the value at `at` is a checksum, a hash or a
/// digest. Such a value is not a credential, and a search for it finds nothing.
fn named_as_hash(text: &str, at: usize) -> bool {
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)["']?([\w./\-]+)["']?[ \t]*[:=][ \t]*["']?$"#).expect("field regex")
    });
    let is_hash = |name: &str| {
        let lower = name.to_ascii_lowercase();
        [
            "hash",
            "checksum",
            "digest",
            "sha256",
            "sha1",
            "md5",
            "fingerprint",
            "etag",
        ]
        .iter()
        .any(|k| lower.contains(k))
    };
    let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    if let Some(c) = FIELD.captures(&text[line_start..at]) {
        if is_hash(&c[1]) {
            return true;
        }
    }
    if line_start > 0 {
        let prev_end = line_start - 1;
        let prev_start = text[..prev_end].rfind('\n').map_or(0, |i| i + 1);
        let prev = &text[prev_start..prev_end];
        if prev.trim_end().ends_with('{') && is_hash(prev) {
            return true;
        }
    }
    false
}

/// Removes account and host names that turn up outside of paths.
fn redact_names(
    text: &str,
    names: &BTreeSet<String>,
    placeholder: &str,
    count: &mut usize,
) -> String {
    if names.is_empty() {
        return text.to_string();
    }
    // Not one big regex: its size limit would drop names from a long log.
    // The matcher folds ASCII case only, so other scripts get both cases.
    let patterns: BTreeSet<String> = names
        .iter()
        .flat_map(|n| [n.clone(), n.to_lowercase(), n.to_uppercase()])
        .collect();
    let matcher = AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build(&patterns)
        .expect("name matcher");
    // `_` joins words here, so `alice_dev` still redacts `alice`.
    let glued = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // Overlapping, so a longer name that is glued cannot hide a shorter one.
    let mut found: Vec<(usize, usize)> = matcher
        .find_overlapping_iter(text)
        .map(|m| (m.start(), m.end()))
        .filter(|&(start, end)| {
            !glued(text[..start].chars().next_back()) && !glued(text[end..].chars().next())
        })
        .collect();
    // Leftmost first, then longest.
    found.sort_by_key(|&(start, end)| (start, std::cmp::Reverse(end)));
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in found {
        if start < last {
            // Overlaps a replaced name: extend it rather than leave a piece.
            last = last.max(end);
            continue;
        }
        out.push_str(&text[last..start]);
        out.push_str(placeholder);
        last = end;
        *count += 1;
    }
    out.push_str(&text[last..]);
    out
}

// ── Scoped Shannon entropy gate ────────────────────────────────────────────
// Only key-value assignment/query contexts reach this last-resort rule.

/// Shannon entropy of `text` in bits per character for this ASCII-scoped gate.
pub fn shannon_entropy(text: &str) -> f64 {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for &byte in bytes {
        counts[byte as usize] += 1;
    }
    let n = bytes.len() as f64;
    counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| {
            let p = count as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// Length, mixed letters/digits and entropy required by the scoped gate.
pub fn is_entropy_secret(token: &str) -> bool {
    token.len() >= 24
        && token.bytes().any(|b| b.is_ascii_digit())
        && token.bytes().any(|b| b.is_ascii_alphabetic())
        && shannon_entropy(token) > 4.2
}

/// Scans only tokens immediately after `key=`, `key:`, `?key=` or `&key=`.
/// Bare stack frames, import paths and PascalCase names never enter the gate.
fn entropy_gate(text: &str, stats: &mut ScrubStats) -> String {
    static ASSIGNMENT_VALUE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)(?P<prefix>[A-Za-z_][A-Za-z0-9_.\-]{0,63}\s*[:=]\s*)(?P<quote>["']?)(?P<value>[A-Za-z0-9_\-]{24,}[^\s,;&)\]}"'`]*)"#,
        )
        .expect("entropy assignment regex")
    });
    ASSIGNMENT_VALUE
        .replace_all(text, |captures: &Captures<'_>| {
            let value = captures.name("value").expect("value").as_str();
            // `TypeError: someLongName2` is a sentence, not a field.
            let key = captures["prefix"].trim_end_matches([' ', '\t', ':', '=']);
            let reported = ["Error", "Exception", "Warning"]
                .iter()
                .any(|end| key.ends_with(end));
            // `harvester-token-checksum` holds a hash of a token, not a token.
            let lower = key.to_ascii_lowercase();
            let hash = ["hash", "checksum", "digest", "fingerprint", "etag"]
                .iter()
                .any(|word| lower.contains(word));
            let reported = reported || hash;
            if reported
                || !is_entropy_secret(value)
                || is_mangled_symbol(value)
                || names::reads_as_words(value)
            {
                return captures[0].to_string();
            }
            stats.high_entropy += 1;
            format!(
                "{}{}[REDACTED_HIGH_ENTROPY]",
                &captures["prefix"], &captures["quote"]
            )
        })
        .into_owned()
}
