//! `faultvet shrink`: cut a crashing file down to the few lines that still
//! raise the same error, then scrub what is left.
//!
//! The reducer is `treereduce`, driven as a library. Whether a candidate is
//! kept is never its call: [`check`] runs the candidate with the failing and
//! the fixed packages through the same [`Lab`] as `repro`, and only a file
//! that fails the way the original did, and runs clean once fixed, survives.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use regex::Regex;
use treereduce::{Check, Config, NodeTypes, Original};

use crate::repro::{faked, same_error, search, Fixed, Lab, Model, Plan};
use crate::scrub::is_entropy_secret;

/// What one run of a candidate on both sides showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The same error with the failing packages, none with the fixed ones.
    Holds,
    /// The same error, and the fixed packages fail too.
    FixedFails,
    /// Not the same error with the failing packages.
    Gone,
    /// It raises the error itself, or checks versions.
    Faked(&'static str),
}

impl Verdict {
    pub fn text(self) -> String {
        match self {
            Self::Holds => "the regression holds".into(),
            Self::FixedFails => "the fixed version fails too".into(),
            Self::Gone => "the error is gone".into(),
            Self::Faked(why) => format!("rejected: {why}"),
        }
    }
}

/// The oracle. The fixed side only runs once the failing side matched. With no
/// fixed packages in the plan, the same error is enough.
pub async fn check(plan: &Plan, lab: &dyn Lab, script: &str) -> Result<Verdict> {
    if let Some(why) = faked(plan, script) {
        return Ok(Verdict::Faked(why));
    }
    let broken = lab.run(false, script).await?;
    if !same_error(plan, &broken.output) {
        return Ok(Verdict::Gone);
    }
    if plan.fixed.is_none() {
        return Ok(Verdict::Holds);
    }
    let healthy = lab.run(true, script).await?;
    Ok(if healthy.code == 0 && !same_error(plan, &healthy.output) {
        Verdict::Holds
    } else {
        Verdict::FixedFails
    })
}

// ----------------------------------------------------------------- the reducer

type Predicate = dyn Fn(&str) -> io::Result<bool> + Send + Sync;

/// A `treereduce` check that calls Rust instead of a command. Answers are
/// remembered, since the reducer proposes some candidates more than once.
#[derive(Clone)]
struct Oracle {
    interesting: Arc<Predicate>,
    seen: Arc<Mutex<HashMap<String, bool>>>,
    tried: Arc<Mutex<usize>>,
    /// The reducer drops errors from its threads, so the first one is kept
    /// here, and nothing more is run after it.
    failed: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for Oracle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Oracle")
    }
}

impl Check for Oracle {
    /// The candidate; it is judged in [`Check::wait`], the only call the
    /// reducer makes after `start`.
    type State = String;

    fn start(&self, stdin: &[u8]) -> io::Result<String> {
        Ok(String::from_utf8_lossy(stdin).into_owned())
    }

    fn cancel(&self, _: String) -> io::Result<()> {
        Ok(())
    }

    fn try_wait(&self, state: &mut String) -> io::Result<Option<bool>> {
        self.judge(state).map(Some)
    }

    fn wait(&self, state: String) -> io::Result<bool> {
        self.judge(&state)
    }
}

impl Oracle {
    /// Judges the candidate as [`commas`] leaves it, which is also what
    /// [`reduce`] returns.
    fn judge(&self, candidate: &str) -> io::Result<bool> {
        if self.lock(&self.failed).is_some() {
            return Ok(false);
        }
        let candidate = commas(candidate);
        if let Some(&known) = self.lock_seen().get(&candidate) {
            return Ok(known);
        }
        let answer = (self.interesting)(&candidate).inspect_err(|e| {
            *self.lock(&self.failed) = Some(e.to_string());
        })?;
        *self.lock(&self.tried) += 1;
        self.lock_seen().insert(candidate, answer);
        Ok(answer)
    }

    fn lock_seen(&self) -> std::sync::MutexGuard<'_, HashMap<String, bool>> {
        self.lock(&self.seen)
    }

    fn lock<'a, T>(&self, mutex: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Debug)]
pub struct Reduced {
    pub text: String,
    /// Distinct candidates the predicate judged.
    pub tried: usize,
}

/// Python's grammar with the placeholders from treereduce's own Python
/// binary, plus an empty string, so text the error does not need goes even
/// when the statement around it stays.
fn python() -> (
    tree_sitter::Language,
    HashMap<&'static str, &'static [&'static str]>,
) {
    let replacements = HashMap::from([
        ("expression_statement", &["pass"][..]),
        ("block", &["pass"][..]),
        ("string", &["\"\""][..]),
    ]);
    (tree_sitter_python::LANGUAGE.into(), replacements)
}

const MAX_PASSES: usize = 10;

/// Reduces a Python file until no single edit keeps `interesting` true. The
/// predicate is called on one thread at a time; an error from it stops the
/// reduction, so a broken sandbox never passes for an uninteresting file.
pub fn reduce(
    source: &str,
    interesting: impl Fn(&str) -> io::Result<bool> + Send + Sync + 'static,
) -> Result<Reduced> {
    let (language, replacements) = python();
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&language)?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow!("could not parse the file as Python"))?;
    let node_types = NodeTypes::new(tree_sitter_python::NODE_TYPES)?;
    let oracle = Oracle {
        interesting: Arc::new(interesting),
        seen: Arc::default(),
        tried: Arc::default(),
        failed: Arc::default(),
    };
    let config = Config {
        check: oracle.clone(),
        delete_non_optional: false,
        jobs: 1,
        min_reduction: 2,
        replacements,
    };
    let mut reduced = Original::new(tree, source.as_bytes().to_vec());
    // Until a pass makes the file no smaller. The reducer's own stop, a pass
    // without edits, never comes: putting `pass` where `pass` is counts as one.
    for _ in 0..MAX_PASSES {
        let before = reduced.text.len();
        (reduced, _) = treereduce::treereduce_multi_pass(
            language.clone(),
            &node_types,
            reduced,
            &config,
            Some(1),
        )
        .map_err(|e| anyhow!("{e}"))?;
        if reduced.text.len() >= before || oracle.lock(&oracle.failed).is_some() {
            break;
        }
    }
    if let Some(error) = oracle.lock(&oracle.failed).take() {
        return Err(anyhow!("{error}"));
    }
    let tried = *oracle.lock(&oracle.tried);
    Ok(Reduced {
        text: commas(&String::from_utf8_lossy(&reduced.text)),
        tried,
    })
}

