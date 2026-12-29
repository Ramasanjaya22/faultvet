//! Colour and wrapping for a person at a terminal. Agents and pipes get the
//! same report untouched, so nothing here may add or hide a fact.
//!
//! Colour never carries meaning alone: every mark is also a written word. A
//! mark sets its own text and background, so it stays readable on any theme.
//! Nothing is dimmed, because faint text is unreadable on many themes.

use std::io::IsTerminal;
use std::sync::LazyLock;

use anstream::{AutoStream, ColorChoice};
use anstyle::{Ansi256Color, Style};
use regex::Regex;

const fn fill(text: u8, ground: u8) -> Style {
    Style::new()
        .bold()
        .fg_color(Some(anstyle::Color::Ansi256(Ansi256Color(text))))
        .bg_color(Some(anstyle::Color::Ansi256(Ansi256Color(ground))))
}
/// The README colours (`RED` and `INK` in `scripts/readme-visuals.py`), for the
/// first line, so a report is easy to find in a long log.
const BRAND: Style = Style::new()
    .bold()
    .fg_color(Some(anstyle::Color::Rgb(anstyle::RgbColor(
        0x19, 0x04, 0x02,
    ))))
    .bg_color(Some(anstyle::Color::Rgb(anstyle::RgbColor(
        0xff, 0x4f, 0x36,
    ))));
/// The nearest match for terminals that do not announce 24-bit colour.
const BRAND_256: Style = fill(16, 203);
/// White on dark red, darker than the brand red: taken out of the log.
const REMOVED: Style = fill(231, 124);
/// White on blue: a matching page exists.
const FOUND: Style = fill(231, 25);
/// Black on yellow: weak, missing or incomplete.
const CAUTION: Style = fill(16, 220);
/// Black on grey: nothing found.
const EMPTY: Style = fill(16, 250);
const STRONG: Style = Style::new().bold();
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
        } else if index == 0 {
            out.push_str(&paint_headline(&line, width));
        } else {
            out.push_str(&paint_line(&line, width));
        }
        out.push('\n');
    }
    out
}

/// Page text stays behind a rule, so it never looks like the report.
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
    let lines: Vec<String> = lines.iter().map(|line| format!("{GUTTER}{line}")).collect();
    lines.join("\n")
}

fn brand() -> Style {
    match std::env::var("COLORTERM").as_deref() {
        Ok("truecolor" | "24bit") => BRAND,
        _ => BRAND_256,
    }
}

/// A bar across the whole report width, with the verdict marked inside it.
fn paint_headline(line: &str, width: usize) -> String {
    let brand = brand();
    let mut rows = vec![String::new()];
    for (i, word) in line.split(' ').enumerate() {
        let row = rows.last_mut().expect("starts with one row");
        if i > 0 && row.chars().count() + 1 + word.chars().count() > width {
            rows.push(word.to_string());
        } else {
            if i > 0 {
                row.push(' ');
            }
            row.push_str(word);
        }
    }
    let rows: Vec<String> = rows
        .iter()
        .map(|row| {
            let row = format!("{row:<width$}");
            let found = row
                .split(' ')
                .find_map(|word| Some((word.trim_end_matches(':'), verdict(word)?)));
            match found.and_then(|(word, style)| Some((row.split_once(word)?, word, style))) {
                Some(((before, after), word, style)) => {
                    styled(brand, before) + &styled(style, word) + &styled(brand, after)
                }
                None => styled(brand, &row),
            }
        })
        .collect();
    rows.join("\n")
}

