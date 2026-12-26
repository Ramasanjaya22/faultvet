//! Disk safety and direct-child execution. All commands are local test fixtures.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use faultvet::{capture, run};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("faultvet-{label}-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_faultvet"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn file_capture_uses_only_the_tail_and_decodes_lossily() {
    let dir = TempDir::new("file-tail");
    let path = dir.join("tool.log");
    let mut bytes = b"old line\n".to_vec();
    bytes.extend(std::iter::repeat_n(b'x', capture::MAX_INPUT_BYTES + 10_000));
    bytes.extend(b"\nlast \xff line\n");
    std::fs::write(&path, bytes).unwrap();
    let text = capture::capture_file_tail(&path).unwrap();
    assert!(text.len() <= capture::MAX_INPUT_BYTES);
    assert!(!text.contains("old line"));
    assert!(
        text.ends_with("last � line\n"),
        "tail was {:?}",
        text.chars().rev().take(40).collect::<String>()
    );
}

#[test]
fn large_utf16_file_capture_preserves_its_encoding() {
    let dir = TempDir::new("utf16-tail");
    for (label, little_endian) in [("le", true), ("be", false)] {
        let mut bytes = if little_endian {
            vec![0xff, 0xfe]
        } else {
            vec![0xfe, 0xff]
        };
        let text = format!("{}\nError: final-{label} é雪\n", "f".repeat(240_000));
        bytes.extend(text.encode_utf16().flat_map(|unit| {
            if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            }
        }));
        let path = dir.join(format!("{label}.log").as_str());
        std::fs::write(&path, bytes).unwrap();
        let captured = capture::capture_file_tail(&path).unwrap();
        assert!(
            captured.ends_with(&format!("Error: final-{label} é雪\n")),
            "{label}"
        );
        assert!(captured.chars().all(|c| !c.is_control() || c == '\n'));
    }
}

