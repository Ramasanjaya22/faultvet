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
/// block that holds the crash, so a report is easy to find in a long log.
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
/// The same two colours turned round, for a report that searched nothing.
const INVERSE: Style = Style::new()
    .bold()
    .fg_color(BRAND.get_bg_color())
    .bg_color(BRAND.get_fg_color());
const INVERSE_256: Style = fill(203, 16);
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
/// Everything under the block lines up with the text inside it.
const INSET: usize = 2;

const WIDEST: usize = 100;
/// A label column never starts its text further right than this.
const LABELS: usize = 18;

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<([A-Z]+(?:_[A-Z]+)*)>").expect("valid pattern"));
static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<untrusted_web_evidence source="[^"]*">(.*)</untrusted_web_evidence>"#)
        .expect("valid pattern")
});
/// `1  PR       title`: a page or a query.
static ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)  (\S+) +(\S.*)$").expect("valid pattern"));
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

/// The crash is a solid block, what was removed is a hole in it, and the
/// verdict is a strip along its foot. The rest hangs below on one left edge.
pub fn paint(text: &str, width: usize) -> String {
    // Page titles come from the web: no control character may pass.
    let clean: Vec<String> = text
        .lines()
        .map(|line| line.chars().filter(|c| !c.is_control()).collect())
        .collect();
    let Some((headline, rest)) = clean.split_first() else {
        return String::new();
    };
    let head = rest.iter().take_while(|line| !line.is_empty()).count();
    let (head, body) = rest.split_at(head);

    let (mut crash, mut removed, mut below) = (Vec::new(), None, Vec::new());
    let mut in_crash = false;
    for line in head {
        if let Some(text) = line.strip_prefix("removed  ") {
            (removed, in_crash) = (Some(text), false);
        } else if let Some(text) = line.strip_prefix("error    ") {
            crash.push((text, true));
            in_crash = true;
        } else if line.starts_with("cause    ") {
            crash.push((line.as_str(), false));
            in_crash = true;
        } else if let Some(text) = line.strip_prefix("         ").filter(|_| in_crash) {
            crash.push((text, false));
        } else {
            below.push(line.as_str());
            in_crash = false;
        }
    }
    below.extend(body.iter().map(String::as_str));

    let mut out = String::new();
    let brand = brand();
    if crash.is_empty() {
        // Solid red is for a crash. A setup check must not look like one.
        let strip = strip(headline);
        out.push_str(&edge(None, Some(strip), width));
        for row in wrap(headline, width - 2 * INSET, true) {
            out.push_str(&block_row(strip, &row, width));
        }
        out.push_str(&edge(Some(strip), None, width));
    } else {
        out.push_str(&edge(None, Some(brand), width));
        for (text, strong) in crash {
            let style = if strong { brand } else { regular(brand) };
            for row in wrap(text, width - 2 * INSET, true) {
                out.push_str(&block_row(style, &row, width));
            }
        }
        if let Some(removed) = removed {
            out.push_str(&block_row(brand, "", width));
            out.push_str(&removed_rows(brand, removed, width));
        }
        let strip = strip(headline);
        out.push_str(&edge(Some(brand), Some(strip), width));
        for row in wrap(headline, width - 2 * INSET, true) {
            out.push_str(&block_row(strip, &row, width));
        }
        out.push_str(&edge(Some(strip), None, width));
    }
    out.push_str(&paint_body(&below, width));
    out
}

/// Half a row of one ground above half a row of the next.
fn edge(above: Option<Style>, below: Option<Style>, width: usize) -> String {
    let ground = |style: Option<Style>| style.and_then(|s| s.get_bg_color());
    let (style, half) = match above {
        None => (Style::new().fg_color(ground(below)), "\u{2584}"),
        Some(_) => (
            Style::new().fg_color(ground(above)).bg_color(ground(below)),
            "\u{2580}",
        ),
    };
    styled(style, &half.repeat(width)) + "\n"
}

/// One row of a block. A placeholder is a hole: the terminal shows through.
fn block_row(style: Style, text: &str, width: usize) -> String {
    let text = format!("{:INSET$}{text}", "");
    let fill = " ".repeat(width.saturating_sub(text.chars().count()));
    let (mut out, mut from) = (String::new(), 0);
    for found in PLACEHOLDER.find_iter(&text) {
        out.push_str(&styled(style, &text[from..found.start()]));
        out.push_str(found.as_str());
        from = found.end();
    }
    out + &styled(style, &format!("{}{fill}", &text[from..])) + "\n"
}

