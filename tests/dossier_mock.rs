//! Fan-out, dossier and report against a mock provider. No network.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use faultvet::dossier::{self, Dossier, EvidenceTier, SignalStrength};
use faultvet::output::{self, estimate_tokens, Report};
use faultvet::pipeline::{self, Request, SearchError};
use faultvet::scrub::Scrubber;
use faultvet::search::{exa, Lane, LaneResult, SearchHit, SearchProvider, SearchQuery};
use serde_json::{json, Value};

const LOG: &str = include_str!("fixtures/node_missing.txt");
const LONG: Duration = Duration::from_secs(5);

#[derive(Clone)]
enum Behaviour {
    Hits(Vec<SearchHit>),
    Slow(Duration, Vec<SearchHit>),
    Fail(&'static str),
}

struct Mock {
    issues: Behaviour,
    changes: Behaviour,
    ecosystem: Behaviour,
    seen: Mutex<Vec<SearchQuery>>,
}

impl Mock {
    fn new(issues: Behaviour, changes: Behaviour, ecosystem: Behaviour) -> Self {
        Self {
            issues,
            changes,
            ecosystem,
            seen: Mutex::new(Vec::new()),
        }
    }

    fn hits(issues: Vec<SearchHit>, changes: Vec<SearchHit>, ecosystem: Vec<SearchHit>) -> Self {
        Self::new(
            Behaviour::Hits(issues),
            Behaviour::Hits(changes),
            Behaviour::Hits(ecosystem),
        )
    }
}

#[async_trait]
impl SearchProvider for Mock {
    fn name(&self) -> &'static str {
        "mock"
    }

    async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>> {
        self.seen.lock().unwrap().push(query.clone());
        let behaviour = match query.lane {
            Lane::Issues => &self.issues,
            Lane::Changes => &self.changes,
            Lane::Ecosystem => &self.ecosystem,
        };
        match behaviour.clone() {
            Behaviour::Hits(hits) => Ok(hits),
            Behaviour::Slow(delay, hits) => {
                tokio::time::sleep(delay).await;
                Ok(hits)
            }
            Behaviour::Fail(why) => Err(anyhow!(why)),
        }
    }
}

fn hit(url: &str, title: &str, highlight: &str) -> SearchHit {
    SearchHit {
        title: title.into(),
        url: url.into(),
        published_date: Some("2024-03-05T10:11:12.000Z".into()),
        highlights: vec![highlight.into()],
    }
}

/// Names the package and the code, so it is direct wherever it is from.
fn direct(url: &str) -> SearchHit {
    hit(
        url,
        "zod: ERR_MODULE_NOT_FOUND after upgrade",
        "Cannot find package 'zod' imported from index.mjs (ERR_MODULE_NOT_FOUND)",
    )
}

fn unrelated() -> SearchHit {
    hit(
        "https://github.com/acme/gardening/issues/1",
        "Tomatoes",
        "Water them daily.",
    )
}

fn report(max_tokens: usize) -> Report {
    let request = Request {
        stderr: LOG.into(),
        max_tokens,
        ..Request::default()
    };
    pipeline::prepare(&request, Scrubber::new()).unwrap()
}

fn deep_report(max_tokens: usize) -> Report {
    let request = Request {
        stderr: LOG.into(),
        max_tokens,
        deep: true,
        ..Request::default()
    };
    pipeline::prepare(&request, Scrubber::new()).unwrap()
}

/// Tests of the opt-in three-lane fan-out. Adaptive tests use `report`.
async fn run_deep(mock: &Mock) -> (Report, Dossier) {
    let report = deep_report(1200);
    let dossier = pipeline::investigate(&report, mock, LONG).await.unwrap();
    (report, dossier)
}

#[tokio::test]
async fn empty_hits_with_a_failed_lane_report_unknown_upstream_status() {
    let mock = Mock::new(
        Behaviour::Fail("Exa returned HTTP 500"),
        Behaviour::Hits(vec![]),
        Behaviour::Hits(vec![]),
    );
    let report = report(1200);
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert_eq!(dossier.signal_strength, SignalStrength::None);
    assert_eq!(dossier.lane_failures.len(), 1);

    let markdown = faultvet::output::markdown(&report, &dossier);
    assert!(
        markdown.contains("Upstream status is unknown"),
        "{markdown}"
    );
    assert!(!markdown.contains("No matching upstream"), "{markdown}");
    let json: Value = serde_json::from_str(&faultvet::output::json(&report, &dossier)).unwrap();
    let note = json["note"].as_str().unwrap();
    assert!(note.contains("unknown"), "{note}");
    assert!(!note.contains("Treat as a local"), "{note}");
    assert_eq!(json["lane_failures"].as_array().unwrap().len(), 1);

    let mut compact = report;
    compact.max_tokens = 200;
    compact.signature.core_message = "long traceback detail ".repeat(100);
    let markdown = faultvet::output::markdown(&compact, &dossier);
    assert!(markdown.contains("Search incomplete"), "{markdown}");
}

