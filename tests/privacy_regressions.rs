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

#[test]
fn provider_keys_found_by_the_stress_run() {
    for (message, secret) in [
        ("bad client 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", "TbCrX0J8"),
        (concat!("permission denied hvs.", "gfGfznLYEGabWEBRFKtDaOUc"), "gfGfznLY"),
        ("denied xai-tgRPrsOvZEYWtqncvTvbMMKBbqxUbSr", "tgRPrsOv"),
        ("denied gsk_cGLFtrRFuVXGxyyzYBsDCqtqtMvMdJU", "cGLFtrRF"),
        ("404 for bot 4323148611:UrRlqd8ZKW2WnN8ivoKEyx28LPRAtVwCD7n", "UrRlqd8Z"),
        ("404 for /bot4323148611:UrRlqd8ZKW2WnN8ivoKEyx28LPRAtVwCD7n/getMe", "UrRlqd8Z"),
        ("SignatureDoesNotMatch VSEdAXL2YfxoLVO7Wc9rudCaaf/CO10fPiBCihkf", "VSEdAXL2"),
        ("login VTsYAItDWZLVrd9qnqs3 refused", "VTsYAItD"),
        (
            concat!("AccountName=acme;AccountKey=", "r3LG7uIm0ts1YyqWVBEEtd/5iRZafYCluOCmOoPE+czhgfKSc9fqBj1Nyj34j3NnWLUqCr8/An28po8QzCq+7c==", ";x"),
            "r3LG7uIm",
        ),
        (r#"{"accountKey": "r3LG7uImtsYyqWVBEEtd/iRZafYCluOCmOoPE"}"#, "r3LG7uIm"),
    ] {
        let input = format!("Error: {message}\n    at f (/x/node_modules/zod/i.js:1:1)\n");
        absent(&dry_run(&input, None), &[secret], &input);
    }
}

#[test]
fn identifiers_and_paths_are_not_taken_for_random_tokens() {
    for word in [
        "convertUint8ArrayToBase64String",
        "createHmacSha256SignatureV4",
        "UnsupportedHttp2PseudoHeaderError",
        "src/components/Button2/index/HomeScreens",
    ] {
        let text = format!("Error: {word} is not a function");
        let (scrubbed, _) = Scrubber::new().scrub(&text);
        assert!(!scrubbed.contains("<SECRET>"), "{scrubbed}");
    }
}

#[test]
fn every_account_name_is_redacted_however_many_there_are() {
    let mut log: String = (0..5000)
        .map(|i| format!("at /home/longusername{i:04}/x/a.js:1\n"))
        .collect();
    log.push_str("Error: denied for bob_zed and longusername4999 and ÉMILE\n");
    let mut scrubber = Scrubber::new();
    scrubber.add_name("zed");
    scrubber.add_name("émile");
    let (scrubbed, _) = scrubber.scrub(&log);
    let last = scrubbed.lines().last().unwrap();
    assert_eq!(last, "Error: denied for bob_<USER> and <USER> and <USER>");
}

#[test]
fn a_longer_name_glued_to_a_word_does_not_hide_a_shorter_one() {
    let mut scrubber = Scrubber::new();
    scrubber.add_name("zed");
    scrubber.add_name("zed.k");
    let (scrubbed, _) = scrubber.scrub("denied for zed.kim");
    assert_eq!(scrubbed, "denied for <USER>.kim");
}

/// Shapes gitleaks 8.30.1 still recognised in the planned queries. The values
/// were generated from its rules; none was ever issued.
#[test]
fn keys_an_independent_scanner_found_in_the_queries() {
    for (key, piece) in [
        (
            "YUOxkuT30IM0kL.atlasv1.g2VfWvEGetSjNjufU=hgIPXbFSetj1UXt_7sQGaBB0PHgthuRhlPp7CZGmxD",
            "g2VfWvEG",
        ),
        ("8Kr7Q~JTzidNh~H8K.rjeSTb.NvQlv6XJwmweAbc", "JTzidNh"),
        ("355991732015150|bPZj1pa7EgCr5c8NnUiX1MViAhR", "bPZj1pa7"),
        ("sq0atp-bN41-j72FRpPxqDqcs_shlp", "j72FRpPx"),
        (concat!("glcbt-", "d6_D11cEY-GXDuzR9r8-e3D"), "D11cEY"),
        ("sm_pat_KhjtiZ0dH9UUu2nN", "KhjtiZ0d"),
        ("A3-5FBBD6-84OE7U-T4QRT-TEBIW-AR77S-63DON", "84OE7U"),
        // No prefix rule: caught as a mixed token.
        ("yV2_kQ9-xT7bLm4_Zr8-Wd3nGh", "xT7bLm4"),
    ] {
        let input = format!(
            "Error: request failed {key} for package\n    at f (/x/node_modules/zod/i.js:1:1)\n"
        );
        absent(&dry_run(&input, None), &[piece], &input);
    }
}

#[test]
fn tags_and_names_with_dashes_and_digits_survive() {
    for word in [
        "numpy-1.26.4-cp312-cp312-manylinux_2_17_x86_64.whl",
        "lightningcss-linux-x64-gnu-v2",
        "ERR_PNPM_NO_MATCHING_VERSION_2",
        "eslint-plugin-react-hooks-v5",
        "Http2SessionHandler_onStreamClose_v2",
    ] {
        let text = format!("Error: cannot use {word} here");
        let (scrubbed, _) = Scrubber::new().scrub(&text);
        assert!(!scrubbed.contains("<SECRET>"), "{scrubbed}");
    }
}

#[test]
fn mangled_symbols_stay_searchable_but_do_not_shield_keys() {
    for symbol in [
        "_ZN3c1017RegisterOperatorsD1Ev",
        "_ZNK5torch8autograd4Node4nameB5cxx11Ev",
        "_ZN2at4_ops19empty_memory_format4callEN3c108ArrayRefINS2_6SymIntEEE",
        "_ZTIN3c1021AutogradMetaInterfaceE",
    ] {
        for text in [
            format!("ImportError: undefined symbol: {symbol}"),
            format!("ImportError: undefined symbol {symbol} in lib"),
        ] {
            assert_eq!(Scrubber::new().scrub(&text).0, text);
        }
    }
    let key = "_Zq8Kx2Lm9Tr4Vw7Yb3Nc6Pd1Hs5";
    for text in [format!("symbol: {key}"), format!("denied {key} here")] {
        let (scrubbed, _) = Scrubber::new().scrub(&text);
        assert!(!scrubbed.contains("Kx2Lm9Tr"), "{scrubbed}");
    }
}

#[test]
fn a_service_account_named_after_its_package_keeps_the_package() {
    let log = "File \"/home/airflow/.local/lib/python3.9/site-packages/airflow/www/views.py\"\nerror in airflow for bob at /home/bob/x\n";
    let (scrubbed, _) = Scrubber::new().scrub(log);
    assert!(scrubbed.contains("site-packages/airflow/www"), "{scrubbed}");
    assert!(!scrubbed.contains("bob"), "{scrubbed}");
}

#[test]
fn a_long_name_after_the_error_class_is_not_a_field_value() {
    for name in [
        "glCompressedMultiTexImage1DEXT",
        "BaseSSHTransportDHGroupExchangeSHA1Tests",
        "Curve25519SHA256Mixin",
    ] {
        let input = format!(
            "TypeError: {name} is not a function\n    at f (/x/node_modules/zod/i.js:1:1)\n"
        );
        assert!(queries(&input, None).contains(name), "{name}");
    }
}

#[test]
fn a_field_name_is_read_to_its_last_word() {
    let scrub = |text: &str| Scrubber::new().scrub(text).0;
    for kept in [
        "max_tokens=4096",
        "secretName: db-credentials-v2",
        "password_file=creds2024.txt",
        "tokenCount: 128000",
        "api_key_id: key-2024-main",
        "password=${DB_PASSWORD}",
        "token=Token{78af589 ActivityRecord}",
    ] {
        assert_eq!(scrub(kept), kept);
    }
    for hidden in [
        "dbPassword: hunter2x",
        "DB_PASSWORD_2=hunter2x",
        "client_secret_prod: hunter2x",
        "SIGNING_KEY=hunter2x",
        "database_pw = hunter2x",
        "curl -u \"bob:hunter2x\" https://example.com",
    ] {
        assert!(!scrub(hidden).contains("hunter2x"), "{hidden}");
    }
}

#[test]
fn issued_keys_go_whole_and_words_with_the_same_start_stay() {
    let scrub = |text: &str| Scrubber::new().scrub(text).0;
    // The issuer's prefix is enough: these bodies are not random at all.
    for key in [
        "xaat-01234567-89ab-cdef-0123-456789abcdef",
        concat!("bkua_", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        concat!("dckr_", "oat_AAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        concat!("p8e-", "0123456789abcdef0123456789abcdef"),
    ] {
        assert_eq!(scrub(&format!("denied {key}.")), "denied <SECRET>.");
        assert_eq!(scrub(&format!(r"a\n{key}")), r"a\n<SECRET>");
    }
    for text in [
        "npm_config_registry_is_not_set_anywhere",
        "api-org_your-key-goes-in-here-please-now",
        "job_1445144423722_0020 finished",
        "ecid 04DF80A7942FFFFF0C081AE08CD2",
    ] {
        assert_eq!(scrub(text), text);
    }
}

#[test]
fn many_home_directories_stay_linear() {
    let log = "/home/a b/".repeat(25_000) + "\nTypeError: x is not a function\n";
    let started = Instant::now();
    Scrubber::new().scrub(&log);
    // Each name used to search the whole log again.
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn credentials_written_as_code_are_still_credentials() {
    let scrub = |text: &str| Scrubber::new().scrub(text).0;
    for input in [
        "password=fi@hunter2",
        "cfg['password'] == 'hunter2x'",
        "setPassword(\"hunter2x\")",
        "otp = ROTP::TOTP.new('JBSWY3DPEHPK3PXP')",
        "\"Apitoken\": \"{\\\"k\\\":\\\"hunter2x\\\"}\"",
        "see bucket-name.s3.amazonaws.com now",
    ] {
        let out = scrub(input);
        assert!(!out.contains("hunter2"), "{input} -> {out}");
        assert!(!out.contains("JBSWY3DPEHPK3PXP"), "{input} -> {out}");
        assert!(
            !out.contains("bucket-name.s3.amazonaws.com"),
            "{input} -> {out}"
        );
    }
    for kept in [
        "GH_TOKEN = \"GH_TOKEN\"",
        "SYS_KEYCTL = 5241",
        "password: Union[str, None]",
        "'Change password' => 'Verander wachtwoord'",
    ] {
        assert_eq!(scrub(kept), kept);
    }
}