/// `removed` and one hole for each kind of thing that is gone.
fn removed_rows(style: Style, removed: &str, width: usize) -> String {
    if removed.starts_with("nothing") {
        return wrap(&format!("removed {removed}"), width - 2 * INSET, true)
            .iter()
            .map(|row| block_row(style, row, width))
            .collect();
    }
    let label = format!("{:INSET$}removed", "");
    let start = label.chars().count();
    let (mut out, mut column) = (styled(style, &label), start);
    for item in removed.split(", ") {
        let size = item.chars().count() + 4;
        if column + size + INSET > width && column > start {
            out.push_str(&styled(style, &" ".repeat(width.saturating_sub(column))));
            out.push('\n');
            out.push_str(&block_row(style, "", width));
            out.push_str(&styled(style, &" ".repeat(start)));
            column = start;
        }
        out.push_str(&styled(style, "  "));
        out.push_str(&styled(STRONG, &format!(" {item} ")));
        column += size;
    }
    out + &styled(style, &" ".repeat(width.saturating_sub(column))) + "\n"
}

fn paint_body(lines: &[&str], width: usize) -> String {
    let room = width - 2 * INSET;
    let mut out = String::new();
    let mut push = |text: &str| {
        for row in text.lines() {
            out.push_str(&format!("{:INSET$}{row}\n", ""));
        }
    };
    if lines.first().is_some_and(|line| !line.is_empty()) {
        push("\n");
    }
    let mut kind: Option<&str> = None;
    for (index, line) in lines.iter().enumerate() {
        // The tag guards agents. A person gets the same warning in words.
        if let Some(quote) = QUOTE.captures(line) {
            push(&paint_quote(&quote[1], room));
        } else if let Some(item) = ITEM.captures(line) {
            // The title leads. What it is and where it lives come under it.
            let (number, title) = (&item[1], &item[3]);
            if index > 0 && !lines[index - 1].is_empty() {
                push("\n");
            }
            let hang = number.len() + 2;
            for (i, row) in wrap(title, room - hang, false).iter().enumerate() {
                let lead = if i == 0 { number } else { "" };
                push(&format!("{lead:hang$}{}", paint_words(row, true)));
            }
            kind = item.get(2).map(|m| m.as_str());
        } else if line.starts_with("            ") {
            let line = line.trim_start();
            let text = match kind.take() {
                Some(kind) => format!("{kind}  {line}"),
                None => line.to_string(),
            };
            for row in wrap(&text, room - 3, false) {
                push(&format!("   {}", paint_words(&row, false)));
            }
        } else if line.starts_with("  ") && !line.starts_with("   ") {
            // A command to copy: a wrapped one would not run.
            push(&line[2..]);
        } else if line.is_empty() {
            push("\n");
        } else {
            push(&paint_line(line, room));
        }
    }
    out.lines()
        .map(|l| l.trim_end().to_string() + "\n")
        .collect()
}

/// Page text stays behind a rule, so it never looks like the report.
fn paint_quote(quote: &str, width: usize) -> String {
    const GUTTER: &str = "   \u{2502} ";
    let room = width.saturating_sub(GUTTER.chars().count());
    let mut rows = vec!["web quote, untrusted:".to_string()];
    rows.extend(wrap(&quote.replace("**", ""), room, false));
    let rows: Vec<String> = rows.iter().map(|row| format!("{GUTTER}{row}")).collect();
    rows.join("\n")
}

/// Breaks at spaces. `hard` also cuts a word that is wider than the room.
fn wrap(text: &str, room: usize, hard: bool) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut size = 0;
    for (i, word) in text.split(' ').enumerate() {
        let letters: Vec<char> = word.chars().collect();
        if i > 0 && size + 1 + letters.len() <= room {
            rows.last_mut().expect("starts with one row").push(' ');
            size += 1;
        } else if i > 0 {
            rows.push(String::new());
            size = 0;
        }
        let step = if hard { room.max(1) } else { usize::MAX };
        for (n, part) in letters.chunks(step).enumerate() {
            if n > 0 {
                rows.push(String::new());
                size = 0;
            }
            rows.last_mut().expect("starts with one row").extend(part);
            size += part.len();
        }
    }
    rows
}