/// treereduce deletes an item of a list, a call or a dict and leaves its
/// comma, and `[a, , b]` does not parse, so no item could ever go. This drops
/// each comma token that follows an opening bracket or another comma. Tokens,
/// not text: a comma inside a string is never touched.
fn commas(source: &str) -> String {
    let Some(tree) = parse_python(source) else {
        return source.to_string();
    };
    let mut drop = Vec::new();
    let mut previous = "";
    each_node(&tree, |node| {
        if node.child_count() == 0 && node.kind() != "comment" {
            if node.kind() == "," && matches!(previous, "," | "(" | "[" | "{") {
                drop.push(node.byte_range());
            }
            previous = node.kind();
        }
    });
    let mut out = source.to_string();
    for range in drop.into_iter().rev() {
        out.replace_range(range, "");
    }
    out
}

fn parse_python(source: &str) -> Option<tree_sitter::Tree> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .ok()
        .and_then(|()| parser.parse(source, None))
}

/// Every node of `tree`, parents before children, in source order.
fn each_node<'t>(tree: &'t tree_sitter::Tree, mut visit: impl FnMut(tree_sitter::Node<'t>)) {
    let mut cursor = tree.walk();
    'walk: loop {
        visit(cursor.node());
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        while cursor.goto_parent() {
            if cursor.goto_next_sibling() {
                continue 'walk;
            }
        }
        break;
    }
}

/// Deleting a statement leaves its line behind: drop blank lines and
/// trailing whitespace. A blank line inside a string is text, so whatever is
/// tidied must be checked again.
pub fn tidy(text: &str) -> String {
    let mut out: String = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .flat_map(|line| [line, "\n"])
        .collect();
    if out.is_empty() {
        out.push('\n');
    }
    out
}

// ------------------------------------------------------------- the leak check

/// Tokens anywhere in `text`, not only after `key=`, that pass the
/// scrubber's entropy gate. A file fit to share has none.
pub fn leaks(text: &str) -> Vec<String> {
    static TOKEN: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"[A-Za-z0-9_\-+/=.]{24,}").expect("valid"));
    TOKEN
        .find_iter(text)
        .map(|m| m.as_str())
        .filter(|token| is_entropy_secret(token))
        .map(str::to_string)
        .collect()
}

/// Lines, counted as `wc -l` does for a file that ends in a newline.
pub fn lines(text: &str) -> usize {
    text.lines().count()
}

// ------------------------------------------------------------------ the model

/// Asks the model for a shorter file through `repro`'s loop. An answer counts
/// only when the oracle says the regression holds, it is shorter, and it is
/// clean: anything else leaves `script` as it was.
pub async fn tighten(
    plan: &mut Plan,
    model: &dyn Model,
    lab: &dyn Lab,
    script: &str,
) -> Result<Option<String>> {
    let saved = std::mem::take(&mut plan.prompt);
    plan.prompt = format!(
        "This {} script raises an error from inside a library. Make it shorter: \
         remove every line, argument and value the error does not need. Keep the \
         same error from inside the library. Do not raise or print the error \
         yourself and do not check versions. No network.\nReply with one code \
         block only.\n\n```\n{}```",
        if plan.runtime == crate::repro::Runtime::Python {
            "Python"
        } else {
            "Node.js"
        },
        script
    );
    let found = search(plan, model, lab).await;
    plan.prompt = saved;
    let Some(found) = found? else {
        return Ok(None);
    };
    let candidate = tidy(&found.script);
    let fixed_ok = plan.fixed.is_none() || found.fixed == Fixed::RunsClean;
    if !fixed_ok || candidate.len() >= script.len() || !leaks(&candidate).is_empty() {
        return Ok(None);
    }
    // `search` already ran it; once more through the oracle, as the rule.
    Ok((check(plan, lab, &candidate).await? == Verdict::Holds).then_some(candidate))
}

// ----------------------------------------------------------------- the masks
//
// The reducer keeps a value when the error needs the statement it is in, and
// the entropy gate only sees long random tokens, so a short private value can
// pass both. Every literal left is swapped for a neutral one, and the swap is
// kept only when the oracle still says the regression holds.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Str,
    Int,
    Float,
}

/// A literal value, and the same value wherever else it is written.
type Key = (Kind, String);

