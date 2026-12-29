//! The built binary over pipes: MCP framing and the CLI. No network: the key is
//! removed, and any proxy points at a closed port.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

const LOG: &str = include_str!("fixtures/node_missing.txt");

fn run(args: &[&str], stdin: &[u8]) -> Output {
    run_with_key(args, stdin, None)
}

fn run_with_key(args: &[&str], stdin: &[u8], key: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_faultvet"));
    command
        .args(args)
        .env_remove("EXA_API_KEY")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(key) = key {
        command.env("EXA_API_KEY", key);
    }
    let mut child = command.spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let input = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        // The child may exit without reading, as `print-skill` does.
        let _ = pipe.write_all(&input);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    output
}

/// Sends the frames to the default mode and returns the parsed replies. Fails
/// if stdout holds anything but one JSON-RPC 2.0 object per line.
fn session(frames: &[String]) -> Vec<Value> {
    let mut input = frames.join("\n");
    input.push('\n');
    let output = run(&[], input.as_bytes());
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.is_empty() || stdout.ends_with('\n'));
    stdout
        .lines()
        .map(|line| {
            let reply: Value = serde_json::from_str(line)
                .unwrap_or_else(|e| panic!("not a JSON frame ({e}): {line:?}"));
            assert_eq!(reply["jsonrpc"], "2.0");
            assert!(reply.get("result").is_some() ^ reply.get("error").is_some());
            reply
        })
        .collect()
}

fn request(id: u32, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

fn call(id: u32, arguments: Value) -> String {
    request(
        id,
        "tools/call",
        json!({ "name": "diagnose_error", "arguments": arguments }),
    )
}

/// Replies to tool calls may come back in any order.
fn reply(replies: &[Value], id: u32) -> &Value {
    replies
        .iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("no reply {id} in {replies:?}"))
}