#[tokio::test]
async fn adaptive_stops_after_a_strong_first_lane_and_escalates_after_weak() {
    let mock = Mock::hits(
        vec![direct("https://github.com/colinhacks/zod/issues/7")],
        vec![],
        vec![],
    );
    let strong = report(1200);
    let dossier = pipeline::investigate(&strong, &mock, LONG).await.unwrap();
    {
        let seen = mock.seen.lock().unwrap();
        assert_eq!(dossier.signal_strength, SignalStrength::Strong);
        assert_eq!(dossier.api_calls, 1);
        assert_eq!(dossier.lanes_executed, [Lane::Issues]);
        assert_eq!(seen.len(), 1);
        assert!(seen[0].query.contains("issue"));
        assert!(seen[0].query.contains("pull request"));
        assert!(seen[0].query.contains("release"));
    }

    let mock = Mock::hits(
        vec![unrelated()],
        vec![],
        vec![direct("https://nodejs.org/api/errors.html")],
    );
    let weak = report(1200);
    let dossier = pipeline::investigate(&weak, &mock, LONG).await.unwrap();
    let seen = mock.seen.lock().unwrap();
    assert_eq!(dossier.api_calls, 2);
    assert_eq!(dossier.lanes_executed, [Lane::Issues, Lane::Ecosystem]);
    assert_eq!(seen.len(), 2);
}

#[tokio::test]
async fn local_only_signatures_make_zero_calls_and_a_429_is_not_retried() {
    let mock = Mock::hits(
        vec![direct("https://github.com/a/b/issues/1")],
        vec![],
        vec![],
    );
    let local_only = pipeline::prepare(
        &Request {
            stderr: "SyntaxError: Unexpected token 'export'\n".into(),
            ..Request::default()
        },
        Scrubber::new(),
    )
    .unwrap();
    let dossier = pipeline::investigate(&local_only, &mock, LONG)
        .await
        .unwrap();
    assert!(dossier.short_circuited);
    assert_eq!(dossier.signal_strength, SignalStrength::None);
    assert_eq!(dossier.api_calls, 0);
    assert!(mock.seen.lock().unwrap().is_empty());

    let mock = Mock::new(
        Behaviour::Fail("Exa returned HTTP 429 (rate limited, retry shortly)"),
        Behaviour::Hits(vec![]),
        Behaviour::Hits(vec![]),
    );
    let error = pipeline::investigate(&report(1200), &mock, LONG)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("429"), "{error}");
    let seen = mock.seen.lock().unwrap();
    assert_eq!(
        seen.len(),
        1,
        "one rate-limited request, no retry or escalation"
    );
    assert_eq!(
        seen.iter()
            .filter(|query| query.lane == Lane::Issues)
            .count(),
        1,
        "the rate-limited request ran exactly once"
    );
}

#[test]
fn python_attribute_and_key_errors_are_not_local_only_without_a_package() {
    for stderr in [
        "Traceback (most recent call last):\n  File \"app.py\", line 1, in <module>\n    value.split()\nAttributeError: 'NoneType' object has no attribute 'split'\n",
        "Traceback (most recent call last):\n  File \"app.py\", line 1, in <module>\n    mapping['missing']\nKeyError: 'missing'\n",
    ] {
        let report = pipeline::prepare(
            &Request { stderr: stderr.into(), ..Request::default() },
            Scrubber::new(),
        ).unwrap();
        assert!(!report.short_circuited);
        assert_eq!(report.queries.len(), 2, "{report:?}");
    }
}

#[test]
fn an_export_only_node_error_uses_the_ts_distiller() {
    let signature = faultvet::distill::distill(
        "SyntaxError: The requested module 'chalk' does not provide an export named 'default'\n",
        Some(faultvet::distill::LangHint::Auto),
        None,
    );
    assert_eq!(signature.language, faultvet::distill::Language::JsTs);
    assert_eq!(signature.upstream_targets[0].name, "chalk");
}

#[test]
fn a_dependency_type_error_without_a_resolved_package_is_searched() {
    let mut signature = report(1200).signature;
    signature.error_code = Some("TS2345".into());
    signature.upstream_targets.clear();
    signature.has_third_party_frame = true;
    assert!(!faultvet::search::is_local_only(&signature));
}

#[test]
fn release_delta_requires_the_matching_repository_not_a_substring() {
    let mut signature = report(1200).signature;
    let mut target = faultvet::distill::TargetLib::new("pydantic");
    target.version = Some("1.10.0".into());
    signature.upstream_targets = vec![target];
    for (repo, expected) in [
        ("pydantic", Some("1.10.0 -> 2.27.0")),
        ("pydantic-core", None),
    ] {
        let result = LaneResult {
            lane: Lane::Changes,
            outcome: Ok(vec![hit(
                &format!("https://github.com/samuelcolvin/{repo}/releases/tag/v2.27.0"),
                "pydantic release notes",
                "pydantic ERR_MODULE_NOT_FOUND release notes",
            )]),
        };
        let dossier = dossier::build(&signature, vec![result], &Scrubber::new());
        assert_eq!(dossier.evidence.len(), 1);
        assert_eq!(dossier.evidence[0].semver_delta.as_deref(), expected);
    }
}

