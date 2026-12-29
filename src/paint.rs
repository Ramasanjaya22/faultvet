//! Colour and wrapping for a person at a terminal. Agents and pipes get the
//! same report untouched, so nothing here may add or hide a fact.

use std::io::IsTerminal;
use std::sync::LazyLock;

use anstream::{AutoStream, ColorChoice};
use anstyle::{Ansi256Color, Style};
use regex::Regex;

/// What the scrubber removed is the one thing that gets a colour.
const REMOVED: Style = Style::new()
    .bg_color(Some(anstyle::Color::Ansi256(Ansi256Color(203))))
    .fg_color(Some(anstyle::Color::Ansi256(Ansi256Color(16))));
const STRONG: Style = Style::new().bold();
const QUIET: Style = Style::new().dimmed();
const LINK: Style = Style::new().underline();

const WIDEST: usize = 100;
/// A label column never starts its text further right than this.
const LABELS: usize = 18;

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<([A-Z]+(?:_[A-Z]+)*)>").expect("valid pattern"));
static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<untrusted_web_evidence source="[^"]*">(.*)</untrusted_web_evidence>"#)
        .expect("valid pattern")
});
/// `label  text`, `1  PR  title`: everything up to the last column gap.
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?: *\S+(?: \S+)?)?(?:  +\S+)?  +").expect("valid pattern"));

/// The width to paint for, or `None` when the stream should stay plain.
pub fn width<S: IsTerminal + anstream::stream::RawStream>(stream: &S) -> Option<usize> {
    if AutoStream::choice(stream) == ColorChoice::Never {
        return None;
    }
    let columns = terminal_size::terminal_size().map_or(80, |(w, _)| usize::from(w.0));
    Some(columns.clamp(40, WIDEST))
}

pub fn paint(text: &str, width: usize) -> String {
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        // Page titles come from the web: no control character may pass.
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        // The tag guards agents. A person gets the same warning in words.
        if let Some(quote) = QUOTE.captures(&line) {
            out.push_str(&paint_quote(&quote[1], width));
        } else if line.starts_with("  ") && !line.starts_with("   ") {
            // A command to copy: a wrapped one would not run.
            out.push_str(&line);
        } else {
            out.push_str(&paint_line(&line, index == 0, width));
        }
        out.push('\n');
    }
    out
}

/// Page text stays quiet behind a rule, so it never looks like the report.
fn paint_quote(quote: &str, width: usize) -> String {
    const GUTTER: &str = "            \u{2502} ";
    let room = width.saturating_sub(GUTTER.chars().count());
    let text = format!("web quote, untrusted: {}", quote.replace("**", ""));
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let last = lines.last_mut().expect("starts with one line");
        if last.is_empty() {
            last.push_str(word);
        } else if last.chars().count() + 1 + word.chars().count() <= room {
            last.push(' ');
            last.push_str(word);
        } else {
            lines.push(word.to_string());
        }
    }
    let lines: Vec<String> = lines
        .iter()
        .map(|line| styled(QUIET, &format!("{GUTTER}{line}")))
        .collect();
    lines.join("\n")
}

fn paint_line(line: &str, headline: bool, width: usize) -> String {
    let label = LABEL
        .find(line)
        .map(|m| m.end())
        .filter(|end| *end <= LABELS && !headline)
        .unwrap_or(0);
    let (label, body) = line.split_at(label);
    let indent = label.chars().count();
    let mut out = if label.trim().is_empty() {
        label.to_string()
    } else {
        styled(QUIET, label)
    };
    let mut column = indent;
    for (i, word) in body.split(' ').enumerate() {
        let shown = PLACEHOLDER.replace_all(word, |c: &regex::Captures<'_>| {
            format!(" {} ", c[1].to_lowercase().replace('_', " "))
        });
        let size = shown.chars().count();
        if i > 0 {
            if column + 1 + size > width && column > indent {
                out.push('\n');
                out.push_str(&" ".repeat(indent));
                column = indent;
            } else {
                out.push(' ');
                column += 1;
            }
        }
        column += size;
        out.push_str(&paint_word(word, headline || label.trim_end() == "error"));
    }
    out
}

fn paint_word(word: &str, strong: bool) -> String {
    if word.starts_with("https://") {
        return styled(LINK, word);
    }
    let base = |text: &str| match text {
        "" => String::new(),
        _ if strong => styled(STRONG, text),
        _ => text.to_string(),
    };
    let (mut out, mut from) = (String::new(), 0);
    for found in PLACEHOLDER.captures_iter(word) {
        let whole = found.get(0).expect("group 0 always matches");
        out.push_str(&base(&word[from..whole.start()]));
        let name = found[1].to_lowercase().replace('_', " ");
        out.push_str(&styled(REMOVED, &format!(" {name} ")));
        from = whole.end();
    }
    out + &base(&word[from..])
}

fn styled(style: Style, text: &str) -> String {
    format!("{style}{text}{style:#}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::strip_ansi;

    #[test]
    fn long_lines_wrap_under_their_own_column() {
        let text = "error    one two three four five six seven eight nine ten eleven";
        let plain = strip_ansi(&paint(&format!("head\n{text}"), 40));
        let lines: Vec<&str> = plain.lines().collect();
        assert!(lines.iter().all(|l| l.chars().count() <= 40), "{plain}");
        assert!(lines[2].starts_with("         s"), "{plain}");
        let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(words(&lines[1..].join(" ")), words(text));
    }

    #[test]
    fn removed_values_become_blocks_and_quotes_stay_marked_untrusted() {
        let out = paint(
            "head\nopen <LOCAL_PATH>/x\n   <untrusted_web_evidence source=\"https://a\">hi</untrusted_web_evidence>",
            80,
        );
        assert!(out.contains(&styled(REMOVED, " local path ")), "{out:?}");
        assert!(
            strip_ansi(&out).contains("web quote, untrusted: hi"),
            "{out:?}"
        );
    }

    #[test]
    fn a_page_title_cannot_send_terminal_codes() {
        let out = paint("head\n1  PR  bad\u{1b}]0;owned\u{7} title", 80);
        assert!(
            !out.contains("\u{1b}]") && !out.contains('\u{7}'),
            "{out:?}"
        );
    }
}
