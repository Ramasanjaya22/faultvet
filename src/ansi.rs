//! Deterministic terminal escape stripper and line-ending normalizer.
//! Runs before the scrubber and the distillers.

use std::sync::LazyLock;

use regex::Regex;

static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        // OSC (title, hyperlinks), terminated by BEL or ST; unterminated ends at the line.
        r"(?:\x1b\]|\x{9d})[^\x07\x1b\x{9c}\n]*(?:\x07|\x1b\\|\x{9c})?",
        // DCS, SOS, PM, APC strings.
        r"|\x1b[PX^_][^\x1b\n]*(?:\x1b\\)?",
        // CSI.
        r"|(?:\x1b\[|\x{9b})[0-?]*[ -/]*[@-~]",
        // Any other escape sequence.
        r"|\x1b[ -/]*[0-~]",
    ))
    .expect("escape regex")
});

/// Removes escape sequences, `\r` overwrites and stray control characters.
pub fn strip_ansi(input: &str) -> String {
    let no_escapes = ESCAPES.replace_all(input, "");
    let unix = no_escapes.replace("\r\n", "\n");
    let mut out = String::with_capacity(unix.len());
    for (i, line) in unix.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        // A bare `\r` redraws the line (progress bars): keep what was drawn last.
        let visible = line
            .rsplit('\r')
            .find(|part| !part.trim().is_empty())
            .unwrap_or("");
        push_printable(&mut out, visible);
    }
    out
}

fn push_printable(out: &mut String, line: &str) {
    let start = out.len();
    for c in line.chars() {
        match c {
            '\t' => out.push(c),
            '\u{8}' => {
                if out.len() > start {
                    out.pop();
                }
            }
            // Zero-width and bidirectional controls can split a token in two.
            '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}
