//! ANSI stripping and the leak tests for the trust boundary.

use faultvet::scrub::{ScrubStats, Scrubber};
use faultvet::{ansi, capture, pipeline};

fn scrub(input: &str) -> (String, ScrubStats) {
    Scrubber::new().scrub(&ansi::strip_ansi(input))
}

/// Every `input` must lose every one of its `leaks`.
fn assert_no_leak(cases: &[(&str, &[&str])]) {
    let mut failures = Vec::new();
    for (input, leaks) in cases {
        let (out, _) = scrub(input);
        for leak in *leaks {
            if out.to_lowercase().contains(&leak.to_lowercase()) {
                failures.push(format!("leaked {leak:?}\n  in:  {input:?}\n  out: {out:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn secret_suffixes_never_reach_the_outgoing_queries() {
    let secret = "a9K2mQ7vX4pL8sR5nT6wY1zB";
    for suffix in ["", ".TAIL", "+TAIL", "[TAIL"] {
        let input = format!("Error: password={secret}{suffix}\n");
        let (text, stats) = scrub(&input);
        assert!(text.contains("password="), "{text}");
        assert!(!text.contains(secret) && !text.contains("TAIL"), "{text}");
        assert_eq!(stats.secrets + stats.high_entropy, 1, "{text}");
        let report = pipeline::prepare(
            &pipeline::Request {
                stderr: input,
                ..pipeline::Request::default()
            },
            Scrubber::new(),
        )
        .unwrap();
        assert_eq!(report.queries.len(), 2, "{report:?}");
        for query in &report.queries {
            for fragment in [secret, "TAIL"] {
                assert!(!query.query.contains(fragment), "{query:?}");
            }
        }
    }
    assert_no_leak(&[("Error: password=hunter2[TAIL\n", &["hunter2", "TAIL"])]);
}

#[test]
fn strips_color_cursor_and_hyperlink_sequences() {
    let input = "\x1b[1;38;5;196merror\x1b[0m \x1b]8;;file:///x\x07link\x1b]8;;\x1b\\ \
                 \x1b[?25l\x1b[2K\x1b[1Gdone\x1b(B\x07";
    assert_eq!(ansi::strip_ansi(input), "error link done");
}

#[test]
fn normalizes_line_endings_and_progress_overwrites() {
    assert_eq!(ansi::strip_ansi("a\r\nb\r\n"), "a\nb\n");
    assert_eq!(
        ansi::strip_ansi("10%\r50%\r100% built\nok\r"),
        "100% built\nok"
    );
}

#[test]
fn every_fixture_comes_out_without_escapes() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    let mut colored = 0;
    for path in fixture_files(dir) {
        let text = std::fs::read_to_string(path).unwrap();
        colored += usize::from(text.contains('\x1b'));
        let plain = ansi::strip_ansi(&text);
        assert!(!plain.contains('\x1b'));
        assert!(plain
            .chars()
            .all(|c| !c.is_control() || c == '\n' || c == '\t'));
    }
    assert!(colored >= 15, "fixtures should be real colored output");
}

#[test]
fn every_fixture_comes_out_without_local_paths() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
    for path in fixture_files(dir) {
        let (out, _) = scrub(&std::fs::read_to_string(&path).unwrap());
        for leak in ["jdoe", "/home/", "acme-shop", "acme-ci", "file://"] {
            assert!(!out.contains(leak), "{leak} in {path:?}:\n{out}");
        }
    }
}

fn fixture_files(dir: &str) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let file_type = entry.file_type().unwrap();
        if file_type.is_dir() {
            files.extend(fixture_files(entry.path().to_str().unwrap()));
        } else if file_type.is_file() && entry.path().extension().is_some_and(|ext| ext == "txt") {
            files.push(entry.path());
        }
    }
    files
}

#[test]
fn unix_and_macos_paths() {
    assert_no_leak(&[
        (
            "at /home/alice/projects/secret-app/src/index.ts:4:2",
            &["alice", "secret-app", "projects"],
        ),
        (
            "open '/Users/bob.smith/Desktop/Client X/a.py'",
            &["bob", "Desktop", "Client X"],
        ),
        ("ENOENT: /root/.ssh/id_rsa", &["/root", ".ssh", "id_rsa"]),
        ("cwd=/tmp/build-acme-7f/x.log", &["acme"]),
        ("log at /var/lib/acme/app.log.", &["acme"]),
        ("/opt/acme-internal/bin/run failed", &["acme-internal"]),
        ("/srv/www/customer-site/index.js", &["customer-site"]),
        ("/private/var/folders/ab/Txyz/T/proj", &["folders", "Txyz"]),
        ("/Volumes/WorkDisk/proj/a.ts(3,4): error", &["WorkDisk"]),
        ("/workspaces/acme-monorepo/packages/x", &["acme-monorepo"]),
        ("/custom-mount/acme/x.py", &["acme", "custom-mount"]),
        ("gcc -I/home/alice/inc -L/home/alice/lib", &["alice"]),
        (
            "PATH=/home/alice/bin:/home/alice/.cargo/bin",
            &["alice", ".cargo"],
        ),
        ("~/work/acme/main.py and $HOME/acme/x", &["acme", "work"]),
        ("~carol/notes.txt", &["carol", "notes"]),
        (
            "alice@devbox:~/acme$ npm run build",
            &["alice", "devbox", "acme"],
        ),
    ]);
}

#[test]
fn windows_paths() {
    assert_no_leak(&[
        (r"C:\Users\alice\acme\src\index.ts", &["alice", "acme"]),
        (
            r"C:\Users\John Smith\My Projects\acme app\a.js:3:1",
            &["John", "Smith", "Projects", "acme"],
        ),
        (
            r#"  File "C:\Users\Mary O'Brien\proj\a.py", line 3"#,
            &["Mary", "Brien", "proj"],
        ),
        (
            r"d:/work/acme/node_modules/next/dist/x.js",
            &["work", "acme"],
        ),
        (
            r"C:\\Users\\alice\\AppData\\Local\\Temp\\x",
            &["alice", "AppData"],
        ),
        (
            r"\\fileserver\team-share\acme\build.log",
            &["fileserver", "team-share", "acme"],
        ),
        (r"\\?\C:\Users\alice\acme", &["alice", "acme"]),
        (r"%USERPROFILE%\acme\x and $env:APPDATA\acme\y", &["acme"]),
        (
            "/mnt/c/Users/John Smith/acme/a.ts",
            &["John", "Smith", "acme"],
        ),
        ("/c/Users/alice/acme/a.ts", &["alice", "acme"]),
    ]);
}

#[test]
fn url_like_paths() {
    assert_no_leak(&[
        ("at file:///home/alice/acme/x.mjs:3:1", &["alice", "acme"]),
        (
            "file:///C:/Users/John%20Smith/acme/x.js",
            &["John", "Smith", "acme"],
        ),
        (
            "webpack://acme-shop/./src/secret/page.tsx?1a2b",
            &["acme", "secret"],
        ),
        ("webpack-internal:///(rsc)/./app/acme/page.js", &["acme"]),
        (
            "at http://localhost:5173/@fs/home/alice/acme/x.js",
            &["alice", "acme"],
        ),
        ("vscode://file/home/alice/acme", &["alice", "acme"]),
        ("?file=%2Fhome%2Falice%2Facme", &["alice", "acme"]),
    ]);
}

#[test]
fn non_ascii_paths() {
    assert_no_leak(&[
        (
            "/home/иван/проекты/секрет/main.py",
            &["иван", "проекты", "секрет"],
        ),
        (
            "/Users/José Müller/código/acme/a.ts:1:2",
            &["José", "Müller", "código", "acme"],
        ),
        (
            r"C:\Users\山田太郎\プロジェクト\x.ts",
            &["山田", "プロジェクト"],
        ),
    ]);
}

#[test]
fn relative_project_paths() {
    assert_no_leak(&[
        (
            "src/billing/invoice.ts(3,4): error TS2322",
            &["billing", "invoice"],
        ),
        ("./app/acme/page.js", &["acme"]),
        ("at packages/acme-core/src/index.ts:1:1", &["acme-core"]),
        ("Import trace: ../../secret-client/a.js", &["secret-client"]),
    ]);
}

#[test]
fn package_tails_survive_but_nothing_above_them() {
    let (out, stats) = scrub(
        "at /home/alice/acme/node_modules/@scope/pkg/dist/index.js:10:5\n\
         File \"/home/alice/.venvs/acme/lib/python3.12/site-packages/pydantic/main.py\", line 2",
    );
    assert!(
        out.contains("<LOCAL_PATH>/node_modules/@scope/pkg/dist/index.js:10:5"),
        "{out}"
    );
    assert!(
        out.contains("<LOCAL_PATH>/site-packages/pydantic/main.py"),
        "{out}"
    );
    assert!(!out.contains("alice") && !out.contains("acme"), "{out}");
    assert_eq!(stats.local_paths, 2);
}

#[test]
fn workspace_root_and_home_are_removed_even_with_spaces() {
    let mut scrubber = Scrubber::new();
    scrubber.add_root("/data/Client Work/Acme Corp");
    scrubber.add_name("zelda");
    let (out, _) = scrubber
        .scrub("cannot read /data/Client Work/Acme Corp/src/a.ts; owner zelda (ZELDA_HOST)");
    for leak in ["Client", "Acme", "zelda", "ZELDA"] {
        assert!(!out.contains(leak), "{leak}: {out}");
    }
}

#[test]
fn private_addresses_and_hosts() {
    assert_no_leak(&[
        ("connect ECONNREFUSED 10.1.2.3:5432", &["10.1.2.3"]),
        (
            "from 172.16.0.9 and 172.31.255.1",
            &["172.16.0.9", "172.31.255.1"],
        ),
        ("http://192.168.1.20:3000/api", &["192.168.1.20"]),
        ("listening on 127.0.0.1:8080", &["127.0.0.1"]),
        ("connect ECONNREFUSED ::1:5432", &["::1"]),
        ("fe80::1ff:fe23:4567:890a%eth0", &["fe80", "4567"]),
        ("[fd12:3456:789a::1]:443", &["fd12", "789a"]),
        ("::ffff:192.168.0.1", &["192.168"]),
        (
            "public 8.8.8.8 and 2001:db8:85a3::8a2e:370:7334",
            &["8.8.8.8", "85a3"],
        ),
        (
            "getaddrinfo ENOTFOUND db.prod.internal",
            &["db.prod", ".internal"],
        ),
        ("http://build.acme.corp/x and nas.local", &["acme", "nas."]),
        ("link/ether 3c:22:fb:aa:10:9f", &["3c:22", "10:9f"]),
    ]);
}

#[test]
fn hex_uuids_timestamps_and_pids() {
    let (out, stats) = scrub(
        "Segfault at 0x7ffee3bff8c0 and 0XDEADBEEF\n\
         request 550e8400-e29b-41d4-a716-446655440000 at 2026-01-31T13:45:12.123+07:00\n\
         [12:01:59] worker pid=48213 (node:9921) process id 77",
    );
    for leak in [
        "7ffee3",
        "DEADBEEF",
        "550e8400",
        "2026-01-31",
        "13:45",
        "12:01:59",
        "48213",
        "9921",
        " 77",
    ] {
        assert!(!out.contains(leak), "{leak}: {out}");
    }
    assert_eq!(
        (
            stats.hex_addresses,
            stats.uuids,
            stats.timestamps,
            stats.pids
        ),
        (2, 1, 2, 3)
    );
}

#[test]
fn credentials() {
    // Assembled at run time so no scanner mistakes a mock for a live key.
    let join = |a: &str, b: &str| format!("{a}{b}");
    let tokens = [
        join("sk-", "proj-AbCdEf1234567890xyz"),
        join("ghp_", "16C7e42F292c6912E7710c838347Ae178B4a"),
        join("github_", "pat_11ABCDEFG0abcdefghij_KLMNOPqrstuv"),
        join("exa_", "9f8e7d6c5b4a39281706"),
        join("AKIA", "IOSFODNN7EXAMPLE"),
        join(
            "eyJhbGciOiJIUzI1NiJ9.",
            "eyJzdWIiOiIxIn0.dozjgNryP4J3jVmNHl0w5N",
        ),
        join("npm_", "abcdefghijklmnopqrstuvwxyz0123456789"),
        join("xoxb-", "1234567890-abcdefghij"),
        join("sk_live_", "4eC39HqLyjWZp7dX"),
    ];
    for token in &tokens {
        let (out, stats) = scrub(&format!("failed with {token} today"));
        assert!(!out.contains(token.as_str()), "{out}");
        assert!(stats.secrets >= 1, "{token}");
    }
    assert_no_leak(&[
        (
            "Authorization: Bearer abc123.def456-ghi",
            &["abc123", "def456"],
        ),
        ("got bearer ZXhhbXBsZXRva2Vu from server", &["ZXhhbXBs"]),
        ("x-api-key: 1234abcd5678", &["1234abcd"]),
        (
            "postgres://admin:hunter2@10.0.0.5:5432/db",
            &["hunter2", "admin:"],
        ),
        (
            "https://oauth2:tok3nvalue@gitlab.example.com/a.git",
            &["tok3nvalue", "oauth2"],
        ),
        (
            "password=hunter2&token=zzz111&api_key=k3y",
            &["hunter2", "zzz111", "k3y"],
        ),
        ("DB_PASSWORD='correct horse'", &["correct", "horse"]),
        ("FOO_SECRET=s3cr3tvalue MY_TOKEN=abc", &["s3cr3t", "=abc"]),
        (
            r#"{"apiKey": "live-9a8b7c", "client_secret":"qqq"}"#,
            &["9a8b7c", "qqq"],
        ),
        ("mysql --password hunter2 -h db", &["hunter2"]),
        ("curl -u alice:hunter2 https://example.com", &["hunter2"]),
        (
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAK\n-----END RSA PRIVATE KEY-----",
            &["MIIEpA"],
        ),
        ("digest 9b74c9897bac770ffc029102a200c5de", &["9b74c9897bac"]),
        (
            "key wJalrXUtnFEMI7MDENG8bPxRfiCYzEXAMPLEKEY12",
            &["wJalrXUtnFEMI"],
        ),
        ("contact jane.doe+ci@acme-corp.io", &["jane", "acme-corp"]),
        (
            "git@github.com:acme/private-repo.git",
            &["private-repo", "acme"],
        ),
        (
            "git+ssh://git@git.acme.io/team/lib.git#v1",
            &["acme", "team/lib"],
        ),
    ]);
}

#[test]
fn a_secret_split_by_escapes_is_still_caught() {
    let (out, _) = scrub("token=\x1b[31mhunter\x1b[0m2abc and /home/al\u{200b}ice/x");
    assert!(
        !out.contains("hunter") && !out.contains("2abc") && !out.contains("ice/x"),
        "{out}"
    );
}

#[test]
fn ordinary_error_text_is_left_alone() {
    for text in [
        "TypeError: Cannot read properties of undefined (reading 'map')",
        "error TS2345: Argument of type 'string' is not assignable to parameter of type 'number'.",
        "Error: Cannot find module 'react-dom/client'",
        "Package subpath './jsx-runtime' is not defined by \"exports\"",
        "see https://nextjs.org/docs/messages/module-not-found",
        "Property 'password: string' is missing in type",
        "AttributeError: module 'numpy' has no attribute 'float'.",
        "uses threading.local() and reads .env.local from v1.2.3.4.5",
        "exa_provider and std::vector::iterator at items[::2]",
        "Expected 2 arguments, but got 1.",
    ] {
        let (out, _) = scrub(text);
        assert_eq!(out, text);
    }
}

#[test]
fn scrubbing_is_idempotent() {
    let (once, _) =
        scrub("/home/alice/a/node_modules/x/y.js token=abc123def 10.0.0.1 alice@b.io 0xdeadbeef");
    let (twice, stats) = scrub(&once);
    assert_eq!(once, twice);
    assert_eq!(stats, ScrubStats::default());
}

#[test]
fn input_is_capped_at_the_tail_without_partial_lines() {
    let secret = "token=abcdef123456\n";
    let mut input = "x".repeat(10);
    input.push_str(secret);
    input.push_str(&"y\n".repeat(capture::MAX_INPUT_BYTES / 2 - 4));
    let tail = capture::tail_str(&input, capture::MAX_INPUT_BYTES);
    assert!(tail.len() <= capture::MAX_INPUT_BYTES);
    // The cut landed inside the secret line, so the whole line went.
    assert!(
        !tail.contains("abcdef") && !tail.contains("123456"),
        "{}",
        &tail[..40]
    );
    let read = capture::read_tail(input.as_bytes(), capture::MAX_INPUT_BYTES).unwrap();
    assert!(read.len() <= capture::MAX_INPUT_BYTES && !read.contains("123456"));
}

#[test]
fn utf16_input_from_powershell_is_decoded() {
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend("Error: boom\r\n".encode_utf16().flat_map(u16::to_le_bytes));
    let text = capture::read_tail(bytes.as_slice(), capture::MAX_INPUT_BYTES).unwrap();
    assert_eq!(ansi::strip_ansi(&text), "Error: boom\n");
}

/// The queries are the only text that leaves the machine.
#[test]
fn queries_carry_nothing_local() {
    let dir = std::env::temp_dir().join(format!("faultvet-queries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src/acme_billing")).unwrap();
    let request = pipeline::Request {
        stderr: format!(
            "Traceback (most recent call last):\n  File \"{}/src/main.py\", line 1, in <module>\n    \
             import acme_billing.ledger\nModuleNotFoundError: No module named 'acme_billing.ledger' \
             token=hunter2x user alice@acme.io host db.internal",
            dir.display()
        ),
        cwd: Some(dir.clone()),
        ..Default::default()
    };
    let report = pipeline::prepare(&request, Scrubber::new()).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(report.queries.len(), 2);
    for query in &report.queries {
        let text = query.query.to_lowercase();
        for leak in [
            "acme",
            "ledger",
            "hunter2",
            "alice",
            "internal",
            "faultvet-queries",
            "<",
            "/tmp",
        ] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
    }
    assert!(report.signature.upstream_targets.is_empty());
}

#[test]
fn entropy_gate_is_limited_to_identifier_assignment_values() {
    use faultvet::scrub::is_entropy_secret;

    let secret = "zR7qL2vN9xK4tP8mQ6wS3yH5cJ1";
    assert!(is_entropy_secret(secret));
    for input in [
        format!("opaque_value={secret}"),
        format!("credentials={secret}"),
        format!("opaque_value: \"{secret}\""),
        format!("https://public.example/cb?opaque_value={secret}"),
        format!("https://public.example/cb?a=1&opaque_value={secret}"),
    ] {
        let (text, stats) = Scrubber::new().scrub(&input);
        assert!(!text.contains(secret), "{text}");
        assert_eq!(stats.high_entropy, 1, "{input} -> {text} {stats:?}");
        assert!(text.contains("[REDACTED_HIGH_ENTROPY]"), "{text}");
        assert_eq!(stats.secrets, 0, "only the entropy gate owns this value");
    }
    let (provider, stats) =
        Scrubber::new().scrub("api_key=ghp_16C7e42F292c6912E7710c838347Ae178B4a");
    assert!(provider.ends_with("<SECRET>"), "{provider}");
    assert_eq!((stats.secrets, stats.high_entropy), (1, 0));
    for ordinary in [
        secret.to_string(),
        format!("Error [ERR_NATIVE]: Cannot find module {secret}"),
        format!("    at fn (/srv/app/node_modules/pkg/{secret}.js:1:1)"),
        "InvalidConfigurationException ReactHydrationMismatchError".into(),
        "@tanstack/react-router-devtools".into(),
    ] {
        let (text, stats) = Scrubber::new().scrub(&ordinary);
        assert_eq!(stats.high_entropy, 0, "{ordinary} -> {text}");
    }
}

#[test]
fn json_escaped_slashes_do_not_hide_a_path() {
    assert_no_leak(&[(
        r#"{"path":"\/home\/zedquill\/topsecret\/a.js"}"#,
        &["zedquill", "topsecret"],
    )]);
}

#[test]
fn signatures_webhooks_and_registry_tokens_are_removed() {
    assert_no_leak(&[
        (
            "https://b.example.com/f?v=1&sig=hunter2zed",
            &["hunter2zed"],
        ),
        ("X-Amz-Signature=deadbeefzed&x=1", &["deadbeefzed"]),
        ("/callback?code=hunter2zed", &["hunter2zed"]),
        ("dckr_pat_abcdefghijklmnopqrstuvw", &["abcdefghij"]),
        (
            "POST https://hooks.slack.com/services/T000ZED/B000ZED/hunter2zed failed",
            &["hunter2zed", "T000ZED"],
        ),
        (
            "https://discord.com/api/webhooks/123456/hunter2zed",
            &["hunter2zed"],
        ),
    ]);
}

#[test]
fn file_transfer_urls_printed_users_and_connection_strings_are_removed() {
    assert_no_leak(&[
        (
            "sftp://zedquill@files.zedcorp.io/home/zedquill/topsecret",
            &["zedquill", "zedcorp", "topsecret"],
        ),
        ("smb://fileserver.zedcorp.io/topsecret", &["topsecret"]),
        (
            "env={'HOME': '/home/zed', 'USER': 'zedquill'}",
            &["zedquill"],
        ),
        (
            "USERNAME=zedquill USERDOMAIN=ZEDCORP COMPUTERNAME=ZEDBOX",
            &["zedquill", "zedcorp", "zedbox"],
        ),
        (
            "Server=zeddb;Database=topsecret;User Id=zedquill;Password=hunter2zed;",
            &["zeddb", "topsecret", "zedquill", "hunter2zed"],
        ),
    ]);
}
