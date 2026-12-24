//! The trust boundary: deterministic scrubbing of local paths, identities,
//! addresses and credentials. Nothing reaches a query or the output without
//! passing through here.
//!
//! The bias is to over-scrub. A lost word costs a little search quality; a
//! leaked path or key cannot be taken back.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Serialize;

mod paths;

use crate::distill::version;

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
        paths::collect_user_names(input, &mut |name| {
            if name.chars().count() >= 3 && !is_generic(name) {
                names.insert(name.to_string());
            }
        });

        let text = private_keys(input, &mut stats);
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
        (text, stats)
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

macro_rules! regex {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| re($pattern));
        &*RE
    }};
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
        (!c[3].starts_with(SECRET)).then(|| format!("{}{}{SECRET}", &c[1], &c[2]))
    });
    let basic_auth = regex!(r#"(?i)\b([a-z][a-z0-9+.\-]*://)([^\s/"'`<>]+)@"#);
    replace_counted(&text, basic_auth, &mut stats.secrets, |c| {
        (&c[2] != SECRET).then(|| format!("{}{SECRET}@", &c[1]))
    })
}

/// Credentials recognisable by their shape, wherever they appear.
fn token_shapes(text: &str, stats: &mut ScrubStats) -> String {
    let shaped = regex!(concat!(
        r"\bsk-[A-Za-z0-9_\-]{6,}",
        r"|\bgh[pousr]_[A-Za-z0-9]{10,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{10,}",
        r"|\b(?:AKIA|ASIA)[0-9A-Z]{12,}",
        r"|\bAIza[0-9A-Za-z_\-]{20,}",
        r"|\bxox[abeoprs]-[A-Za-z0-9\-]{8,}",
        r"|\bglpat-[A-Za-z0-9_\-]{10,}",
        r"|\bnpm_[A-Za-z0-9]{30,}",
        r"|\bpypi-[A-Za-z0-9_\-]{20,}",
        r"|\bhf_[A-Za-z0-9]{30,}",
        r"|\b(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{8,}",
        r"|\bwhsec_[A-Za-z0-9]{8,}",
        r"|\bdckr_pat_[A-Za-z0-9_\-]{10,}",
        // A webhook address is itself the credential.
        r"|\bhooks\.slack\.com/[A-Za-z0-9_/\-]+",
        r"|\bdiscord(?:app)?\.com/api/webhooks/[A-Za-z0-9_/\-]+",
        // SendGrid. The minimum length is ASCII: `\w{16,}` is slow to compile.
        r"|\bSG\.[A-Za-z0-9_\-]{16,}[\w\-]*\.[A-Za-z0-9_\-]{16,}[\w\-]*",
        r"|\beyJ[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]*",
    ));
    let text = replace_counted(text, shaped, &mut stats.secrets, |_| Some(SECRET.into()));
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

/// `password=...`, `FOO_SECRET=...`, `"apiKey": "..."` and `--token ...`.
fn assignments(text: &str, stats: &mut ScrubStats) -> String {
    let pair = regex!(concat!(
        r"(?i)(?P<key>[A-Za-z0-9_.\-]*",
        r"(?:password|passwd|passphrase|pwd|secret|token|api[_\-]?key|access[_\-]?key|private[_\-]?key",
        r"|credential|auth|cookie|session|dsn|salt|_key|_pass)",
        r"[A-Za-z0-9_.\-]*)",
        r#"(?P<sep>(?:\\?["'])?[ \t]*(?:=>|=|:)[ \t]*)"#,
        r#"(?P<value>\\"[^"\n]*?\\"|"[^"\n]*"|'[^'\n]*'|`[^`\n]*`|[^\s,;&)\]}"'`]+)"#,
    ));
    let text = replace_counted(text, pair, &mut stats.secrets, |c| {
        let key = c["key"].to_ascii_lowercase();
        let value = c["value"].trim_matches(['"', '\'', '`', '\\']);
        if value.is_empty()
            || value.starts_with('=')
            || is_placeholder(value)
            || is_type_word(value)
        {
            return None;
        }
        let strong = [
            "password",
            "passwd",
            "passphrase",
            "pwd",
            "secret",
            "apikey",
            "api_key",
            "api-key",
            "access_key",
            "accesskey",
            "private_key",
            "privatekey",
            "credential",
        ]
        .iter()
        .any(|word| key.contains(word));
        let looks_random = value.len() >= 8 && value.bytes().any(|b| b.is_ascii_digit());
        // `token: punc` is a parser talking; `TOKEN=x` is an assignment.
        (strong || c["sep"].contains('=') || looks_random)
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
    let curl_user = regex!(r#"((?:^|[ \t])(?:-u|--user)[ \t]+)[^\s:"'<]+:[^\s"']+"#);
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
        "unknown",
        "never",
        "str",
        "int",
        "bytes",
        "object",
        "field",
        "optional",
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
    let text = replace_counted(text, uuid, &mut stats.uuids, |_| Some("<UUID>".into()));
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
    let internal = regex!(
        r"(?i)\b[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?(?:\.[a-z0-9\-]+)*\.(?:local|internal|corp|lan|intranet|intra|svc|localdomain|home\.arpa)\b"
    );
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in internal.find_iter(text) {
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
    let text = replace_counted(text, hex, &mut stats.secrets, |_| Some("<HEX>".into()));
    let blob = regex!(r"\b[A-Za-z0-9+_=\-]{40,}");
    replace_counted(&text, blob, &mut stats.secrets, |c| {
        let s = &c[0];
        let digits = s.bytes().filter(u8::is_ascii_digit).count();
        (digits >= 3
            && s.bytes().any(|b| b.is_ascii_uppercase())
            && s.bytes().any(|b| b.is_ascii_lowercase()))
        .then(|| SECRET.into())
    })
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
    let mut ordered: Vec<&String> = names.iter().collect();
    ordered.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let alternation = ordered
        .iter()
        .take(64)
        .map(|n| regex::escape(n))
        .collect::<Vec<_>>()
        .join("|");
    let Ok(pattern) = Regex::new(&format!(r"(?i)(?:{alternation})")) else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in pattern.find_iter(text) {
        // `_` joins words here, so `alice_dev` still redacts `alice`.
        let glued = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        if glued(text[..m.start()].chars().next_back()) || glued(text[m.end()..].chars().next()) {
            continue;
        }
        out.push_str(&text[last..m.start()]);
        out.push_str(placeholder);
        last = m.end();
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
            if !is_entropy_secret(value) {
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
