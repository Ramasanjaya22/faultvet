//! `faultvet doctor`: what is set up on this machine. It reads, and writes
//! nothing but its own output.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::pipeline::{self, InputError, Request};
use crate::search::exa;

/// A small failure of the usual shape, with something to scrub.
const SAMPLE: &str = "\x1b[31mError\x1b[0m [ERR_MODULE_NOT_FOUND]: Cannot find package 'zod' \
imported from /home/sample/app/src/index.js\n    at async /home/sample/app/src/index.js:1:1\n\
auth: Bearer sk-sample0000000000000000 from 10.0.0.7\n";

/// The directories agents load skills from, in the order one is suggested.
const AGENT_DIRS: &[&str] = &[".agents", ".claude", ".cursor"];
const MAX_SKILL_BYTES: u64 = 64 * 1024;

/// `skill` is the copy bundled into this binary.
pub fn report(project: &Path, skill: &str) -> Result<String, InputError> {
    let mut out = format!(
        "faultvet {} doctor: read-only, no network calls\n\n",
        env!("CARGO_PKG_VERSION")
    );
    let key = if exa::key_from_env().is_some() {
        "set"
    } else {
        "not set (live searches need it, --dry-run does not)"
    };
    out.push_str(&format!("key       EXA_API_KEY {key}\n"));

    // The first run also compiles the patterns, as every CLI run does. The MCP
    // server pays that once.
    let first = time_pipeline()?;
    let repeat = time_pipeline()?;
    out.push_str(&format!(
        "pipeline  {} first run, {} repeat, on a built-in sample\n",
        milliseconds(first),
        milliseconds(repeat)
    ));

    let mut folders = String::new();
    let mut installed = false;
    let mut suggested = None;
    for dir in AGENT_DIRS {
        let base = project.join(dir);
        let file = base.join("skills/faultvet/SKILL.md");
        let status = match read_skill(&file) {
            Some(found) => {
                installed = true;
                if found.replace("\r\n", "\n") == skill.replace("\r\n", "\n") {
                    "installed, same as this binary's"
                } else {
                    "installed, differs from this binary's"
                }
            }
            None if base.is_dir() => {
                suggested.get_or_insert(*dir);
                "not installed"
            }
            None => "no folder",
        };
        folders.push_str(&format!("          {dir}/skills: {status}\n"));
    }
    let state = if installed {
        "installed"
    } else {
        "not installed"
    };
    out.push_str(&format!(
        "skill     {state} in {}\n{folders}",
        project.display()
    ));
    if !installed {
        let dir = suggested.unwrap_or(AGENT_DIRS[0]);
        out.push_str(&format!(
            "\nTo install it, from that directory:\n  mkdir -p {dir}/skills/faultvet\n  faultvet print-skill > {dir}/skills/faultvet/SKILL.md\n"
        ));
    }
    Ok(out)
}

fn time_pipeline() -> Result<Duration, InputError> {
    let request = Request {
        stderr: SAMPLE.to_string(),
        ..Request::default()
    };
    let start = Instant::now();
    std::hint::black_box(pipeline::prepare_local(&request)?);
    Ok(start.elapsed())
}

fn milliseconds(time: Duration) -> String {
    format!("{:.2} ms", time.as_secs_f64() * 1000.0)
}

/// The installed skill, if it is a readable file.
fn read_skill(path: &Path) -> Option<String> {
    // Opening something like a pipe could block for ever.
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_SKILL_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}
