//! Execute one child directly, forward both output streams, and retain a
//! bounded tail. No shell is involved, even when arguments look like shell code.
//!
//! Ctrl-C and SIGTERM end the child, not the wrapper: it stays to save the log.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::capture::{partial_line_end, MAX_INPUT_BYTES};

/// How often to look whether the child has exited.
const POLL: Duration = Duration::from_millis(20);
/// After a signal: how long a background process may hold the pipes open.
const DRAIN_GRACE: Duration = Duration::from_millis(500);
/// A signal this long after the first one means "stop waiting". Sooner, it is
/// the same request delivered twice, as `timeout` does.
const REPEAT_AFTER: Duration = Duration::from_secs(1);

/// Never `eprintln!`: it panics when the terminal pipe is already closed.
fn note(message: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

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

    /// The bytes without what the cut left of a line. Matches file capture: a
    /// cut cannot preserve a secret's orphaned tail.
    fn usable(&self) -> Vec<u8> {
        let mut bytes = self.bytes();
        if self.total > bytes.len() {
            bytes.drain(..partial_line_end(&bytes));
        }
        bytes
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
        Ok(ended) => {
            if ended.code != 0 {
                save_failure(out, &ended);
            }
            ended.code
        }
        Err(error) => {
            note(format_args!("faultvet: cannot start {program:?}: {error}"));
            127
        }
    }
}

/// The path as one shell argument, safe to copy.
fn shell_word(path: &Path) -> String {
    let text = path.display().to_string();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    if text.chars().all(plain) {
        text
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

fn save_failure(out: &Path, ended: &Ended) {
    let chosen = if ended.stderr.total() == 0 {
        &ended.stdout
    } else {
        &ended.stderr
    };
    if chosen.total() == 0 {
        return note(format_args!(
            "faultvet: child failed without output; no log written"
        ));
    }
    let text = crate::capture::capture_tail(&chosen.usable());
    if text.is_empty() {
        return note(format_args!(
            "faultvet: the last 256 KB of output are one unbroken run of text; no log written"
        ));
    }
    let out = if out == Path::new(".faultvet-last.log") {
        fresh_default_log(out)
    } else {
        out.to_path_buf()
    };
    let painted = crate::paint::width(&std::io::stderr());
    match save(&out, text.as_bytes()) {
        Err(error) => note(format_args!(
            "faultvet: could not save log (child exit status unchanged): {error}"
        )),
        Ok(()) if painted.is_some() => note(format_args!(
            "\n{}\n  log   {}\n  next  faultvet diagnose --dry-run --stderr-file {}",
            crate::paint::paint("faultvet saved the failure", painted.unwrap_or(80)),
            out.display(),
            shell_word(&out)
        )),
        Ok(()) => note(format_args!(
            "[faultvet] Saved failure log tail to {}. Pass stderr_file=\"{}\" to diagnose_error.",
            out.display(),
            out.display()
        )),
    }
}

/// How the child ended and what it printed.
struct Ended {
    code: i32,
    stderr: Tail,
    stdout: Tail,
}

enum Event {
    /// One of the two output streams closed.
    Closed,
    Signal(Interrupt),
}

/// A signal that asked the wrapper to stop.
struct Interrupt {
    number: i32,
    /// Sent by a process. The terminal sends Ctrl-C to the child as well, and
    /// a second one makes many tools quit without cleaning up.
    forward: bool,
}

fn spawn_and_tee(
    program: &OsStr,
    args: &[OsString],
    dir: Option<&Path>,
    env: Vec<(OsString, OsString)>,
) -> std::io::Result<Ended> {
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
    let child_out = child.stdout.take().expect("stdout was piped");
    let child_err = child.stderr.take().expect("stderr was piped");
    let (events, inbox) = channel();
    // After the spawn, so the child inherits the caller's signal settings.
    #[cfg(unix)]
    watch_signals(events.clone());
    // Drain concurrently: two full pipes otherwise deadlock the child.
    let stdout = tee(child_out, std::io::stdout(), events.clone());
    let stderr = tee(child_err, std::io::stderr(), events);

    let mut status: Option<ExitStatus> = None;
    let mut open = 2;
    // The first signal, and since when only its grace period is left.
    let mut interrupted: Option<(i32, Instant)> = None;
    let mut grace_from: Option<Instant> = None;
    loop {
        if status.is_none() {
            status = child.try_wait()?;
        }
        if status.is_some() {
            if open == 0 {
                break;
            }
            if interrupted.is_some()
                && grace_from.get_or_insert_with(Instant::now).elapsed() >= DRAIN_GRACE
            {
                break;
            }
        }
        match inbox.recv_timeout(POLL) {
            Ok(Event::Closed) => open -= 1,
            Ok(Event::Signal(signal)) => {
                if interrupted.is_some_and(|(_, at)| at.elapsed() >= REPEAT_AFTER) {
                    break;
                }
                interrupted.get_or_insert((signal.number, Instant::now()));
                if signal.forward && status.is_none() {
                    forward(&child, signal.number);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(POLL),
        }
    }
    let code = match (status, interrupted) {
        (Some(status), _) => child_code(status),
        (None, Some((number, _))) => 128 + number,
        (None, None) => 127,
    };
    let take = |tail: Arc<Mutex<Tail>>| {
        std::mem::take(&mut *tail.lock().unwrap_or_else(PoisonError::into_inner))
    };
    Ok(Ended {
        code,
        stderr: take(stderr),
        stdout: take(stdout),
    })
}

/// Reports SIGINT and SIGTERM instead of letting them end this process.
#[cfg(unix)]
fn watch_signals(events: Sender<Event>) {
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::iterator::{exfiltrator::origin::WithOrigin, SignalsInfo};

    // Without handlers a signal ends the wrapper, as it would any program.
    let Ok(mut signals) = SignalsInfo::<WithOrigin>::new([SIGINT, SIGTERM]) else {
        return;
    };
    std::thread::spawn(move || {
        for origin in signals.forever() {
            let signal = Interrupt {
                number: origin.signal,
                forward: origin.process.is_some(),
            };
            if events.send(Event::Signal(signal)).is_err() {
                break;
            }
        }
    });
}

/// The child has not been reaped yet, so its process ID is still its own.
#[cfg(unix)]
fn forward(child: &Child, number: i32) {
    use nix::sys::signal::{kill, Signal};

    if let (Ok(pid), Ok(signal)) = (i32::try_from(child.id()), Signal::try_from(number)) {
        let _ = kill(nix::unistd::Pid::from_raw(pid), signal);
    }
}

#[cfg(not(unix))]
fn forward(_: &Child, _: i32) {}

/// Copies `input` to `sink` on its own thread. The tail is shared, so it can be
/// read while a background process still holds the pipe open.
fn tee<R, W>(mut input: R, mut sink: W, events: Sender<Event>) -> Arc<Mutex<Tail>>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let tail = Arc::new(Mutex::new(Tail::default()));
    let shared = Arc::clone(&tail);
    std::thread::spawn(move || {
        let mut buffer = [0; 32 * 1024];
        loop {
            match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    // Kept first: a blocked terminal must not hold back the log.
                    shared
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(&buffer[..n]);
                    // A closed terminal pipe must not kill the monitored child.
                    let _ = sink.write_all(&buffer[..n]);
                    let _ = sink.flush();
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = events.send(Event::Closed);
    });
    tail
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