/// Where each literal of `source` is written: a string's text between its
/// quotes (each piece of an f-string on its own), or a number.
fn literal_spots(source: &str) -> Vec<(std::ops::Range<usize>, Key)> {
    let Some(tree) = parse_python(source) else {
        return Vec::new();
    };
    let mut spots = Vec::new();
    let mut push = |range: std::ops::Range<usize>, kind| {
        if range.start < range.end {
            let value = source[range.clone()].to_string();
            spots.push((range, (kind, value)));
        }
    };
    each_node(&tree, |node| match node.kind() {
        "integer" if !node.utf8_text(source.as_bytes()).is_ok_and(is_imaginary) => {
            push(node.byte_range(), Kind::Int);
        }
        "float" if !node.utf8_text(source.as_bytes()).is_ok_and(is_imaginary) => {
            push(node.byte_range(), Kind::Float);
        }
        "string" => {
            let mut cursor = node.walk();
            let parts: Vec<_> = node.children(&mut cursor).collect();
            if parts.iter().any(|p| p.kind() == "interpolation") {
                for part in parts.iter().filter(|p| p.kind() == "string_content") {
                    push(part.byte_range(), Kind::Str);
                }
            } else if let (Some(start), Some(end)) = (parts.first(), parts.last()) {
                if start.kind() == "string_start" && end.kind() == "string_end" {
                    push(start.end_byte()..end.start_byte(), Kind::Str);
                }
            }
        }
        _ => {}
    });
    spots
}

fn is_imaginary(number: &str) -> bool {
    number.ends_with(['j', 'J'])
}

/// Values too small to be private: one character, one digit, zero, or a
/// placeholder the scrubber wrote.
fn is_neutral((kind, value): &Key) -> bool {
    static PLACEHOLDER: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"^<[A-Z_]+>$").expect("valid"));
    match kind {
        Kind::Str => value.chars().count() <= 1 || PLACEHOLDER.is_match(value),
        Kind::Int | Kind::Float => {
            value.chars().filter(char::is_ascii_digit).count() <= 1
                || value.replace('_', "").parse::<f64>() == Ok(0.0)
        }
    }
}

fn shown((kind, value): &Key) -> String {
    match kind {
        Kind::Str => format!("\"{value}\""),
        Kind::Int | Kind::Float => value.clone(),
    }
}

/// A short value no string in `text` has yet, so two keys of one dict stay
/// two keys; `0` for a number.
fn placeholder(text: &str, kind: Kind) -> String {
    match kind {
        Kind::Int => "0".into(),
        Kind::Float => "0.0".into(),
        Kind::Str => {
            let taken: std::collections::HashSet<String> = literal_spots(text)
                .into_iter()
                .filter(|(_, (kind, _))| *kind == Kind::Str)
                .map(|(_, (_, value))| value)
                .collect();
            (b'a'..=b'z')
                .map(|c| char::from(c).to_string())
                .chain((1..).map(|n| format!("v{n}")))
                .find(|name| !taken.contains(name))
                .expect("an endless list has a free name")
        }
    }
}

/// `text` with every place `key` is written set to `with`.
fn substitute(text: &str, key: &Key, with: &str) -> String {
    let mut out = text.to_string();
    for (range, _) in literal_spots(text)
        .into_iter()
        .filter(|(_, found)| found == key)
        .rev()
    {
        out.replace_range(range, with);
    }
    out
}

/// The expected error message with each of `values` that it quotes made a
/// wildcard: `repro` already matches `<PLACEHOLDER>` to anything, as it does
/// for what the scrubber took out. The error type, the library frame and the
/// rest of the message still have to match.
fn relaxed(message: &str, values: &[&str]) -> String {
    let mut values: Vec<&str> = values
        .iter()
        .copied()
        .filter(|v| v.chars().count() >= 3)
        .collect();
    // The longest first, so a value inside another does not split it.
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = message.to_string();
    for value in values {
        let mut next = String::with_capacity(out.len());
        let mut last = 0;
        for (at, _) in out.match_indices(value) {
            let end = at + value.len();
            if at < last || word(out[..at].chars().next_back()) || word(out[end..].chars().next()) {
                continue;
            }
            next.push_str(&out[last..at]);
            next.push_str(MASKED);
            last = end;
        }
        next.push_str(&out[last..]);
        out = next;
    }
    out
}

const MASKED: &str = "<MASKED>";

/// What the literal pass did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Masked {
    pub text: String,
    /// Values swapped for a neutral one and checked in the sandbox.
    pub masked: Vec<String>,
    /// The same, without quotes, to take them out of the printed error too.
    pub values: Vec<String>,
    /// Values the error needs, as written in the file.
    pub kept: Vec<String>,
    /// Candidates run.
    pub tried: usize,
}

/// Runs `judge` with the expected message relaxed for `values`, and puts the
/// message back whatever happens.
async fn relaxed_check(
    plan: &mut Plan,
    lab: &dyn Lab,
    values: &[&str],
    candidate: &str,
) -> Result<Verdict> {
    let saved = plan.signature.core_message.clone();
    plan.signature.core_message = relaxed(&saved, values);
    let verdict = check(plan, lab, candidate).await;
    plan.signature.core_message = saved;
    verdict
}