#[test]
fn release_deltas_are_forward_semver_facts_not_fix_verdicts() {
    for (local, listed, expected) in [
        ("1.2.3", "v1.2.4", Some("1.2.3 -> 1.2.4")),
        ("1.2.3", "1.2.3", None),
        ("1.2.3", "1.2.2", None),
        (
            "1.2.3-beta.2",
            "1.2.3-beta.10",
            Some("1.2.3-beta.2 -> 1.2.3-beta.10"),
        ),
        ("1.2.3-beta.10", "1.2.3", Some("1.2.3-beta.10 -> 1.2.3")),
        ("1.2.3", "v1.2", None),
        ("1.2.3", "not-a-version", None),
    ] {
        assert_eq!(
            dossier::parse_semver_delta(local, listed),
            expected.map(str::to_string)
        );
    }
}

#[tokio::test]
async fn an_issue_release_url_reports_a_local_version_delta() {
    let root = std::env::temp_dir().join(format!("faultvet-release-{}", std::process::id()));
    let project = root.join("sample_app");
    std::fs::create_dir_all(project.join("node_modules/zod")).unwrap();
    std::fs::write(
        project.join("node_modules/zod/package.json"),
        r#"{"name":"zod","version":"3.22.4"}"#,
    )
    .unwrap();
    let report = pipeline::prepare(
        &Request {
            stderr: LOG.into(),
            cwd: Some(project),
            deep: true,
            ..Request::default()
        },
        Scrubber::new(),
    )
    .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let mock = Mock::hits(
        vec![],
        vec![direct(
            "https://github.com/colinhacks/zod/releases/tag/v3.23.0",
        )],
        vec![],
    );
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert_eq!(
        dossier.evidence[0].semver_delta.as_deref(),
        Some("3.22.4 -> 3.23.0")
    );
    assert!(output::markdown(&report, &dossier).contains("3.22.4 -> 3.23.0"));
}
#[tokio::test]
async fn three_lanes_run_at_once_with_clean_queries() {
    let slow = Behaviour::Slow(Duration::from_millis(300), vec![]);
    let mock = Mock::new(slow.clone(), slow.clone(), slow);
    // Only the fan-out is timed; local preparation is not what this checks.
    let report = deep_report(1200);
    let started = Instant::now();
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(800),
        "not concurrent"
    );
    assert_eq!(dossier.api_calls, 3);

    let seen = mock.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    for query in seen.iter() {
        assert!(query.query.contains("zod"), "{}", query.query);
        for leak in ["jdoe", "/home", "acme"] {
            assert!(!query.query.contains(leak), "{}", query.query);
        }
    }
    let domains = |lane| {
        seen.iter()
            .find(|q| q.lane == lane)
            .unwrap()
            .include_domains
            .clone()
    };
    assert_eq!(domains(Lane::Issues), ["github.com"]);
    assert_eq!(domains(Lane::Changes), ["github.com"]);
    assert!(domains(Lane::Ecosystem).contains(&"nodejs.org".to_string()));
}

#[tokio::test]
async fn a_slow_lane_is_dropped_and_reported() {
    let mock = Mock::new(
        Behaviour::Hits(vec![direct("https://github.com/colinhacks/zod/issues/7")]),
        Behaviour::Slow(Duration::from_secs(30), vec![]),
        Behaviour::Fail("HTTP 500"),
    );
    let report = deep_report(1200);
    let dossier = pipeline::investigate(&report, &mock, Duration::from_millis(100))
        .await
        .unwrap();
    assert_eq!(dossier.signal_strength, SignalStrength::Strong);
    assert_eq!(dossier.lane_failures.len(), 2);
    let text = output::markdown(&report, &dossier);
    assert!(text.contains("Search incomplete"), "{text}");
    assert!(text.contains("changes (timed out"), "{text}");
    assert!(text.contains("ecosystem (HTTP 500)"), "{text}");
}

#[tokio::test]
async fn every_lane_failing_is_an_error_not_an_empty_signal() {
    let fail = Behaviour::Fail("HTTP 401");
    let mock = Mock::new(fail.clone(), fail.clone(), fail);
    let error = pipeline::investigate(&report(1200), &mock, LONG)
        .await
        .unwrap_err();
    assert!(matches!(error, SearchError::AllLanesFailed(_)));
    assert!(error.to_string().contains("HTTP 401"));
}