#[test]
fn file_capture_rejects_directories_symlinks_and_fifos() {
    let dir = TempDir::new("file-kinds");
    let target = dir.join("ordinary");
    std::fs::write(&target, "Error: actual\n").unwrap();
    assert_eq!(
        capture::capture_file_tail(&target).unwrap(),
        "Error: actual\n"
    );
    assert!(capture::capture_file_tail(dir.0.as_path()).is_err());
    assert!(capture::capture_file_tail(&dir.join("missing")).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = dir.join("link");
        symlink(&target, &link).unwrap();
        assert!(capture::capture_file_tail(&link).is_err());

        let fifo = dir.join("fifo");
        let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
        assert!(status.success());
        assert_eq!(
            capture::capture_file_tail(&fifo).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn arguments_are_passed_verbatim_without_a_shell() {
    let dir = TempDir::new("verbatim");
    let out = dir.join("failure.log");
    let poisoned = dir.join("must-not-exist");
    let script = "import sys; print('ARGS=' + '|'.join(sys.argv[1:])); sys.exit(23)";
    let metacharacters = format!(
        "; touch {}; $(touch {})",
        poisoned.display(),
        poisoned.display()
    );
    let output = invoke(&[
        "run",
        "--out",
        out.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        script,
        "space here",
        "single'and\"double",
        &metacharacters,
    ]);
    assert_eq!(output.status.code(), Some(23), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("space here"), "{stdout}");
    assert!(stdout.contains("single'and\"double"), "{stdout}");
    assert!(stdout.contains("; touch"), "{stdout}");
    assert!(!poisoned.exists(), "shell metacharacters executed");
    let log = std::fs::read_to_string(&out).unwrap();
    assert!(log.contains("ARGS="));
    assert!(log.contains("single'and\"double"));
}

#[test]
fn stderr_is_preferred_stdout_is_a_fallback_and_success_writes_nothing() {
    let dir = TempDir::new("streams");
    let stderr_log = dir.join("stderr.log");
    let script = "import sys; print('visible stdout'); print('colored \\x1b[31mfailure\\x1b[0m', file=sys.stderr); sys.exit(9)";
    let output = invoke(&[
        "run",
        "--out",
        stderr_log.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        script,
    ]);
    assert_eq!(output.status.code(), Some(9));
    assert!(String::from_utf8_lossy(&output.stdout).contains("visible stdout"));
    let saved = String::from_utf8_lossy(&output.stderr);
    assert!(saved.contains("failure"), "{saved}");
    assert!(saved.contains("Saved failure log tail"));
    assert!(!std::fs::read_to_string(&stderr_log)
        .unwrap()
        .contains("visible stdout"));

    let stdout_log = dir.join("stdout.log");
    let output = invoke(&[
        "run",
        "--out",
        stdout_log.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        "import sys; print('stdout fallback'); sys.exit(7)",
    ]);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(
        std::fs::read_to_string(&stdout_log).unwrap(),
        "stdout fallback\n"
    );

    let success_log = dir.join("success.log");
    let output = invoke(&[
        "run",
        "--out",
        success_log.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        "print('ok')",
    ]);
    assert!(output.status.success());
    assert!(!success_log.exists());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Saved failure"));
}

#[test]
fn logs_are_new_private_bounded_files_and_existing_files_are_untouched() {
    let dir = TempDir::new("disk-safety");
    let out = dir.join("bounded.log");
    let script = format!(
        "import sys; sys.stderr.buffer.write(b'x' * {} + b'\\nFINAL-MARKER\\n'); sys.exit(4)",
        capture::MAX_INPUT_BYTES + 100_000
    );
    let output = invoke(&[
        "run",
        "--out",
        out.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        &script,
    ]);
    assert_eq!(output.status.code(), Some(4));
    let metadata = std::fs::metadata(&out).unwrap();
    assert!(metadata.len() <= capture::MAX_INPUT_BYTES as u64);
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .ends_with("FINAL-MARKER\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    let original = std::fs::read(&out).unwrap();
    let output = invoke(&[
        "run",
        "--out",
        out.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        "import sys; print('replacement', file=sys.stderr); sys.exit(5)",
    ]);
    assert_eq!(output.status.code(), Some(5));
    assert_eq!(std::fs::read(&out).unwrap(), original);
    assert!(String::from_utf8_lossy(&output.stderr).contains("could not save"));

    let unrelated = dir.join("unrelated");
    std::fs::write(&unrelated, "precious\n").unwrap();
    let output = invoke(&[
        "run",
        "--out",
        unrelated.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        "import sys; print('failure', file=sys.stderr); sys.exit(6)",
    ]);
    assert_eq!(output.status.code(), Some(6));
    assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "precious\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = dir.join("link");
        symlink(&unrelated, &link).unwrap();
        let output = invoke(&[
            "run",
            "--out",
            link.to_str().unwrap(),
            "--",
            "python3",
            "-c",
            "import sys; print('failure', file=sys.stderr); sys.exit(8)",
        ]);
        assert_eq!(output.status.code(), Some(8));
        assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "precious\n");
    }
}

#[cfg(unix)]
#[test]
fn signal_exit_is_128_plus_signal() {
    let dir = TempDir::new("signal");
    let out = dir.join("signal.log");
    let output = invoke(&[
        "run",
        "--out",
        out.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        "import os, signal; os.kill(os.getpid(), signal.SIGINT)",
    ]);
    assert_eq!(output.status.code(), Some(130));
}

#[test]
fn tail_buffer_never_exceeds_its_bound() {
    let mut tail = run::Tail::default();
    for _ in 0..1000 {
        tail.push(&[b'a'; 1000]);
    }
    tail.push(b"last");
    assert_eq!(tail.total(), 1_000_004);
    assert_eq!(tail.bytes().len(), capture::MAX_INPUT_BYTES);
    assert!(tail.bytes().ends_with(b"last"));
}

fn invoke_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_faultvet"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn truncated_child_output_drops_the_partial_secret_line() {
    let dir = TempDir::new("child-secret-tail");
    let out = dir.join("capture.log");
    let script = r#"import sys; sys.stderr.write('db_password=' + 'A9k2mQ7vX4pL8sR5nT6wY1zB' * 20000 + '.PRIVATETAIL\nError: final marker\n'); sys.exit(3)"#;
    let output = invoke_in(
        &dir.0,
        &[
            "run",
            "--out",
            out.to_str().unwrap(),
            "--",
            "python3",
            "-c",
            script,
        ],
    );
    assert_eq!(output.status.code(), Some(3));
    let diagnosis = Command::new(env!("CARGO_BIN_EXE_faultvet"))
        .args(["diagnose", "--dry-run", "--stderr-file"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(diagnosis.status.success(), "{diagnosis:?}");
    let text = String::from_utf8(diagnosis.stdout).unwrap();
    for fragment in ["A9k2mQ7vX4pL8sR5nT6wY1zB", "PRIVATETAIL"] {
        assert!(!text.contains(fragment), "{text}");
    }
    assert!(text.contains("final marker"), "{text}");
    assert!(out.metadata().unwrap().len() <= capture::MAX_INPUT_BYTES as u64);
}

#[test]
fn repeated_default_run_uses_a_new_path_without_overwriting() {
    let dir = TempDir::new("repeat-run");
    for (message, code) in [("first", 2), ("second", 3)] {
        let script = format!("import sys; print({message:?}); sys.exit({code})");
        let output = invoke_in(&dir.0, &["run", "--", "python3", "-c", &script]);
        assert_eq!(output.status.code(), Some(code));
        assert!(String::from_utf8_lossy(&output.stderr).contains("Saved failure log tail"));
    }
    assert_eq!(
        std::fs::read_to_string(dir.join(".faultvet-last.log")).unwrap(),
        "first\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(".faultvet-last-1.log")).unwrap(),
        "second\n"
    );
}

#[test]
fn save_accepts_non_utf8_log_bytes_as_bytes() {
    let dir = TempDir::new("raw-log");
    let path: &Path = &dir.join("raw");
    run::save(path, b"partial \xff\n").unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"partial \xff\n");
}

/// Starts `run` on a script that prints a line and then keeps going, sends
/// `signal` once the line is out, and returns the exit code and the log.
#[cfg(unix)]
fn interrupt(label: &str, script: &str, signal: &str, whole_group: bool) -> (Option<i32>, String) {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;

    let dir = TempDir::new(label);
    let out = dir.join("signal.log");
    let mut wrapper = Command::new(env!("CARGO_BIN_EXE_faultvet"))
        .args([
            "run",
            "--out",
            out.to_str().unwrap(),
            "--",
            "sh",
            "-c",
            script,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut stderr = BufReader::new(wrapper.stderr.take().unwrap());
    stderr.read_line(&mut line).unwrap();
    let target = format!("{}{}", if whole_group { "-" } else { "" }, wrapper.id());
    assert!(Command::new("kill")
        .args(["-s", signal, "--", &target])
        .status()
        .unwrap()
        .success());
    let code = wrapper.wait().unwrap().code();
    (code, std::fs::read_to_string(&out).unwrap_or_default())
}

#[cfg(unix)]
#[test]
fn an_interrupted_run_still_saves_its_log() {
    let script = "echo 'Error: useful' >&2; exec sleep 20";
    for (signal, group, code) in [
        ("INT", true, 130),
        ("TERM", true, 143),
        ("INT", false, 130),
        ("TERM", false, 143),
    ] {
        let started = std::time::Instant::now();
        let (exit, log) = interrupt("interrupt", script, signal, group);
        assert_eq!(exit, Some(code), "{signal} group={group}");
        assert_eq!(log, "Error: useful\n", "{signal} group={group}");
        // The child was stopped too, not waited out.
        assert!(started.elapsed().as_secs() < 10, "{signal} group={group}");
    }
}

#[cfg(unix)]
#[test]
fn a_background_process_cannot_hold_an_interrupted_run() {
    let started = std::time::Instant::now();
    let script = "sleep 20 & echo 'Error: useful' >&2; wait";
    let (exit, log) = interrupt("held-pipe", script, "TERM", false);
    assert_eq!(exit, Some(143));
    assert_eq!(log, "Error: useful\n");
    assert!(started.elapsed().as_secs() < 10);
}

#[cfg(unix)]
#[test]
fn a_child_that_handles_the_signal_keeps_its_own_exit_code() {
    let script = "trap 'echo cleaned >&2; exit 7' TERM; echo 'Error: useful' >&2; while :; do sleep 0.05; done";
    let (exit, log) = interrupt("trap", script, "TERM", false);
    assert_eq!(exit, Some(7));
    assert_eq!(log, "Error: useful\ncleaned\n");
}

#[test]
fn one_line_longer_than_the_window_keeps_its_end() {
    let dir = TempDir::new("one-line");
    let secret = "A9k2mQ7vX4pL8sR5nT6wY1zB".repeat(12_000);
    for (name, end) in [("bare", ""), ("newline", "\n")] {
        let input = format!("db_password={secret}.PRIVATETAIL TypeError: boom{end}");
        let expected = format!("TypeError: boom{end}");
        assert_eq!(
            capture::tail_str(&input, capture::MAX_INPUT_BYTES),
            expected
        );
        let path = dir.join(name);
        std::fs::write(&path, &input).unwrap();
        assert_eq!(capture::capture_file_tail(&path).unwrap(), expected);

        let out = dir.join(&format!("{name}.log"));
        let script = "import sys; sys.stderr.write(open(sys.argv[1]).read()); sys.exit(3)";
        let output = invoke(&[
            "run",
            "--out",
            out.to_str().unwrap(),
            "--",
            "python3",
            "-c",
            script,
            path.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), expected);
    }
}

#[test]
fn a_cut_just_before_a_spaced_value_drops_the_value_too() {
    // The window opens inside `password`, so the label is gone.
    let rest = " hunter2-orphan ";
    let filler = "word ".repeat(capture::MAX_INPUT_BYTES / 5);
    let filler = &filler[..capture::MAX_INPUT_BYTES - rest.len() - 4];
    let input = format!("{}password{rest}{filler}", "x".repeat(5000));
    let tail = capture::tail_str(&input, capture::MAX_INPUT_BYTES);
    assert!(!tail.is_empty() && !tail.contains("hunter2"));
}

#[test]
fn an_unbroken_run_is_not_reported_as_no_output() {
    let dir = TempDir::new("unbroken");
    let out = dir.join("x.log");
    let script = "import sys; sys.stderr.write('a' * 400000); sys.exit(3)";
    let output = invoke(&[
        "run",
        "--out",
        out.to_str().unwrap(),
        "--",
        "python3",
        "-c",
        script,
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("one unbroken run"), "no reason given");
    assert!(!out.exists());
}