fn text(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn handshake_and_the_single_tool() {
    let replies = session(&[
        request(
            1,
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
        ),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        request(2, "tools/list", json!({})),
        request(3, "ping", json!({})),
    ]);
    assert_eq!(replies.len(), 3, "a notification is not answered");
    let init = &reply(&replies, 1)["result"];
    assert_eq!(init["protocolVersion"], "2025-06-18");
    assert_eq!(init["serverInfo"]["name"], "faultvet");
    assert!(init["capabilities"]["tools"].is_object());

    let tools = reply(&replies, 2)["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "diagnose_error");
    let schema = &tools[0]["inputSchema"];
    assert_eq!(schema["required"], json!([]));
    assert_eq!(
        schema["anyOf"],
        json!([
            { "required": ["stderr"] },
            { "required": ["stderr_file"] }
        ])
    );
    for name in [
        "stderr",
        "stderr_file",
        "deep",
        "cwd",
        "lang_hint",
        "max_tokens",
        "dry_run",
    ] {
        assert!(schema["properties"][name].is_object(), "{name}");
    }
}

#[test]
fn an_unknown_protocol_version_gets_the_newest() {
    let replies = session(&[request(
        1,
        "initialize",
        json!({ "protocolVersion": "1999-01-01" }),
    )]);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn dry_run_call_returns_signature_and_queries() {
    let replies = session(&[call(1, json!({ "stderr": LOG, "dry_run": true }))]);
    let result = &replies[0]["result"];
    assert_eq!(result["isError"], false);
    let text = text(&replies[0]);
    assert!(text.contains("0 network calls"), "{text}");
    assert!(text.contains("ERR_MODULE_NOT_FOUND"), "{text}");
    for lane in ["1  issues ", "2  ecosystem "] {
        assert!(text.contains(lane), "{text}");
    }
    assert!(!text.contains("[changes]"), "{text}");
    let structured = &result["structuredContent"];
    assert!(structured.is_object());
    assert_eq!(structured["api_calls"], 0);
    assert_eq!(structured["short_circuited"], false);
    assert_eq!(structured["queries"].as_array().unwrap().len(), 2);
    assert!(structured["estimated_tokens"].is_number());
    for leak in ["jdoe", "/home/", "\x1b"] {
        assert!(!text.contains(leak), "{text}");
    }
}

#[test]
fn odd_byte_utf16_stdin_keeps_the_bounded_error() {
    let mut bytes = vec![0xff, 0xfe];
    for _ in 0..140_000 {
        bytes.extend_from_slice(b"n\0\n\0");
    }
    for byte in "Error: final marker\n".encode_utf16() {
        bytes.extend_from_slice(&byte.to_le_bytes());
    }
    bytes.push(0x7f);
    let output = run(&["diagnose", "--dry-run"], &bytes);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("final marker"), "{stdout}");
    assert!(!stdout.contains("stderr is empty"), "{stdout}");
}

#[test]
fn stderr_file_and_deep_mode_return_markdown_and_structured_json() {
    let root = std::env::temp_dir().join(format!("faultvet-mcp-file-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("colored error.log");
    std::fs::write(&path, LOG).unwrap();
    let replies = session(&[call(
        1,
        json!({
            "stderr_file": path.to_str().unwrap(),
            "deep": true,
            "dry_run": true
        }),
    )]);
    let result = &replies[0]["result"];
    assert_eq!(result["isError"], false);
    assert!(text(&replies[0]).starts_with("faultvet dry run: nothing was sent\nremoved  "));
    let structured = &result["structuredContent"];
    assert!(structured.is_object());
    assert!(structured["signature"].is_object());
    assert!(structured["scrub_stats"].is_object());
    assert_eq!(structured["queries"].as_array().unwrap().len(), 3);
    assert_eq!(structured["api_calls"], 0);
    assert_eq!(structured["lanes_executed"], json!([]));
    assert_eq!(
        structured["estimated_tokens"],
        json!(text(&replies[0]).chars().count().div_ceil(4))
    );

    let conflict = session(&[call(
        2,
        json!({ "stderr": LOG, "stderr_file": path, "dry_run": true }),
    )]);
    assert_eq!(conflict[0]["error"]["code"], -32602);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn relative_stderr_file_uses_the_requested_project_directory() {
    let root = std::env::temp_dir().join(format!("faultvet-mcp-cwd-{}", std::process::id()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        root.join("failure.log"),
        "Cannot find package 'wrong-server-root'\n",
    )
    .unwrap();
    std::fs::write(
        project.join("failure.log"),
        "Cannot find package 'right-project'\n",
    )
    .unwrap();
    let replies = session(&[call(
        1,
        json!({
            "stderr_file": "failure.log", "cwd": project.to_str().unwrap(), "dry_run": true
        }),
    )]);
    let body = text(&replies[0]);
    assert!(body.contains("right-project"), "{body}");
    assert!(!body.contains("wrong-server-root"), "{body}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_live_call_without_a_key_says_what_to_do() {
    let replies = session(&[call(1, json!({ "stderr": LOG }))]);
    assert_eq!(replies[0]["result"]["isError"], true);
    let text = text(&replies[0]);
    assert!(
        text.contains("EXA_API_KEY") && text.contains("dry_run"),
        "{text}"
    );
}

#[test]
fn bad_arguments_never_fall_through_to_a_live_search() {
    let cases = [
        json!({}),
        json!({ "stderr": 5 }),
        json!({ "stderr": "" }),
        json!({ "stderr": LOG, "dry_run": "true" }),
        json!({ "stderr": LOG, "dryRun": true }),
        json!({ "stderr": LOG, "dry_run": null }),
        json!({ "stderr": LOG, "lang_hint": "rust" }),
        json!({ "stderr": LOG, "max_tokens": 1 }),
        json!({ "stderr": LOG, "cwd": 1 }),
    ];
    let frames: Vec<String> = cases
        .iter()
        .enumerate()
        .map(|(i, args)| call(i as u32 + 1, args.clone()))
        .collect();
    for reply in session(&frames) {
        if let Some(error) = reply.get("error") {
            assert_eq!(error["code"], -32602, "{reply}");
            assert!(!error["message"].as_str().unwrap().contains("EXA_API_KEY"));
        } else {
            assert_eq!(reply["result"]["isError"], true, "{reply}");
            assert!(!text(&reply).contains("EXA_API_KEY"), "{reply}");
        }
    }
}

#[test]
fn protocol_errors_keep_the_server_running() {
    let replies = session(&[
        "this is not json".into(),
        String::new(),
        request(1, "resources/list", json!({})),
        request(2, "tools/call", json!({ "name": "nope", "arguments": {} })),
        "[]".into(),
        json!({ "jsonrpc": "2.0", "id": 9, "result": {} }).to_string(),
        request(3, "ping", json!({})),
    ]);
    // The tool call is answered from its own task, so order is not fixed.
    let mut codes: Vec<i64> = replies
        .iter()
        .filter_map(|r| r["error"]["code"].as_i64())
        .collect();
    codes.sort_unstable();
    assert_eq!(codes, [-32700, -32602, -32601, -32600]);
    assert_eq!(reply(&replies, 1)["error"]["code"], -32601);
    assert_eq!(reply(&replies, 2)["error"]["code"], -32602);
    assert_eq!(reply(&replies, 3)["result"], json!({}));
    assert_eq!(replies.len(), 5);
}

#[test]
fn a_structured_id_is_rejected_not_echoed() {
    let replies = session(&[
        json!({ "jsonrpc": "2.0", "id": { "a": 1 }, "method": "ping" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": [1], "method": "ping" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": { "a": 1 } }).to_string(),
        request(3, "ping", json!({})),
    ]);
    assert_eq!(replies.len(), 4, "{replies:?}");
    for bad in &replies[..3] {
        assert_eq!(bad["id"], Value::Null, "{bad}");
        assert_eq!(bad["error"]["code"], -32600, "{bad}");
    }
    assert_eq!(reply(&replies, 3)["result"], json!({}));
}

#[test]
fn nonexistent_and_unreadable_stderr_files_are_clean_tool_errors() {
    let root = std::env::temp_dir().join(format!("faultvet-mcp-unreadable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir(&root).unwrap();
    let missing = root.join("missing.log");
    for path in [&missing, &root] {
        let replies = session(&[call(
            1,
            json!({ "stderr_file": path.to_str().unwrap(), "dry_run": true }),
        )]);
        let text = text(&replies[0]);
        if let Some(error) = replies[0].get("error") {
            assert_eq!(error["code"], -32602);
        } else {
            assert_eq!(replies[0]["result"]["isError"], true, "{text}");
            assert!(
                text.contains("regular file") || text.contains("No such file"),
                "{text}"
            );
        }
        assert!(!text.contains("EXA_API_KEY"), "{text}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ordinary_local_diagnose_needs_no_key_and_makes_no_search() {
    for log in [
        "SyntaxError: unexpected token 'export'\n",
        "SyntaxError: Unexpected token 'export'\n",
    ] {
        let output = run(&["diagnose", "--json"], log.as_bytes());
        assert!(output.status.success(), "{output:?}");
        let body: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(body["short_circuited"], true);
        assert_eq!(body["api_calls"], 0);
        assert_eq!(body["lanes_executed"], json!([]));
        assert_eq!(body["signal_strength"], "NONE");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("EXA_API_KEY"));
    }
    let replies = session(&[call(
        1,
        json!({ "stderr": "SyntaxError: unexpected token 'export'" }),
    )]);
    assert_eq!(replies[0]["result"]["isError"], false);
    assert_eq!(replies[0]["result"]["structuredContent"]["api_calls"], 0);
    assert!(!text(&replies[0]).contains("EXA_API_KEY"));
}

#[test]
fn a_huge_log_is_cut_to_its_tail() {
    let mut log = "noise noise noise\n".repeat(100_000);
    log.push_str(LOG);
    let replies = session(&[call(1, json!({ "stderr": log, "dry_run": true }))]);
    assert!(text(&replies[0]).contains("ERR_MODULE_NOT_FOUND"));
}

#[test]
fn diagnose_dry_run_reads_stdin() {
    let output = run(&["diagnose", "--dry-run", "--json"], LOG.as_bytes());
    assert!(output.status.success(), "{output:?}");
    let body: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(body["network_calls"], 0);
    assert_eq!(body["queries"].as_array().unwrap().len(), 2);
}

#[test]
fn diagnose_without_a_key_fails_on_stderr() {
    let output = run(&["diagnose"], LOG.as_bytes());
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("EXA_API_KEY"));
}

#[test]
fn print_skill_prints_the_bundled_file() {
    let output = run(&["print-skill"], b"");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        include_str!("../skills/faultvet/SKILL.md")
    );
}

#[test]
fn print_config_is_valid_json_for_this_executable() {
    let output = run(&["print-config"], b"");
    assert!(output.status.success());
    let config: Value = serde_json::from_slice(&output.stdout).unwrap();
    let server = &config["mcpServers"]["faultvet"];
    let command = std::path::Path::new(server["command"].as_str().unwrap());
    assert!(command.is_absolute() && command.exists());
    assert_eq!(server["args"], json!(["mcp"]));
    assert!(server["env"]["EXA_API_KEY"].is_string());
}

#[test]
fn print_config_has_the_shape_each_client_reads() {
    let secret = "not-a-real-key-0123456789";
    for (client, env, destination) in [
        ("generic", "<your-exa-api-key>", "MCP client"),
        ("cursor", "${env:EXA_API_KEY}", ".cursor/mcp.json"),
        ("claude", "${EXA_API_KEY:-}", ".mcp.json"),
        ("opencode", "{env:EXA_API_KEY}", "opencode.json"),
    ] {
        let output = run_with_key(&["print-config", "--client", client], b"", Some(secret));
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stdout.contains(secret) && !stderr.contains(secret));
        assert!(stderr.contains(destination), "{client}: {stderr}");
        let config: Value = serde_json::from_str(&stdout).unwrap();
        let exe = env!("CARGO_BIN_EXE_faultvet");
        if client == "opencode" {
            let server = &config["mcp"]["faultvet"];
            assert_eq!(server["type"], "local");
            assert_eq!(server["command"], json!([exe, "mcp"]));
            assert_eq!(server["environment"]["EXA_API_KEY"], env);
        } else {
            let server = &config["mcpServers"]["faultvet"];
            assert_eq!(server["command"], exe);
            assert_eq!(server["args"], json!(["mcp"]));
            assert_eq!(server["env"]["EXA_API_KEY"], env);
            let kind = (client != "generic").then_some("stdio");
            assert_eq!(server["type"].as_str(), kind);
        }
    }
}

#[test]
fn doctor_reports_the_setup_without_the_key_or_any_write() {
    let project = std::env::temp_dir().join(format!("faultvet-doctor-{}", std::process::id()));
    let folder = project.join(".claude/skills/faultvet");
    std::fs::create_dir_all(&folder).unwrap();
    let doctor = |key: Option<&str>| {
        let args = ["doctor", "--cwd", project.to_str().unwrap()];
        let output = run_with_key(&args, b"", key);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };

    let text = doctor(None);
    assert!(text.contains("EXA_API_KEY not set"), "{text}");
    assert!(text.contains("pipeline  "), "{text}");
    assert!(text.contains(".claude/skills: not installed"), "{text}");
    assert!(text.contains(".agents/skills: no folder"), "{text}");
    assert!(
        text.contains("print-skill > .claude/skills/faultvet/SKILL.md"),
        "{text}"
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&project).unwrap().count(), 1);

    let secret = "not-a-real-key-0123456789";
    let text = doctor(Some(secret));
    assert!(text.contains("EXA_API_KEY set\n"), "{text}");
    assert!(!text.contains(secret), "{text}");
    // A config reference that no client expanded is not a key.
    let text = doctor(Some("${EXA_API_KEY}"));
    assert!(text.contains("EXA_API_KEY not set"), "{text}");

    let file = folder.join("SKILL.md");
    std::fs::write(&file, include_str!("../skills/faultvet/SKILL.md")).unwrap();
    let text = doctor(None);
    assert!(text.contains("installed, same as this binary's"), "{text}");
    assert!(!text.contains("To install it"), "{text}");
    std::fs::write(&file, "an older copy\n").unwrap();
    let text = doctor(None);
    assert!(text.contains("installed, differs"), "{text}");

    std::fs::remove_dir_all(&project).unwrap();
}

#[test]
fn a_dry_run_has_three_blocks_and_keeps_its_audit_line() {
    for budget in ["1200", "200"] {
        let args = ["diagnose", "--dry-run", "--max-tokens", budget];
        let output = run(&args, LOG.as_bytes());
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let at = |part: &str| {
            text.find(part)
                .unwrap_or_else(|| panic!("no {part:?} in {text}"))
        };
        assert!(at("removed  ") < at("error    "));
        assert!(at("error    ") < at("sends exactly these"));
        assert!(text.trim_end().ends_with("0 network calls"));
        assert!(text.chars().count() <= budget.parse::<usize>().unwrap() * 4 + 1);
        assert!(!text.lines().any(|line| line.starts_with('|')), "{text}");
    }
}

#[test]
fn a_missing_key_is_two_lines_that_offer_the_dry_run() {
    for key in [None, Some("${EXA_API_KEY}")] {
        let output = run_with_key(&["diagnose"], LOG.as_bytes(), key);
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.trim_end().lines().count(), 2, "{stderr}");
        assert!(stderr.contains("--dry-run"), "{stderr}");
    }
    let replies = session(&[call(1, json!({ "stderr": LOG }))]);
    assert_eq!(
        text(&replies[0]).lines().count(),
        2,
        "{}",
        text(&replies[0])
    );
}

#[test]
fn the_color_flag_forces_marks_through_a_pipe() {
    let output = run(
        &["--color", "always", "diagnose", "--dry-run"],
        LOG.as_bytes(),
    );
    assert!(output.stdout.contains(&0x1b), "{output:?}");
}

/// Agents and pipes must never see colour codes.
#[test]
fn a_pipe_gets_no_colour_codes() {
    for args in [&["diagnose", "--dry-run"][..], &["doctor"]] {
        let output = run(args, LOG.as_bytes());
        assert!(!output.stdout.is_empty() && !output.stdout.contains(&0x1b));
    }
}
