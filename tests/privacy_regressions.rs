//! One case per input the pre-release review reproduced. All values are fake.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use faultvet::scrub::{scrub, Scrubber};
use faultvet::{output, pipeline};

/// Everything a dry run shows: the signature and the planned queries.
fn dry_run(stderr: &str, cwd: Option<&Path>) -> String {
    let request = pipeline::Request {
        stderr: stderr.to_string(),
        cwd: cwd.map(Path::to_path_buf),
        ..Default::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    output::dry_run_json(&report)
}

/// The planned query strings only.
fn queries(stderr: &str, cwd: Option<&Path>) -> String {
    let request = pipeline::Request {
        stderr: stderr.to_string(),
        cwd: cwd.map(Path::to_path_buf),
        ..Default::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    report
        .queries
        .iter()
        .map(|q| q.query.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

#[track_caller]
fn absent(haystack: &str, needles: &[&str], input: &str) {
    let lower = haystack.to_lowercase();
    for needle in needles {
        assert!(
            !lower.contains(&needle.to_lowercase()),
            "{needle:?} leaked for {input:?}:\n{haystack}"
        );
    }
}

#[track_caller]
fn check(cases: &[(&str, &[&str])]) {
    for (input, leaks) in cases {
        absent(&dry_run(input, None), leaks, input);
    }
}

struct Project(PathBuf);

impl Project {
    fn new(tag: &str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("faultvet-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        Self(root)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn finding_1_path_shapes() {
    check(&[
        (
            "Error: cannot open /srv/Globex Holdings Ltd Internal Stuff Area/app/x.ts",
            &["globex", "holdings", "internal stuff"],
        ),
        (
            "Error: cannot chdir to /srv/clients/globex merger plan now",
            &["globex", "merger", "clients"],
        ),
        (
            "Error: ENOENT: no such file or directory, open 'data/globex-acquisition/customers.csv'",
            &["globex", "customers"],
        ),
        ("error: cc failed: -I/opt/globex-hft/include", &["globex"]),
        (
            r#"error: {"stack":"boom\n/builds/globex-group/secret-project/x"}"#,
            &["globex", "secret-project"],
        ),
    ]);
    let input = "Error: cannot open /srv/globex:app/secretdir/x.csv";
    absent(&scrub(input).0, &["globex", "secretdir"], input);
}

#[test]
fn finding_2_credentials_in_other_shapes() {
    let inputs = [
        "Error: password is hunter2zz",
        "Error: invalid password 'hunter2zz'",
        "Error: Incorrect API key provided: zz9fakekey1234567890abcd.",
        r#"Error: request failed {\"password\":\"hunter2zz\"}"#,
        "Error: bad xml <password>hunter2zz</password>",
        "Error: login failed for ('admin','hunter2zz')",
        "Error: auth failed pass=hunter2zz pw=hunter3zz",
        "Error: Command failed: mysql -u root -phunter2zz db",
        "Error: config STRIPE=zz9fakekey1234567890abcd rejected",
    ];
    for input in inputs {
        let leaks = ["hunter2zz", "hunter3zz", "zz9fakekey"];
        absent(&dry_run(input, None), &leaks, input);
        absent(&scrub(input).0, &leaks, input);
    }
}

#[test]
fn finding_3_workspace_siblings_are_the_users_own() {
    let project = Project::new(
        "workspace",
        &[
            (
                "package.json",
                r#"{"name":"globex-mono","workspaces":["packages/*"]}"#,
            ),
            (
                "packages/web/package.json",
                r#"{"name":"web","dependencies":{"@globex/billing":"*"}}"#,
            ),
            (
                "packages/billing/package.json",
                r#"{"name":"@globex/billing","version":"1.0.0"}"#,
            ),
            (
                "node_modules/@globex/billing/package.json",
                r#"{"name":"@globex/billing","version":"1.0.0"}"#,
            ),
        ],
    );
    let input = "Error: Cannot find module '@globex/billing'";
    let sent = queries(input, Some(&project.0.join("packages/web")));
    absent(&sent, &["globex", "billing"], input);
}

#[test]
fn finding_3_tsconfig_aliases_are_the_users_own() {
    let project = Project::new(
        "tsconfig",
        &[
            ("package.json", r#"{"name":"web"}"#),
            (
                "tsconfig.json",
                "{\n  // aliases\n  \"compilerOptions\": {\n    \"baseUrl\": \"src\",\n    \
                 \"paths\": { \"@app/*\": [\"*\"], },\n  },\n}\n",
            ),
            ("src/utils/globexPricing.ts", ""),
            ("src/services/globex-payroll.ts", ""),
        ],
    );
    for input in [
        "src/a.ts(1,1): error TS2307: Cannot find module '@app/services/globex-payroll' or its corresponding type declarations.",
        "src/a.ts(1,1): error TS2307: Cannot find module 'utils/globexPricing' or its corresponding type declarations.",
    ] {
        absent(&queries(input, Some(&project.0)), &["globex"], input);
    }
}

#[test]
fn finding_3_the_project_folder_name_is_local() {
    let project = Project::new("folder", &[("globex-secret-app/x", "")]);
    let input = "Error: build failed for globex-secret-app: missing entry";
    let sent = queries(input, Some(&project.0.join("globex-secret-app")));
    absent(&sent, &["globex"], input);
}

#[test]
fn finding_4_private_native_addons() {
    let project = Project::new(
        "addon",
        &[(
            "package.json",
            r#"{"name":"web","dependencies":{"@globex/native":"file:../native"}}"#,
        )],
    );
    let input = "Error: Cannot find module '../build/globex-native.linux-x64-gnu.node'\n\
                 Require stack:\n- /home/zz/app/node_modules/@globex/native/index.js";
    absent(&queries(input, Some(&project.0)), &["globex"], input);

    let input = "Error: Cannot find module './bcrypt.linux-globex_merger-q3.node'\n\
                 Require stack:\n- /home/zz/app/node_modules/bcrypt/bcrypt.js";
    absent(&dry_run(input, None), &["globex", "merger"], input);
}

#[test]
fn finding_5_hosts_and_repositories_in_known_messages() {
    check(&[
        (
            "Error: getaddrinfo ENOTFOUND payroll.globex.io",
            &["globex"],
        ),
        (
            "Error: connect ECONNREFUSED billing-db.prod.svc:5432",
            &["billing-db"],
        ),
        ("Error: getaddrinfo ENOTFOUND globexdb01", &["globexdb01"]),
        (
            "fatal: repository 'globex/private-repo' not found",
            &["globex", "private-repo"],
        ),
    ]);
    // A public registry is what makes the search useful.
    let input = "Error: getaddrinfo ENOTFOUND registry.npmjs.org";
    assert!(queries(input, None).contains("registry.npmjs.org"));
}

#[test]
fn finding_5_personal_data() {
    check(&[
        (
            "Error: cannot text +1 (415) 555-0134 about the order",
            &["555-0134", "415"],
        ),
        (
            "Error: card 4111 1111 1111 1111 was declined",
            &["4111 1111", "1111 1111"],
        ),
        ("Error: invalid SSN 078-05-1120", &["078-05-1120"]),
        (
            "KeyError: 'jane.doe-passport-X1234567'",
            &["jane", "X1234567"],
        ),
        ("Error: no mailbox for jane.doe@localhost", &["jane"]),
        (
            "Error: cannot ship to Jane, 42 Maple Street, Springfield",
            &["42 maple", "maple street"],
        ),
        (
            "src/a.ts(1,1): error TS2322: Type 'string' is not assignable to type '\"Acme Corp merger\"'.",
            &["acme", "merger"],
        ),
    ]);
}

#[test]
fn finding_8_long_dotted_runs_stay_linear() {
    let input = "a.".repeat(131_072);
    let started = Instant::now();
    scrub(&input);
    // The quadratic scan took over a minute on this, even optimised.
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}