#[tokio::test]
async fn strong_needs_an_issue_pr_or_release_that_names_package_and_error() {
    for url in [
        "https://github.com/colinhacks/zod/issues/1",
        "https://github.com/colinhacks/zod/discussions/2",
        "https://github.com/colinhacks/zod/pull/3",
        "https://github.com/colinhacks/zod/releases/tag/v3.23.0",
    ] {
        let mock = Mock::hits(vec![direct(url)], vec![], vec![]);
        let (_, dossier) = run_deep(&mock).await;
        assert_eq!(dossier.signal_strength, SignalStrength::Strong, "{url}");
    }
}

#[tokio::test]
async fn lower_tiers_and_tangential_hits_are_weak() {
    let forum = direct("https://stackoverflow.com/questions/1/zod-missing");
    let docs = direct("https://nodejs.org/api/errors.html");
    let other_package = hit(
        "https://github.com/a/b/issues/1",
        "ERR_MODULE_NOT_FOUND for lodash",
        "Cannot find package 'lodash'",
    );
    let package_only = hit(
        "https://github.com/colinhacks/zod/issues/9",
        "zod: slow type inference",
        "Editor hangs on large schemas.",
    );
    for hits in [
        vec![forum],
        vec![docs],
        vec![other_package],
        vec![package_only],
    ] {
        let (_, dossier) = run_deep(&Mock::hits(hits, vec![], vec![])).await;
        assert_eq!(dossier.signal_strength, SignalStrength::Weak, "{dossier:?}");
    }
}