/// Swaps each string and number literal of `script` for a neutral value and
/// keeps the swap when the regression still holds: the same error type from
/// the same library frame on the failing side (the masked value itself may
/// differ in the message), and none on the fixed side. One value at a time,
/// every place it is written at once, until a pass keeps nothing: a swap that
/// sticks can free another.
pub async fn mask(plan: &mut Plan, lab: &dyn Lab, script: &str) -> Result<Masked> {
    let original: Vec<String> = literal_spots(script)
        .into_iter()
        .filter(|(_, key)| key.0 == Kind::Str)
        .map(|(_, (_, value))| value)
        .collect();
    let strings: Vec<&str> = original.iter().map(String::as_str).collect();
    let mut text = script.to_string();
    let (mut masked, mut values) = (Vec::new(), Vec::new());
    let mut ours: std::collections::HashSet<Key> = std::collections::HashSet::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut tried = 0;
    for _ in 0..MAX_PASSES {
        let mut changed = false;
        for key in keys(&text, &ours) {
            let with = placeholder(&text, key.0);
            let candidate = tidy(&substitute(&text, &key, &with));
            if candidate == text || !seen.insert(candidate.clone()) {
                continue;
            }
            tried += 1;
            if relaxed_check(plan, lab, &strings, &candidate).await? == Verdict::Holds {
                text = candidate;
                masked.push(shown(&key));
                values.push(key.1.clone());
                ours.insert((key.0, with));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let kept = keys(&text, &ours).iter().map(shown).collect();
    Ok(Masked {
        text,
        masked,
        values,
        kept,
        tried,
    })
}

/// The distinct values of `text` worth masking, in the order they appear.
fn keys(text: &str, ours: &std::collections::HashSet<Key>) -> Vec<Key> {
    let mut keys: Vec<Key> = Vec::new();
    for (_, key) in literal_spots(text) {
        if !is_neutral(&key) && !ours.contains(&key) && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

// --------------------------------------------------------------- named secrets

/// Private values the user named, and where they came from, for the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Secret {
    pub value: String,
    pub from: String,
}

impl Secret {
    /// Where it was named and its first characters, never the whole value.
    pub fn name(&self) -> String {
        let start: String = self.value.chars().take(4).collect();
        format!(
            "{} ({start}…, {} chars)",
            self.from,
            self.value.chars().count()
        )
    }
}

pub const MIN_SECRET_CHARS: usize = 4;

/// `--secret` values, then the lines of `--secrets-file`. Blank lines and
/// lines that start with `#` are skipped.
pub fn named_secrets(values: &[String], file: Option<(&Path, &str)>) -> Result<Vec<Secret>> {
    let mut secrets: Vec<Secret> = values
        .iter()
        .enumerate()
        .map(|(i, value)| Secret {
            value: value.clone(),
            from: format!("--secret #{}", i + 1),
        })
        .collect();
    if let Some((path, text)) = file {
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if !line.is_empty() && !line.starts_with('#') {
                secrets.push(Secret {
                    value: line.to_string(),
                    from: format!("{} line {}", path.display(), i + 1),
                });
            }
        }
    }
    if let Some(short) = secrets
        .iter()
        .find(|s| s.value.chars().count() < MIN_SECRET_CHARS)
    {
        anyhow::bail!(
            "{} is shorter than {MIN_SECRET_CHARS} characters; it would match ordinary code",
            short.from
        );
    }
    Ok(secrets)
}

/// The same shape without the content: letters become `x`, digits `0`, the
/// rest stays, so a value that has to parse still has the chance to.
fn shape(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_digit() {
                '0'
            } else if c.is_alphabetic() {
                'x'
            } else {
                c
            }
        })
        .collect()
}

/// What became of the named secrets.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Named {
    pub count: usize,
    /// Found in the file, masked and checked in the sandbox.
    pub masked: usize,
    /// Found in the file and needed by the error: the file cannot be shared.
    pub needed: Vec<Secret>,
    pub tried: usize,
}

/// Confirms no named secret is left in `script`. One that is left is swapped
/// for its [`shape`] everywhere, and the swap must pass the same oracle as
/// [`mask`]; if it does not, the error needs the secret, and it is reported.
pub async fn mask_secrets(
    plan: &mut Plan,
    lab: &dyn Lab,
    script: &str,
    secrets: &[Secret],
) -> Result<(String, Named)> {
    let mut text = script.to_string();
    let mut named = Named {
        count: secrets.len(),
        ..Named::default()
    };
    for secret in secrets {
        if !text.contains(&secret.value) {
            continue;
        }
        let candidate = text.replace(&secret.value, &shape(&secret.value));
        named.tried += 1;
        if relaxed_check(plan, lab, &[&secret.value], &candidate).await? == Verdict::Holds {
            text = candidate;
            named.masked += 1;
        } else {
            named.needed.push(secret.clone());
        }
    }
    Ok((text, named))
}

/// `text` with each named secret replaced, for anything printed.
pub fn redact(text: &str, secrets: &[Secret]) -> String {
    let mut values: Vec<&str> = secrets.iter().map(|s| s.value.as_str()).collect();
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    values.into_iter().fold(text.to_string(), |text, value| {
        text.replace(value, crate::scrub::SECRET)
    })
}

// ------------------------------------------------------------------ the report

#[derive(Debug)]
pub struct Report {
    pub before: usize,
    pub after: usize,
    pub tried: usize,
    /// Values the scrubber replaced in the reduced file.
    pub scrubbed: usize,
    /// False when the scrubbed file stopped reproducing and was not used.
    pub scrub_kept: bool,
    pub leaks: usize,
    /// Lines before the model's shorter answer was kept.
    pub tightened: Option<usize>,
    pub model: bool,
    pub verdict: Verdict,
    /// The literal pass; `None` when the file did not hold to start with.
    pub masks: Option<Masked>,
    /// The named secrets; `None` when none were named.
    pub named: Option<Named>,
}

