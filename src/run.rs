//! Execute one child directly, forward both output streams, and retain a
//! bounded tail. No shell is involved, even when arguments look like shell code.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::capture::MAX_INPUT_BYTES;

#[derive(Debug, Default)]
pub struct Tail {
    bytes: VecDeque<u8>,
    total: usize,
}

impl Tail {
    pub fn push(&mut self, mut input: &[u8]) {
        self.total = self.total.saturating_add(input.len());
        if input.len() >= MAX_INPUT_BYTES {
            self.bytes.clear();
            input = &input[input.len() - MAX_INPUT_BYTES..];
        }
        let excess = (self.bytes.len() + input.len()).saturating_sub(MAX_INPUT_BYTES);
        self.bytes.drain(..excess);
        self.bytes.extend(input);
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }

    pub fn total(&self) -> usize {
        self.total
    }
}

pub fn run(
    out: &Path,
    argv: Vec<OsString>,
    dir: Option<&Path>,
    env: Vec<(OsString, OsString)>,
) -> i32 {
    let Some((program, args)) = argv.split_first() else {
        eprintln!("faultvet: empty command");
        return 2;
    };
    match spawn_and_tee(program, args, dir, env) {
        Ok((status, stderr, stdout)) => {
            let code = child_code(status);
            if code != 0 {
                let out = if out == Path::new(".faultvet-last.log") {
                    fresh_default_log(out)
                } else {
                    out.to_path_buf()
                };
                let chosen = if stderr.is_empty() { stdout } else { stderr };
                match crate::capture::capture_tail(&chosen) {
                    text if text.is_empty() => {
                        eprintln!("faultvet: child failed without output; no log written");
                    }
                    text => {
                        if let Err(error) = save(&out, text.as_bytes()) {
                            eprintln!(
                                "faultvet: could not save log (child exit status unchanged): {error}"
                            );
                        } else {
                            eprintln!(
                                "[faultvet] Saved failure log tail to {}. Pass stderr_file=\"{}\" to diagnose_error.",
                                out.display(),
                                out.display()
                            );
                        }
                    }
                }
            }
            code
        }
        Err(error) => {
            eprintln!("faultvet: cannot start {program:?}: {error}");
            127
        }
    }
}

fn spawn_and_tee(
    program: &OsStr,
    args: &[OsString],
    dir: Option<&Path>,
    env: Vec<(OsString, OsString)>,
) -> std::io::Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    for (name, value) in env {
        command.env(name, value);
    }
    let mut child = command.spawn()?;
    let mut child_out = child.stdout.take().expect("stdout was piped");
    let mut child_err = child.stderr.take().expect("stderr was piped");
    // Drain concurrently: two full pipes otherwise deadlock the child.
    let stdout = std::thread::spawn(move || tee(&mut child_out, std::io::stdout()));
    let stderr = std::thread::spawn(move || tee(&mut child_err, std::io::stderr()));
    let status = child.wait()?;
    let stderr = stderr.join().unwrap_or_default();
    let stdout = stdout.join().unwrap_or_default();
    Ok((status, stderr, stdout))
}

fn tee<R: Read, W: Write>(input: &mut R, mut sink: W) -> Vec<u8> {
    let mut tail = Tail::default();
    let mut buffer = [0; 32 * 1024];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                // A closed terminal pipe must not kill the monitored child.
                let _ = sink.write_all(&buffer[..n]);
                let _ = sink.flush();
                tail.push(&buffer[..n]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let mut bytes = tail.bytes();
    if tail.total() > bytes.len() {
        // Match file capture: a cut cannot preserve a secret's orphaned tail.
        let cut = bytes
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| i + 1);
        bytes.drain(..cut);
    }
    bytes
}

#[cfg(unix)]
fn child_code(status: ExitStatus) -> i32 {
    status
        .signal()
        .map_or_else(|| status.code().unwrap_or(127), |signal| 128 + signal)
}

#[cfg(not(unix))]
fn child_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(127)
}

/// Create-new is fail closed: neither an earlier log nor another person's
/// file is truncated. A malicious symlink can never become a log destination.
fn fresh_default_log(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    (1u64..)
        .map(|n| path.with_file_name(format!(".faultvet-last-{n}.log")))
        .find(|candidate| !candidate.exists())
        .expect("a finite collection of failure logs leaves a fresh name")
}

/// Atomically creates a new mode-0600 log. Existing paths, including paths
/// previously written by faultvet, are never truncated. A repeated default
/// capture uses the fresh numbered path printed in the diagnostic pointer.
/// Explicit `--out` collisions are still errors; successful children never
/// touch disk.
pub fn save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::fs::OpenOptions;

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}