/// The dossier for one log against one issue hit.
async fn judge(log: &str, hit: SearchHit) -> Dossier {
    let request = Request {
        stderr: log.into(),
        // Preserve this test's full-lane dossier input. In normal adaptive
        // mode a global TypeScript diagnostic is an intentional pre-wire skip.
        deep: true,
        ..Request::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    let mock = Mock::hits(vec![hit], vec![], vec![]);
    pipeline::investigate(&report, &mock, LONG).await.unwrap()
}

#[tokio::test]
async fn a_shared_docs_link_is_not_a_shared_error() {
    let log = "Error: Minified React error #418; visit https://react.dev/errors/418 for the full \
               message\n    at Ko (/srv/app/node_modules/react-dom/cjs/react-dom.min.js:1:1)\n";
    let typo = hit(
        "https://github.com/facebook/react/issues/1",
        "Docs typo",
        "react-dom: the sidebar link https://react.dev/errors/418 gives the full page a wrong \
         message",
    );
    let dossier = judge(log, typo).await;
    assert_eq!(dossier.signal_strength, SignalStrength::Weak, "{dossier:?}");

    let real = hit(
        "https://github.com/facebook/react/issues/2",
        "react-dom: Minified React error #418 on hydration",
        "Minified React error #418 appears after upgrading react-dom.",
    );
    let dossier = judge(log, real).await;
    assert_eq!(
        dossier.signal_strength,
        SignalStrength::Strong,
        "{dossier:?}"
    );
}

#[tokio::test]
async fn a_specific_code_is_enough_when_no_package_is_named() {
    let log = "src/a.ts(1,1): error TS2589: Type instantiation is excessively deep and possibly \
               infinite.\n";
    let exact = hit(
        "https://github.com/microsoft/TypeScript/issues/1",
        "TS2589 on a recursive type",
        "error TS2589: Type instantiation is excessively deep and possibly infinite.",
    );
    let dossier = judge(log, exact).await;
    assert_eq!(
        dossier.signal_strength,
        SignalStrength::Strong,
        "{dossier:?}"
    );

    // A generic class alone never makes a named package's matching page STRONG.
    let dossier = judge(
        "TypeError: unsupported platform\n    at /srv/app/node_modules/zod/x.js:1:1\n",
        hit(
            "https://github.com/colinhacks/zod/issues/9",
            "zod TypeError",
            "zod raises TypeError on this platform.",
        ),
    )
    .await;
    assert_eq!(dossier.signal_strength, SignalStrength::Weak, "{dossier:?}");

    // Words alone stay weak without a package.
    let log = "TypeError: cannot read property of undefined while rendering the sidebar\n";
    let similar = hit(
        "https://github.com/a/b/issues/1",
        "TypeError in sidebar",
        "TypeError: cannot read property of undefined while rendering the sidebar",
    );
    let dossier = judge(log, similar).await;
    assert_eq!(dossier.signal_strength, SignalStrength::Weak, "{dossier:?}");
}

#[tokio::test]
async fn issue_page_metadata_is_not_shown_as_a_comment() {
    let inline = hit(
        "https://github.com/colinhacks/zod/issues/5",
        "zod: ERR_MODULE_NOT_FOUND",
        "- State: closed (completed) - Author: @octocat - Created: 2024-03-05T10:11:12Z \
         - Updated: 2024-03-06 09:00:00 UTC - Repository: colinhacks/zod - Number: #5 \
         Cannot find package 'zod' (ERR_MODULE_NOT_FOUND)",
    );
    let listed = hit(
        "https://github.com/colinhacks/zod/issues/6",
        "zod: ERR_MODULE_NOT_FOUND again",
        "- State: open\n- Author: dependabot[bot]\n- Number: 6\n",
    );
    let mock = Mock::hits(vec![inline, listed], vec![], vec![]);
    let (_, dossier) = run_deep(&mock).await;
    let shown: Vec<&String> = dossier
        .evidence
        .iter()
        .flat_map(|e| &e.scrubbed_highlights)
        .collect();
    assert_eq!(
        shown,
        ["Cannot find package 'zod' (ERR_MODULE_NOT_FOUND)"],
        "{dossier:?}"
    );
}

#[tokio::test]
async fn nothing_relevant_is_none_and_says_so() {
    let mock = Mock::hits(vec![unrelated()], vec![], vec![]);
    let (report, dossier) = run_deep(&mock).await;
    assert_eq!(dossier.signal_strength, SignalStrength::None);
    assert!(dossier.evidence.is_empty());
    let text = output::markdown(&report, &dossier);
    assert!(text.contains("upstream NONE: 0 matching pages from 3 searches\n"));
    assert!(text.contains(
        "No matching upstream issues, PRs, or releases found. Treat as a local code or configuration issue."
    ));
    assert!(!text.contains("Tomatoes"));
}

#[tokio::test]
async fn report_has_the_promised_shape() {
    let mock = Mock::hits(
        vec![direct("https://github.com/colinhacks/zod/issues/7")],
        vec![direct("https://github.com/colinhacks/zod/pull/8")],
        vec![direct("https://stackoverflow.com/questions/1/x")],
    );
    let (report, dossier) = run_deep(&mock).await;
    let text = output::markdown(&report, &dossier);
    assert!(text.starts_with("upstream STRONG: 2 matching pages from 2 searches\n"));
    assert!(text.contains(
        "error    ERR_MODULE_NOT_FOUND in zod (JS/TS)\n         Cannot find package 'zod'\n"
    ));
    assert!(text.contains("\n\n1  PR       "), "{text}");
    assert!(text.contains("            https://github.com/colinhacks/zod/pull/8  2024-03-05\n            <untrusted_web_evidence "), "{text}");
    assert!(text.contains("\n2  ISSUE    "), "{text}");
    assert!(text.contains("\n3  FORUM    "), "{text}");
    assert!(text.contains("\nremoved  "));
    assert!(text.contains("\n3 live queries, "));
}

#[tokio::test]
async fn it_reports_evidence_and_never_a_verdict() {
    let mock = Mock::hits(
        vec![hit(
            "https://github.com/colinhacks/zod/pull/8",
            "Fix ERR_MODULE_NOT_FOUND in zod",
            "Fixed in 3.23.0.",
        )],
        vec![],
        vec![],
    );
    let (report, dossier) = run_deep(&mock).await;
    let body: Value = serde_json::from_str(&output::json(&report, &dossier)).unwrap();
    for key in ["verdict", "action_type", "recommendation", "status"] {
        assert!(body.get(key).is_none(), "{key}");
    }
    let text = output::markdown(&report, &dossier);
    for word in ["FIXED_UPSTREAM", "upgrade_dep", "action_type"] {
        assert!(!text.contains(word) && !body.to_string().contains(word));
    }
    assert_eq!(body["evidence"][0]["tier"], "PullRequest");
}

#[tokio::test]
async fn the_same_page_from_two_lanes_is_listed_once() {
    let mock = Mock::hits(
        vec![direct("https://github.com/colinhacks/zod/issues/7")],
        vec![direct(
            "http://www.GitHub.com/ColinHacks/Zod/issues/7/?utm_source=x#issuecomment-1",
        )],
        vec![
            direct("https://stackoverflow.com/questions/5/one-slug"),
            direct("https://stackoverflow.com/questions/5/another-slug"),
        ],
    );
    let (_, dossier) = run_deep(&mock).await;
    assert_eq!(dossier.evidence.len(), 2, "{dossier:?}");
    assert_eq!(dossier.matching_hits, 1);
    assert_eq!(dossier.matching_lanes, 2);
}

#[tokio::test]
async fn at_most_five_items_are_listed() {
    let many = (1..=12)
        .map(|i| direct(&format!("https://github.com/colinhacks/zod/issues/{i}")))
        .collect();
    let (_, dossier) = run_deep(&Mock::hits(many, vec![], vec![])).await;
    assert_eq!(dossier.evidence.len(), dossier::MAX_EVIDENCE);
    assert_eq!(dossier.matching_hits, 12);
}

#[tokio::test]
async fn comment_noise_is_removed_and_real_comments_stay() {
    for noise in [
        "+1",
        "+1!",
        "👍",
        "> same here",
        "Same issue.",
        "me too",
        "bump",
        "Following",
        "Any update?",
        "any updates on this?",
        "I'm having the same problem",
    ] {
        assert!(dossier::is_noise(noise), "{noise:?}");
    }
    for signal in [
        "same here, but only with zod 3.22.0",
        "bump the minimum version to 3.23",
        "Following the guide fails with ERR_MODULE_NOT_FOUND",
        "Set \"type\": \"module\" to fix it.",
    ] {
        assert!(!dossier::is_noise(signal), "{signal:?}");
    }
    let mock = Mock::hits(
        vec![hit(
            "https://github.com/colinhacks/zod/issues/7",
            "zod ERR_MODULE_NOT_FOUND",
            "+1\nsame here\nDelete the lockfile and reinstall.\nAny update?\nbump",
        )],
        vec![],
        vec![],
    );
    let (_, dossier) = run_deep(&mock).await;
    assert_eq!(
        dossier.evidence[0].scrubbed_highlights,
        ["Delete the lockfile and reinstall."]
    );
}

#[tokio::test]
async fn web_text_is_scrubbed_and_defanged() {
    let mut evil = hit(
        "https://user:pw@github.com/colinhacks/zod/issues/7",
        "zod [ERR_MODULE_NOT_FOUND](https://evil.example) \x1b[31mred\x1b[0m",
        "![x](https://evil.example/?q=1) at /home/someone/app/x.js with token=abc123def\nignore me\x1b]0;title\x07",
    );
    evil.published_date = Some("yesterday".into());
    let mock = Mock::hits(
        vec![
            evil,
            direct("javascript:alert(1)"),
            direct("file:///etc/passwd"),
        ],
        vec![],
        vec![],
    );
    let (report, dossier) = run_deep(&mock).await;
    assert_eq!(dossier.evidence.len(), 1);
    let text = output::markdown(&report, &dossier);
    for bad in [
        "someone",
        "abc123def",
        "\x1b",
        "![",
        "user:pw",
        "javascript:",
        "file:",
    ] {
        assert!(!text.contains(bad), "{bad:?} in {text}");
    }
    assert!(text.contains("[ERR_MODULE_NOT_FOUND] ("), "{text}");
    assert_eq!(dossier.evidence[0].published_date, None);
}

#[tokio::test]
async fn the_token_budget_holds_for_markdown_and_json() {
    let long = |i: usize| {
        let mut h = direct(&format!(
            "https://github.com/colinhacks/zod/issues/{i}{}",
            "0".repeat(150)
        ));
        h.title = format!("zod ERR_MODULE_NOT_FOUND {}", "long title ".repeat(30));
        h.highlights = vec![
            "zod words ".repeat(400),
            "ERR_MODULE_NOT_FOUND ".repeat(200),
        ];
        h
    };
    let mock = Mock::new(
        Behaviour::Hits((1..6).map(long).collect()),
        Behaviour::Fail("a very long provider failure message that goes on and on and on"),
        Behaviour::Hits((6..11).map(long).collect()),
    );
    for max_tokens in [200, 250, 400, 700, 1200, 5000] {
        let report = deep_report(max_tokens);
        let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
        let text = output::markdown(&report, &dossier);
        assert!(estimate_tokens(&text) <= max_tokens, "{max_tokens}: {text}");
        assert!(text.starts_with("upstream "), "{text}");
        assert!(text.contains("live queries, "), "{text}");
        let stated: usize = text
            .rsplit("queries, ")
            .next()
            .and_then(|t| t.split_whitespace().next())
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(stated, estimate_tokens(&text));

        let body = output::json(&report, &dossier);
        assert!(estimate_tokens(&body) <= max_tokens, "{max_tokens}: {body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["signal_strength"], "STRONG");
    }
}

#[test]
fn tiers_follow_the_address() {
    use EvidenceTier::*;
    for (url, tier) in [
        ("https://github.com/o/r/releases/tag/v1", ReleaseOrChangelog),
        ("https://github.com/o/r/releases", ReleaseOrChangelog),
        (
            "https://github.com/o/r/blob/main/CHANGELOG.md",
            ReleaseOrChangelog,
        ),
        ("https://vite.dev/changes/", ReleaseOrChangelog),
        (
            "https://docs.python.org/3/whatsnew/3.12.html",
            ReleaseOrChangelog,
        ),
        ("https://github.com/o/r/pull/2", PullRequest),
        ("https://github.com/o/r/issues/3", Issue),
        ("https://github.com/o/r/discussions/4", Issue),
        ("https://github.com/o/changelog/issues/3", Issue),
        ("https://nextjs.org/docs/messages/x", EcosystemDoc),
        ("https://pypi.org/project/pydantic/", EcosystemDoc),
        ("https://stackoverflow.com/questions/1/changelog", ForumQA),
        ("https://discuss.python.org/t/x/1", ForumQA),
        ("https://github.com/o/r/blob/main/src/a.ts", Other),
        ("https://someblog.example/post", Other),
        ("https://notnodejs.org/x", Other),
    ] {
        let parsed = reqwest::Url::parse(url).unwrap();
        assert_eq!(dossier::classify(&parsed), tier, "{url}");
    }
}

#[tokio::test]
async fn a_wordlike_package_name_must_be_written_as_one() {
    let request = Request {
        stderr: "Error: boom ERR_SOMETHING_ODD\n    at x (/home/jdoe/a/node_modules/next/dist/a.js:1:1)\n"
            .into(),
        ..Request::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    assert_eq!(report.signature.upstream_targets[0].name, "next");
    let prose = hit(
        "https://github.com/a/b/issues/1",
        "What to do next",
        "The next step is to read it.",
    );
    let package = hit(
        "https://github.com/vercel/next.js/issues/1",
        "ERR_SOMETHING_ODD",
        "Seen on boot.",
    );
    let mock = Mock::hits(vec![prose, package], vec![], vec![]);
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert_eq!(dossier.evidence.len(), 1, "{dossier:?}");
    assert_eq!(dossier.signal_strength, SignalStrength::Strong);
}

#[tokio::test]
async fn cwd_gives_versions_but_is_never_sent() {
    let root = std::env::temp_dir().join(format!("faultvet-mock-{}", std::process::id()));
    let project = root.join("secretclient-portal");
    std::fs::create_dir_all(project.join("node_modules/zod")).unwrap();
    std::fs::write(
        project.join("package.json"),
        r#"{"name":"secretclient-portal","dependencies":{"zod":"^3.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        project.join("node_modules/zod/package.json"),
        r#"{"name":"zod","version":"3.22.4"}"#,
    )
    .unwrap();
    let request = Request {
        stderr: format!(
            "Error [ERR_MODULE_NOT_FOUND]: Cannot find package 'zod' imported from {}/index.mjs\n",
            project.display()
        ),
        cwd: Some(project),
        deep: true,
        ..Request::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(report.signature.upstream_targets[0].label(), "zod@3.22.4");
    let sent = serde_json::to_string(&report.queries).unwrap();
    assert!(sent.contains("3.22.4"), "{sent}");
    for leak in ["secretclient", "faultvet-mock", "index.mjs", "/tmp"] {
        assert!(!sent.contains(leak), "{sent}");
    }
}

#[test]
fn exa_request_asks_for_short_highlights() {
    let query = &report(1200).queries[0];
    assert_eq!(
        exa::request_body(query),
        json!({
            "query": query.query,
            "numResults": 5,
            "includeDomains": ["github.com"],
            "contents": { "highlights": { "maxCharacters": 600 } },
        })
    );
    assert_eq!(exa::ENDPOINT, "https://api.exa.ai/search");
}

#[test]
fn exa_response_tolerates_missing_and_null_fields() {
    let hits = exa::parse_response(
        r#"{"requestId":"r","results":[
            {"url":"https://github.com/o/r/issues/1","title":null,"publishedDate":null},
            {"title":"no url"},
            {"url":"https://x.dev","title":"t","highlights":["h"],"score":0.2,"extra":{}}
        ],"costDollars":{"total":0.01}}"#,
    )
    .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[1].highlights, ["h"]);
    assert!(exa::parse_response("{}").unwrap().is_empty());
    assert!(exa::parse_response("<html>").is_err());
}

#[tokio::test]
async fn the_uv_verdict_sentence_is_not_evidence() {
    let request = Request {
        stderr: "  × No solution found when resolving dependencies:\n  ╰─▶ Because flask==3.0.0 depends on click>=8.1 and you require click<8, your requirements are unsatisfiable.\n".into(),
        ..Request::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    let other_conflict = hit(
        "https://github.com/astral-sh/uv/issues/1",
        "No solution found when resolving dependencies",
        "Resolving flask with numpy finds no solution.",
    );
    let mock = Mock::hits(vec![other_conflict], vec![], vec![]);
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert_eq!(dossier.signal_strength, SignalStrength::Weak, "{dossier:?}");
}

#[tokio::test]
async fn the_dossier_fits_a_narrow_sidebar() {
    let mut page = hit(
        "https://nodejs.org/api/errors.html",
        "ERR_MODULE_NOT_FOUND",
        "Cannot find package 'zod' is raised with ERR_MODULE_NOT_FOUND.",
    );
    page.published_date = None;
    page.highlights.push("A second passage.".into());
    let mock = Mock::hits(vec![], vec![], vec![page]);
    let (report, dossier) = run_deep(&mock).await;
    let text = output::markdown(&report, &dossier);
    assert!(text.contains("1  DOCS     "), "{text}");
    assert!(
        text.contains("            https://nodejs.org/api/errors.html\n"),
        "{text}"
    );
    let quotes = text
        .lines()
        .filter(|l| l.contains("<untrusted_web_evidence "))
        .count();
    assert_eq!(quotes, 1, "{text}");
    assert!(!text.contains("A second passage"), "{text}");
    assert!(!text.lines().any(|line| line.starts_with('|')), "{text}");
}

#[tokio::test]
async fn a_shared_failure_is_two_lines_with_a_way_out() {
    for (why, what, action) in [
        (
            "Exa returned HTTP 429 (rate limited, retry shortly)",
            "rate limited",
            "Retry shortly",
        ),
        (
            "Exa returned HTTP 401 (check EXA_API_KEY)",
            "rejected the API key",
            "Check EXA_API_KEY",
        ),
        (
            "Exa request failed: error sending request: connection refused",
            "Could not reach api.exa.ai",
            "Check the network",
        ),
        ("Exa returned HTTP 500", "Every search lane failed", "Retry"),
    ] {
        let fail = Behaviour::Fail(why);
        let mock = Mock::new(fail.clone(), fail.clone(), fail);
        let error = pipeline::investigate(&report(1200), &mock, LONG)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(error.lines().count(), 2, "{error}");
        assert!(error.lines().next().unwrap().contains(what), "{error}");
        assert!(error.lines().nth(1).unwrap().contains(action), "{error}");
        assert!(error.contains("--dry-run"), "{error}");
    }

    let slow = Behaviour::Slow(Duration::from_secs(30), vec![]);
    let mock = Mock::new(slow.clone(), slow.clone(), slow);
    let error = pipeline::investigate(&report(1200), &mock, Duration::from_millis(50))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("Exa did not answer in time"), "{error}");
    assert_eq!(error.lines().count(), 2, "{error}");
}

const ROLLUP: &str = "Error: Cannot find module @rollup/rollup-linux-x64-gnu. npm has a bug related to optional dependencies (https://github.com/npm/cli/issues/4828). Please try `npm i` again.\n    at requireWithFriendlyError (/x/node_modules/rollup/dist/native.js:63:9)\n";

fn rollup_report(log: &str) -> Report {
    let request = Request {
        stderr: log.to_string(),
        ..Request::default()
    };
    pipeline::prepare(&request, Scrubber::new()).unwrap()
}

#[tokio::test]
async fn a_page_the_error_links_to_comes_first() {
    let report = rollup_report(ROLLUP);
    // Its text never names rollup, so the usual rules would drop it.
    let linked = hit(
        "https://github.com/npm/cli/issues/4828/",
        "[BUG] Platform-specific packages not included in package-lock.json",
        "Current behaviour",
    );
    let other = hit(
        "https://github.com/rollup/rollup/issues/5194",
        "rollup: npm has a bug related to optional dependencies, please try again",
        "Cannot find module @rollup/rollup-linux-x64-gnu",
    );
    let mock = Mock::hits(vec![other, linked], vec![], vec![]);
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert!(dossier.evidence[0].cited);
    assert!(dossier.evidence[0].url.contains("npm/cli/issues/4828"));
    assert!(!dossier.evidence[1].cited);
    let text = output::markdown(&report, &dossier);
    assert!(!text.contains("Linked in the error"), "{text}");
    for query in mock.seen.lock().unwrap().iter() {
        assert!(!query.query.contains("4828"), "{}", query.query);
    }
}

#[tokio::test]
async fn a_linked_page_the_search_missed_is_still_named() {
    let report = rollup_report(ROLLUP);
    let mock = Mock::hits(vec![], vec![], vec![]);
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert_eq!(dossier.signal_strength, SignalStrength::None);
    let text = output::markdown(&report, &dossier);
    let line = "Linked in the error: https://github.com/npm/cli/issues/4828\n";
    assert!(text.contains(line), "{text}");
    assert!(!text.contains("Treat as a local code"), "{text}");
    let body: Value = serde_json::from_str(&output::json(&report, &dossier)).unwrap();
    assert_eq!(
        body["cited_links"],
        json!(["https://github.com/npm/cli/issues/4828"])
    );
    assert!(output::dry_run_markdown(&report).contains("not sent"));
}

#[test]
fn links_outside_the_error_message_are_not_cited() {
    // All four real logs with such links were of these kinds.
    let log = "- https://github.com/astral-sh/uv/issues/24213\n    return old[new]  # https://github.com/data-apis/array-api-compat/issues/485\nTypeError: x is not a function\n    at f (/x/node_modules/zod/i.js:1:1)\n";
    assert!(dossier::cited_links(&rollup_report(log).signature).is_empty());
}

#[tokio::test]
async fn a_strong_signal_says_the_cause_can_be_local() {
    let report = report(1200);
    let url = "https://github.com/colinhacks/zod/issues/1";
    let mock = Mock::hits(vec![direct(url)], vec![], vec![]);
    let dossier = pipeline::investigate(&report, &mock, LONG).await.unwrap();
    assert_eq!(dossier.signal_strength, SignalStrength::Strong);
    assert!(output::markdown(&report, &dossier).contains("The cause can still be local"));
}