impl Report {
    /// Nothing the checks know of is left: the scrub stuck, no token passes
    /// the entropy gate, the literal pass ran and left no value the error
    /// needs, and no named secret is in the file.
    pub fn nothing_left(&self) -> bool {
        self.scrub_kept
            && self.leaks == 0
            && self.masks.as_ref().is_some_and(|m| m.kept.is_empty())
            && self.named.as_ref().is_none_or(|n| n.needed.is_empty())
    }
}

fn masks_lines(masks: Option<&Masked>) -> String {
    let Some(masks) = masks else {
        return "masked   NOT RUN: the file did not hold in the sandbox\n\
                kept     every literal in the file is unchecked; read it before sharing\n"
            .into();
    };
    let kept = if masks.kept.is_empty() {
        "none: no literal is left that the error needs, so the repro needs no private value"
            .to_string()
    } else {
        format!(
            "{} literal{} load-bearing (the error needs {}); review before sharing: {}",
            masks.kept.len(),
            if masks.kept.len() == 1 {
                " is"
            } else {
                "s are"
            },
            if masks.kept.len() == 1 { "it" } else { "them" },
            masks.kept.join(", ")
        )
    };
    format!(
        "masked   {} literal{} masked and re-verified in the sandbox ({} {})\nkept     {kept}\n",
        masks.masked.len(),
        if masks.masked.len() == 1 { "" } else { "s" },
        masks.tried,
        if masks.tried == 1 { "try" } else { "tries" },
    )
}

fn named_line(named: Option<&Named>) -> String {
    let Some(named) = named else {
        return "named    none; pass --secrets-file to prove known values are gone\n".into();
    };
    if !named.needed.is_empty() {
        let names: Vec<String> = named.needed.iter().map(Secret::name).collect();
        return format!(
            "named    FAILED: the error needs {} of {} named secrets, so this file cannot be shared: {}\n",
            named.needed.len(),
            named.count,
            names.join(", ")
        );
    }
    let masked = if named.masked == 0 {
        String::new()
    } else {
        format!(
            " ({} masked here and re-verified in the sandbox)",
            named.masked
        )
    };
    format!(
        "named    {} named secret{}: none left in the file{masked}\n",
        named.count,
        if named.count == 1 { "" } else { "s" }
    )
}

fn fixed_line(plan: &Plan, verdict: Verdict) -> String {
    match (&plan.fixed, verdict) {
        (None, _) => "not checked, pass --fixed <package version> to compare".into(),
        (Some(fixed), Verdict::Holds) => format!("runs clean with {}", fixed.join(" ")),
        (Some(fixed), _) => format!("not shown to run clean with {}", fixed.join(" ")),
    }
}

pub fn check_text(plan: &Plan, file: &Path, verdict: Verdict) -> String {
    format!(
        "faultvet shrink: {}\nerror    {}\nfile     {}\nwith     {}\nin       {}\nfixed    {}\n",
        verdict.text(),
        plan.signature.core_message,
        file.display(),
        plan.packages.join(" "),
        plan.image,
        fixed_line(plan, verdict),
    )
}