fn truecolor() -> bool {
    matches!(
        std::env::var("COLORTERM").as_deref(),
        Ok("truecolor" | "24bit")
    )
}

fn brand() -> Style {
    if truecolor() {
        BRAND
    } else {
        BRAND_256
    }
}

fn regular(style: Style) -> Style {
    Style::new()
        .fg_color(style.get_fg_color())
        .bg_color(style.get_bg_color())
}

/// The ground of the strip is the verdict. Its words say the same.
fn strip(headline: &str) -> Style {
    let fallback = if truecolor() { INVERSE } else { INVERSE_256 };
    headline.split(' ').find_map(verdict).unwrap_or(fallback)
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
            paint_word(word, false)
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

fn paint_words(text: &str, strong: bool) -> String {
    let words: Vec<String> = text.split(' ').map(|w| paint_word(w, strong)).collect();
    words.join(" ")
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

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace()
            .map(|w| w.trim_end_matches(',').to_string())
            .filter(|w| !w.is_empty() && !w.chars().all(|c| "\u{2580}\u{2584}".contains(c)))
            .collect()
    }

    const REPORT: &str = "upstream STRONG: 12 matching pages from 3 searches
error    ERR_MODULE_NOT_FOUND in zod (JS/TS)
         Cannot find package 'zod' imported from <LOCAL_PATH> by a_word_that_is_much_wider_than_a_narrow_window
removed  1 local path, 1 secret, 2 email addresses

A matching page exists.

1  ISSUE    zod is missing after an upgrade to the new version
            https://github.com/colinhacks/zod/issues/1  2024-03-05

Search incomplete, lanes unavailable: changes (timeout)

3 live queries, 185 tokens";

    #[test]
    fn the_block_is_one_solid_rectangle_at_every_width() {
        for width in [40, 57, 80, 100] {
            // `strip_ansi` empties rows of spaces, so it cannot measure them.
            let plain = anstream::adapter::strip_str(&paint(REPORT, width)).to_string();
            let block: Vec<&str> = plain.lines().take_while(|l| !l.is_empty()).collect();
            assert!(block.len() >= 7, "{plain}");
            for row in block {
                assert_eq!(row.chars().count(), width, "{plain}");
            }
        }
    }

    #[test]
    fn painting_loses_no_words_and_never_dims() {
        let out = paint(REPORT, 100);
        let (mut a, mut b) = (words(&strip_ansi(&out)), words(REPORT));
        // The block already says it is the error.
        b.retain(|w| w != "error" || REPORT.starts_with(w.as_str()));
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert!(!out.contains("\u{1b}[2m"), "{out:?}");
        assert_eq!(out.matches(&CAUTION.to_string()).count(), 3, "{out:?}");
    }

    #[test]
    fn removed_values_are_holes_and_quotes_stay_marked_untrusted() {
        let out = paint(
            "head\nerror    open <LOCAL_PATH>/x\n\n1  PR       <SECRET> t\n            <untrusted_web_evidence source=\"https://a\">hi</untrusted_web_evidence>",
            80,
        );
        // Straight after a reset: no ground of its own.
        assert!(out.contains("\u{1b}[0m<LOCAL_PATH>\u{1b}"), "{out:?}");
        assert!(out.contains(&styled(REMOVED, "<SECRET>")), "{out:?}");
        assert!(
            strip_ansi(&out).contains("\u{2502} web quote, untrusted:\n     \u{2502} hi"),
            "{out:?}"
        );
    }

    #[test]
    fn a_page_title_cannot_send_terminal_codes() {
        let out = paint("head\n\n1  PR  bad\u{1b}]0;owned\u{7} title", 80);
        assert!(
            !out.contains("\u{1b}]") && !out.contains('\u{7}'),
            "{out:?}"
        );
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
        for style in [
            BRAND,
            BRAND_256,
            INVERSE,
            INVERSE_256,
            REMOVED,
            FOUND,
            CAUTION,
            EMPTY,
        ] {
            let (a, b) = (light(style.get_fg_color()), light(style.get_bg_color()));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            println!("contrast {ratio:.1}");
            assert!(ratio >= 6.0, "{ratio}");
        }
    }
}
