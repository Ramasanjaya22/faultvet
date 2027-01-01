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
    let mut parser = tree_sitter::Parser::new();
    let tree = parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .ok()
        .and_then(|()| parser.parse(source, None));
    let Some(tree) = tree else {
        return source.to_string();
    };
    let mut drop = Vec::new();
    let mut previous = "";
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        if node.child_count() == 0 && node.kind() != "comment" {
            if node.kind() == "," && matches!(previous, "," | "(" | "[" | "{") {
                drop.push(node.byte_range());
            }
            previous = node.kind();
        }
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
    let mut out = source.to_string();
    for range in drop.into_iter().rev() {
        out.replace_range(range, "");
    }
    out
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
    let headline = if report.scrub_kept && report.leaks == 0 {
        "faultvet shrink: the same error in fewer lines"
    } else {
        "faultvet shrink: the same error, but read the file before you share it"
    };
    format!(
        "{headline}\nerror    {}\nfile     {}\nlines    {} -> {}\nwith     {}\nin       {}\nfixed    {}\n\
         tries    {} candidates run\nscrub    {scrub}\nsecrets  {} over the entropy gate\nmodel    {model}\n",
        plan.signature.core_message,
        file.display(),
        report.before,
        report.after,
        plan.packages.join(" "),
        plan.image,
        fixed_line(plan, report.verdict),
        report.tried,
        report.leaks,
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
}