pub fn report_text(plan: &Plan, file: &Path, report: &Report) -> String {
    let scrub = if report.scrub_kept {
        format!("{} values replaced, then checked again", report.scrubbed)
    } else {
        "NOT APPLIED: the scrubbed file stopped raising the error".to_string()
    };
    let model = match (report.model, report.tightened) {
        (false, _) => "not used, pass --model to try a shorter file".to_string(),
        (true, None) => "no shorter answer passed the sandbox".to_string(),
        (true, Some(from)) => format!(
            "cut {from} lines to {}, checked in the sandbox",
            report.after
        ),
    };
    let headline = if report.named.as_ref().is_some_and(|n| !n.needed.is_empty()) {
        "faultvet shrink: DO NOT SHARE, the error needs a secret you named"
    } else if report.nothing_left() {
        "faultvet shrink: the same error in fewer lines"
    } else {
        "faultvet shrink: the same error, but read the file before you share it"
    };
    format!(
        "{headline}\nerror    {}\nfile     {}\nlines    {} -> {}\nwith     {}\nin       {}\nfixed    {}\n\
         tries    {} candidates run\nscrub    {scrub}\nsecrets  {} over the entropy gate\n{}{}model    {model}\n",
        // The message from the first run, without the values masked since.
        report.masks.as_ref().map_or_else(
            || plan.signature.core_message.clone(),
            |masks| {
                let values: Vec<&str> = masks.values.iter().map(String::as_str).collect();
                relaxed(&plan.signature.core_message, &values)
            }
        ),
        file.display(),
        report.before,
        report.after,
        plan.packages.join(" "),
        plan.image,
        fixed_line(plan, report.verdict),
        report.tried,
        report.leaks,
        masks_lines(report.masks.as_ref()),
        named_line(report.named.as_ref()),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::Value;

    use super::*;
    use crate::repro::{plan, Options, Outcome};

    const SAME: &str = r#"Traceback (most recent call last):
  File "/work/repro.py", line 6, in <module>
  File "/work/site-packages/finta/finta.py", line 1002, in KAMA
    for s, ma, price in zip(sc.iteritems(), sma.shift().iteritems(), ohlc[column].iteritems()):
  File "/work/site-packages/pandas/core/generic.py", line 6204, in __getattr__
    return object.__getattribute__(self, name)
AttributeError: 'Series' object has no attribute 'iteritems'
"#;

    fn the_plan(fixed: bool) -> Plan {
        plan(&Options {
            stderr: SAME.into(),
            packages: vec!["pandas==2.2.0".into(), "finta==1.3".into()],
            fixed: if fixed {
                vec!["pandas==1.5.3".into()]
            } else {
                vec![]
            },
            ..Options::default()
        })
        .unwrap()
    }

    /// `KAMA` fails with the new pandas and works with the old one, unless the
    /// script says `always`.
    struct Fake(Mutex<Vec<bool>>);
    #[async_trait]
    impl Lab for Fake {
        async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
            self.0.lock().unwrap().push(fixed);
            let fails = script.contains("KAMA") && (!fixed || script.contains("always"));
            Ok(Outcome {
                code: i32::from(fails),
                output: if fails { SAME.into() } else { String::new() },
            })
        }
    }

    #[tokio::test]
    async fn the_oracle_needs_both_sides() {
        let plan = the_plan(true);
        let lab = Fake(Mutex::default());
        assert_eq!(
            check(&plan, &lab, "TA.KAMA(df)").await.unwrap(),
            Verdict::Holds
        );
        assert_eq!(*lab.0.lock().unwrap(), [false, true]);
        assert_eq!(
            check(&plan, &lab, "TA.KAMA(df) # always").await.unwrap(),
            Verdict::FixedFails
        );
        lab.0.lock().unwrap().clear();
        assert_eq!(
            check(&plan, &lab, "TA.SMA(df)").await.unwrap(),
            Verdict::Gone
        );
        // The fixed side is not run when the failing side did not match.
        assert_eq!(*lab.0.lock().unwrap(), [false]);
        let fake =
            "TA.KAMA(df)\nraise AttributeError(\"'Series' object has no attribute 'iteritems'\")";
        assert!(matches!(
            check(&plan, &lab, fake).await.unwrap(),
            Verdict::Faked(_)
        ));
        // Without --fixed the failing side decides.
        let plan = the_plan(false);
        assert_eq!(
            check(&plan, &lab, "TA.KAMA(df) # always").await.unwrap(),
            Verdict::Holds
        );
    }

    #[test]
    fn the_reducer_keeps_only_what_the_predicate_needs() {
        let source = "import os\nTOKEN = \"FAKE_TOKEN_1234567890abcd\"\n\ndef helper(a, b):\n    print(a)\n    return a + b\n\nrows = [1, 2, 3, 4]\nhelper(1, 2)\nboom(rows[0])\n";
        let reduced = reduce(
            source,
            |c| Ok(c.contains("boom(") && c.contains("rows = [")),
        )
        .unwrap();
        assert!(reduced.text.contains("boom("), "{}", reduced.text);
        assert!(!reduced.text.contains("FAKE_TOKEN"), "{}", reduced.text);
        assert!(!reduced.text.contains("helper"), "{}", reduced.text);
        let kept = reduced.text.lines().filter(|l| !l.trim().is_empty());
        assert_eq!(kept.count(), 2, "{}", reduced.text);
        assert!(reduced.tried > 0);
    }

    #[test]
    fn items_can_go_without_their_commas() {
        assert_eq!(
            commas("f(, a, , b)\nx = [\n    ,\n    {, 'k': 1, },\n]\ns = ', ,'\n"),
            "f( a,  b)\nx = [\n    \n    { 'k': 1, },\n]\ns = ', ,'\n"
        );
        // Rows of data go when the error does not need them.
        let rows: String = (0..20)
            .map(|i| format!("    {{\"close\": {i}.5, \"v\": 1}},\n"))
            .collect();
        let source = format!("rows = [\n{rows}]\nboom(rows)\n");
        let reduced = reduce(&source, |c| {
            let parses = !tree_sitter_parse_error(c);
            Ok(parses && c.contains("boom(rows)") && c.contains("\"close\""))
        })
        .unwrap();
        assert!(
            reduced.text.matches("close").count() == 1,
            "{}",
            reduced.text
        );
        assert!(!tree_sitter_parse_error(&reduced.text), "{}", reduced.text);
    }

    fn tree_sitter_parse_error(source: &str) -> bool {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        parser.parse(source, None).unwrap().root_node().has_error()
    }

    #[test]
    fn a_pass_that_changes_nothing_ends_it() {
        let source = "class Config:\n    pass\n\nboom(\"\")\n";
        let reduced = reduce(source, |c| Ok(c.contains("boom("))).unwrap();
        assert_eq!(tidy(&reduced.text), "boom()\n");
    }

    #[test]
    fn a_failing_sandbox_stops_the_reduction() {
        let error = reduce("a = 1\nb = 2\n", |_| Err(io::Error::other("docker died"))).unwrap_err();
        assert!(error.to_string().contains("docker died"), "{error}");
    }

    #[test]
    fn leaks_are_counted_anywhere_in_the_file() {
        assert_eq!(
            leaks("x = f('ghp_Zq8Lr2Vt6Yw1Nc4Hb7Kd9Mf3Sj5Px0Qa')"),
            ["ghp_Zq8Lr2Vt6Yw1Nc4Hb7Kd9Mf3Sj5Px0Qa"]
        );
        assert!(leaks("TA.KAMA(df, period=10)\nprint('configuration_manager_v2')").is_empty());
        assert_eq!(tidy("a\n\n\n\nb   \n\n"), "a\nb\n");
    }

    struct Answers(Mutex<Vec<&'static str>>);
    #[async_trait]
    impl Model for Answers {
        async fn ask(&self, _: &[Value]) -> Result<String> {
            Ok(format!(
                "```python\n{}\n```",
                self.0.lock().unwrap().remove(0)
            ))
        }
    }

    #[tokio::test]
    async fn the_model_only_wins_when_the_oracle_agrees() {
        let mut plan = the_plan(true);
        let prompt = plan.prompt.clone();
        let lab = Fake(Mutex::default());
        let long = "import pandas as pd\nfrom finta import TA\ndf = pd.DataFrame()\nTA.KAMA(df, period=10)\n";
        // Shorter but the error is gone, then shorter and fails when fixed:
        // neither is kept.
        let model = Answers(Mutex::new(vec!["TA.SMA(df)"; crate::repro::MAX_TRIES]));
        assert_eq!(tighten(&mut plan, &model, &lab, long).await.unwrap(), None);
        let model = Answers(Mutex::new(vec!["TA.KAMA(df) # always"]));
        assert_eq!(tighten(&mut plan, &model, &lab, long).await.unwrap(), None);
        // Longer is not kept either.
        let model = Answers(Mutex::new(vec![
            "import pandas as pd\nfrom finta import TA\n# a long comment that adds bytes\ndf = pd.DataFrame()\nTA.KAMA(df, period=10)",
        ]));
        assert_eq!(tighten(&mut plan, &model, &lab, long).await.unwrap(), None);
        let model = Answers(Mutex::new(vec!["from finta import TA\nTA.KAMA(df)"]));
        assert_eq!(
            tighten(&mut plan, &model, &lab, long)
                .await
                .unwrap()
                .as_deref(),
            Some("from finta import TA\nTA.KAMA(df)\n")
        );
        // The plan is left as it was.
        assert_eq!(plan.prompt, prompt);
    }

    #[test]
    fn literals_are_found_by_the_grammar() {
        let source =
            "x = f(\"SEC1\", 'two', 30, 1.5, 2j)\ny = f\"id {x} of SEC2\"\n# \"not a literal\"\n";
        let values: Vec<Key> = literal_spots(source).into_iter().map(|(_, k)| k).collect();
        assert_eq!(
            values,
            [
                (Kind::Str, "SEC1".into()),
                (Kind::Str, "two".into()),
                (Kind::Int, "30".into()),
                (Kind::Float, "1.5".into()),
                (Kind::Str, "id ".into()),
                (Kind::Str, " of SEC2".into()),
            ]
        );
        assert!(is_neutral(&(Kind::Int, "7".into())));
        assert!(is_neutral(&(Kind::Float, "0.00".into())));
        assert!(is_neutral(&(Kind::Str, "<SECRET>".into())));
        assert!(!is_neutral(&(Kind::Int, "30".into())));
        // Every place a value is written, at once; a new name per value.
        let twice = "d = {\"k1\": 1}\nd[\"k1\"]\nd[\"a\"]\n";
        let with = placeholder(twice, Kind::Str);
        assert_eq!(with, "b");
        assert_eq!(
            substitute(twice, &(Kind::Str, "k1".into()), &with),
            "d = {\"b\": 1}\nd[\"b\"]\nd[\"a\"]\n"
        );
    }

    #[test]
    fn the_message_may_differ_only_in_a_masked_value() {
        assert_eq!(
            relaxed(
                "ValueError: invalid literal for int() with base 10: 'SEC900x'",
                &["SEC900x", "a"]
            ),
            "ValueError: invalid literal for int() with base 10: '<MASKED>'"
        );
        // Whole words only, and values too short to tell apart are left.
        assert_eq!(
            relaxed("no attribute 'iteritems'", &["item", "no"]),
            "no attribute 'iteritems'"
        );
    }

    /// Finta's error, but only while the script names the `"close"` column.
    struct NeedsClose;
    #[async_trait]
    impl Lab for NeedsClose {
        async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
            let fails = !fixed && script.contains("TA.KAMA") && script.contains("\"close\"");
            Ok(Outcome {
                code: i32::from(fails),
                output: if fails { SAME.into() } else { String::new() },
            })
        }
    }

    #[tokio::test]
    async fn literals_the_error_does_not_need_are_masked() {
        let mut plan = the_plan(true);
        let script = "TOKEN = \"SEC003-05cdb3a2\"\nrows = make(\"close\", 30, TOKEN, 100.5, 7)\ndf = frame(rows, \"close\")\nTA.KAMA(df, note=f\"desk {TOKEN} SEC004\")\n";
        let masks = mask(&mut plan, &NeedsClose, script).await.unwrap();
        assert_eq!(
            masks.masked,
            [
                "\"SEC003-05cdb3a2\"",
                "30",
                "100.5",
                "\"desk \"",
                "\" SEC004\""
            ]
        );
        assert_eq!(masks.kept, ["\"close\""]);
        assert!(!masks.text.contains("SEC"), "{}", masks.text);
        assert!(
            masks.text.contains("make(\"close\", 0, TOKEN, 0.0, 7)"),
            "{}",
            masks.text
        );
        // Six in the first pass; "close" once more in the second, since the
        // file changed around it; then nothing changes and it stops.
        assert_eq!(masks.tried, 7);
        assert_eq!(
            check(&plan, &NeedsClose, &masks.text).await.unwrap(),
            Verdict::Holds
        );
    }

    /// `int()` in a library on the first string: the value is in the message.
    struct Parses;
    fn parse_error(value: &str) -> String {
        format!(
            "Traceback (most recent call last):\n  File \"/work/repro.py\", line 2, in <module>\n  File \"/work/site-packages/desk/ids.py\", line 9, in parse\n    return int(raw)\nValueError: invalid literal for int() with base 10: '{value}'\n"
        )
    }
    #[async_trait]
    impl Lab for Parses {
        async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
            let value = script.split('"').nth(1).unwrap_or_default();
            // Load-bearing when the value has to look like an account: the
            // error only comes for values with a dash.
            let fails = !fixed && value.contains('-');
            Ok(Outcome {
                code: i32::from(fails),
                output: if fails {
                    parse_error(value)
                } else {
                    String::new()
                },
            })
        }
    }

    fn parse_plan(value: &str) -> Plan {
        plan(&Options {
            stderr: parse_error(value),
            packages: vec!["desk==2.0".into()],
            fixed: vec!["desk==1.0".into()],
            ..Options::default()
        })
        .unwrap()
    }

    #[tokio::test]
    async fn a_value_in_the_message_is_masked_when_its_shape_is_enough() {
        // Without the relaxed message the swapped value counts as another error.
        let mut plan = parse_plan("SEC9-7f3a");
        assert!(!same_error(&plan, &parse_error("xxx0-0x0x")));
        let script = "from desk import ids\nids.parse(\"SEC9-7f3a\")\n";
        // "a" has no dash: the error needs the value, and says so.
        let masks = mask(&mut plan, &Parses, script).await.unwrap();
        assert_eq!(masks.kept, ["\"SEC9-7f3a\""]);
        assert!(masks.masked.is_empty());
        assert_eq!(masks.text, script);
        // Named, its shape is tried, which keeps the dash: masked and checked.
        let secrets = named_secrets(&["SEC9-7f3a".into()], None).unwrap();
        let (text, named) = mask_secrets(&mut plan, &Parses, script, &secrets)
            .await
            .unwrap();
        assert_eq!(text, "from desk import ids\nids.parse(\"xxx0-0x0x\")\n");
        assert_eq!((named.masked, named.needed.len()), (1, 0));
        // The plan's message is put back.
        assert!(plan.signature.core_message.contains("SEC9-7f3a"));
    }

    #[tokio::test]
    async fn a_named_secret_the_error_needs_fails_the_run() {
        /// Only this exact account raises.
        struct Exact;
        #[async_trait]
        impl Lab for Exact {
            async fn run(&self, fixed: bool, script: &str) -> Result<Outcome> {
                let fails = !fixed && script.contains("\"SEC9-7f3a\"");
                Ok(Outcome {
                    code: i32::from(fails),
                    output: if fails {
                        parse_error("SEC9-7f3a")
                    } else {
                        String::new()
                    },
                })
            }
        }
        let mut plan = parse_plan("SEC9-7f3a");
        let script = "from desk import ids\nids.parse(\"SEC9-7f3a\")\n";
        let secrets = named_secrets(
            &["SEC9-7f3a".into()],
            Some((Path::new("vault.txt"), "# comment\n\nnot-in-the-file\n")),
        )
        .unwrap();
        assert_eq!(secrets.len(), 2);
        let (text, named) = mask_secrets(&mut plan, &Exact, script, &secrets)
            .await
            .unwrap();
        assert_eq!(text, script);
        assert_eq!(named.needed, [secrets[0].clone()]);
        assert_eq!(named.masked, 0);
        let line = named_line(Some(&named));
        assert!(line.contains("FAILED"), "{line}");
        assert!(line.contains("--secret #1 (SEC9…, 9 chars)"), "{line}");
        assert!(!line.contains("SEC9-7f3a"), "{line}");
        assert_eq!(secrets[1].from, "vault.txt line 3");
        assert_eq!(redact("error 'SEC9-7f3a'", &secrets), "error '<SECRET>'");
        assert!(named_secrets(&["abc".into()], None).is_err());
    }

    #[test]
    fn the_report_only_says_safe_when_every_check_agrees() {
        let plan = the_plan(true);
        let report = |kept: Vec<String>, named: Option<Named>| Report {
            before: 92,
            after: 6,
            tried: 10,
            scrubbed: 0,
            scrub_kept: true,
            leaks: 0,
            tightened: None,
            model: false,
            verdict: Verdict::Holds,
            masks: Some(Masked {
                masked: vec!["\"SEC1\"".into()],
                values: vec!["iteritems".into()],
                kept,
                ..Masked::default()
            }),
            named,
        };
        let safe = report_text(&plan, Path::new("out.py"), &report(vec![], None));
        assert!(safe.contains("no attribute '<MASKED>'"), "{safe}");
        assert!(
            safe.starts_with("faultvet shrink: the same error in fewer lines"),
            "{safe}"
        );
        assert!(safe.contains("the repro needs no private value"), "{safe}");
        let kept = report_text(
            &plan,
            Path::new("out.py"),
            &report(vec!["\"close\"".into()], None),
        );
        assert!(kept.contains("read the file before you share it"), "{kept}");
        assert!(kept.contains("1 literal is load-bearing"), "{kept}");
        assert!(kept.contains("review before sharing: \"close\""), "{kept}");
        let needed = Named {
            count: 1,
            needed: vec![Secret {
                value: "SEC9-7f3a".into(),
                from: "--secret #1".into(),
            }],
            ..Named::default()
        };
        let failed = report_text(&plan, Path::new("out.py"), &report(vec![], Some(needed)));
        assert!(
            failed.starts_with("faultvet shrink: DO NOT SHARE"),
            "{failed}"
        );
        let unmasked = Report {
            masks: None,
            ..report(vec![], None)
        };
        assert!(!unmasked.nothing_left());
    }
}
