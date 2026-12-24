//! Bounded, tail-preserving input capture.
//!
//! When input is cut, the partial first line is discarded: a secret or path
//! sliced in half would lose the prefix the scrubber recognises it by.

use std::io::{self, Read};

/// Only the last 256 KB of input are ever looked at.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// Reads `reader` to the end, keeping at most the last `cap` bytes.
pub fn read_tail<R: Read>(mut reader: R, cap: usize) -> io::Result<String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let mut dropped = false;
    let mut encoding = None;
    loop {
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        buf.extend_from_slice(&chunk[..n]);
        if encoding.is_none() && buf.len() >= 2 {
            encoding = Some(Encoding::sniff(&buf));
        }
        if buf.len() > cap.saturating_mul(2) {
            // Drain an even count so UTF-16 code units stay aligned.
            let cut = (buf.len() - cap) & !1;
            buf.drain(..cut);
            dropped = true;
        }
    }
    if buf.len() > cap {
        let cut = (buf.len() - cap + 1) & !1;
        buf.drain(..cut);
        dropped = true;
    }
    let text = encoding.unwrap_or(Encoding::Utf8).decode(&buf);
    Ok(if dropped {
        drop_partial_line(&text).to_string()
    } else {
        text
    })
}

/// [`read_tail`] over bytes already in memory, at [`MAX_INPUT_BYTES`].
pub fn capture_tail(input: &[u8]) -> String {
    read_tail(input, MAX_INPUT_BYTES).expect("reading from a slice cannot fail")
}

/// The same bound for input that already arrived as a string (MCP).
pub fn tail_str(input: &str, cap: usize) -> &str {
    if input.len() <= cap {
        return input;
    }
    let mut start = input.len() - cap;
    while !input.is_char_boundary(start) {
        start += 1;
    }
    drop_partial_line(&input[start..])
}

/// Fails closed: a cut input without any line break yields nothing.
fn drop_partial_line(tail: &str) -> &str {
    tail.find('\n').map_or("", |i| &tail[i + 1..])
}

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    /// PowerShell redirection writes UTF-16 with a byte order mark.
    fn sniff(head: &[u8]) -> Self {
        match head {
            [0xFF, 0xFE, ..] => Self::Utf16Le,
            [0xFE, 0xFF, ..] => Self::Utf16Be,
            _ => Self::Utf8,
        }
    }

    fn decode(self, bytes: &[u8]) -> String {
        let unit = |pair: &[u8; 2]| match self {
            Self::Utf16Be => u16::from_be_bytes(*pair),
            _ => u16::from_le_bytes(*pair),
        };
        match self {
            Self::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            _ => char::decode_utf16(bytes.as_chunks::<2>().0.iter().map(unit))
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        }
    }
}