fn paint_line(line: &str, width: usize) -> String {
    let label = LABEL
        .find(line)
        .map(|m| m.end())
        .filter(|end| *end <= LABELS)
        .unwrap_or(0);
    let (label, body) = line.split_at(label);
    let indent = label.chars().count();
    let name = label.trim();
    let mut out = match name {
        "" => label.to_string(),
        // The same mark as the placeholders, so this row explains them.
        "removed" if !body.starts_with("nothing") => mark(REMOVED, name, label),
        _ => mark(STRONG, name, label),
    };
    let caution = match name {
        "key" => body.find("not set"),
        "skill" => body.find("not installed"),
        "" => body.starts_with("Search incomplete").then_some(0),
        _ => None,
    };
    let (mut column, mut at, mut marked) = (indent, 0, false);
    for (i, word) in body.split(' ').enumerate() {
        let size = word.chars().count();
        // Two words: "not set", "not installed", "Search incomplete".
        let warned = caution.is_some_and(|start| {
            at >= start && body[start..at].matches(' ').count() < 2 && !word.is_empty()
        });
        if i > 0 {
            if column + 1 + size > width && column > indent {
                out.push('\n');
                out.push_str(&" ".repeat(indent));
                column = indent;
            } else {
                // One mark for the phrase, without a gap in the middle.
                out.push_str(&if warned && marked {
                    styled(CAUTION, " ")
                } else {
                    " ".to_string()
                });
                column += 1;
            }
        }
        column += size;
        marked = warned;
        out.push_str(&if warned {
            let bare = word.trim_end_matches([',', '.']);
            mark(CAUTION, bare, word)
        } else {
            paint_word(word, name == "error")
        });
        at += word.len() + 1;
    }
    out
}

fn verdict(word: &str) -> Option<Style> {
    match word {
        "STRONG:" => Some(FOUND),
        "WEAK:" => Some(CAUTION),
        "NONE:" => Some(EMPTY),
        _ => None,
    }
}

/// Styles `part` where it stands in `whole`; the rest stays as it is.
fn mark(style: Style, part: &str, whole: &str) -> String {
    whole.replacen(part, &styled(style, part), 1)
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
    for found in PLACEHOLDER.find_iter(word) {
        out.push_str(&base(&word[from..found.start()]));
        out.push_str(&styled(REMOVED, found.as_str()));
        from = found.end();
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
        assert!(out.contains(&styled(REMOVED, "<LOCAL_PATH>")), "{out:?}");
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

    #[test]
    fn painting_changes_no_words_and_never_dims() {
        for line in [
            "upstream STRONG: 1 matching page",
            "removed  1 local path",
            "Search incomplete, lanes unavailable: issues",
            "key       EXA_API_KEY not set (live searches need it)",
        ] {
            for text in [line.to_string(), format!("head\n{line}")] {
                let out = paint(&text, 100);
                let plain = strip_ansi(&out);
                let rows: Vec<&str> = plain.lines().map(str::trim_end).collect();
                assert_eq!(rows.join("\n"), text);
                assert!(!out.contains("\u{1b}[2m"), "{out:?}");
            }
        }
        let out = paint("head\nSearch incomplete, lanes unavailable: x", 100);
        assert_eq!(out.matches(&CAUTION.to_string()).count(), 3, "{out:?}");
    }

    #[test]
    fn the_first_line_is_a_bar_of_one_width_even_when_it_wraps() {
        let out = paint(
            "upstream STRONG: 12 matching pages from 3 searches\nerror    x",
            40,
        );
        assert!(out.contains(&styled(FOUND, "STRONG")), "{out:?}");
        let plain = strip_ansi(&out);
        let sizes: Vec<usize> = plain.lines().map(|l| l.chars().count()).collect();
        assert_eq!(sizes[..2], [40, 40], "{plain}");
    }

    /// WCAG AA asks for 4.5:1.
    #[test]
    fn every_mark_has_strong_contrast() {
        let light = |color: Option<anstyle::Color>| {
            let rgb = match color {
                Some(anstyle::Color::Rgb(c)) => [c.0, c.1, c.2],
                Some(anstyle::Color::Ansi256(c)) if c.0 >= 232 => [8 + 10 * (c.0 - 232); 3],
                Some(anstyle::Color::Ansi256(c)) => {
                    let n = c.0 - 16;
                    [n / 36, n / 6 % 6, n % 6].map(|c| if c == 0 { 0 } else { 55 + 40 * c })
                }
                other => panic!("{other:?}"),
            };
            let [r, g, b] = rgb.map(|c| {
                let c = f64::from(c) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        for style in [BRAND, BRAND_256, REMOVED, FOUND, CAUTION, EMPTY] {
            let (a, b) = (light(style.get_fg_color()), light(style.get_bg_color()));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            println!("contrast {ratio:.1}");
            assert!(ratio >= 6.0, "{ratio}");
        }
    }
}
