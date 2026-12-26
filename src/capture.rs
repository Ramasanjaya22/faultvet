//! Bounded, tail-preserving input capture.
//!
//! When input is cut, the partial first line is discarded: a secret or path
//! sliced in half would lose the prefix the scrubber recognises it by. If that
//! line is all there is, only its start is discarded; see [`partial_line_end`].

use std::io::{self, Read, Seek, SeekFrom};
use std::{fs, path::Path};

/// Only the last 256 KB of input are ever looked at.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// Reads `reader` to the end, keeping at most the last `cap` bytes.
pub fn read_tail<R: Read>(reader: R, cap: usize) -> io::Result<String> {
    read_tail_from(reader, cap, None, false)
}

fn read_tail_from<R: Read>(
    mut reader: R,
    cap: usize,
    mut encoding: Option<Encoding>,
    mut dropped: bool,
) -> io::Result<String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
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
        into_budget_tail(&mut buf, cap);
        dropped = true;
    }
    let text = encoding.unwrap_or(Encoding::Utf8).decode(&buf);
    // Lossy UTF-8 replacement can be larger than its source bytes. Keep the
    // public string bounded too, at a character boundary. Discard exactly one
    // partial first line, whether the bound came from bytes or decoded chars.
    let bounded = slice_tail(&text, cap);
    Ok(if dropped || bounded.len() < text.len() {
        drop_partial_line(bounded).to_string()
    } else {
        bounded.to_string()
    })
}

/// Read only a log file's bounded tail, rejecting every other kind of path.
pub fn capture_file_tail(path: &Path) -> io::Result<String> {
    fn invalid(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, message)
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(invalid("stderr_file must not be a symlink"));
    }
    if !metadata.is_file() {
        return Err(invalid("stderr_file must be a regular file"));
    }
    let mut file = fs::File::open(path)?;
    // Check after opening too: a path is not a guarantee about its inode.
    if !file.metadata()?.is_file() {
        return Err(invalid("stderr_file must be a regular file"));
    }
    if metadata.len() > MAX_INPUT_BYTES as u64 {
        let mut bom = [0; 2];
        file.read_exact(&mut bom)?;
        // Both the BOM and UTF-16 code units start at even offsets. Reading
        // the head and seeking from the start preserves that alignment.
        let start = (metadata.len() - MAX_INPUT_BYTES as u64 + 1) & !1;
        file.seek(SeekFrom::Start(start))?;
        return read_tail_from(file, MAX_INPUT_BYTES, Some(Encoding::sniff(&bom)), true);
    }
    read_tail(file, MAX_INPUT_BYTES)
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
    drop_partial_line(slice_tail(input, cap))
}

fn into_budget_tail(bytes: &mut Vec<u8>, cap: usize) {
    if bytes.len() > cap {
        // Keep the tail on a UTF-16 code-unit boundary, including the final
        // truncation after the periodic, already-aligned drain.
        let cut = (bytes.len() - cap).next_multiple_of(2).min(bytes.len());
        bytes.drain(..cut);
    }
}

/// A character-boundary slice; the caller decides whether this was a cut.
fn slice_tail(input: &str, cap: usize) -> &str {
    if input.len() <= cap {
        return input;
    }
    let mut start = input.len() - cap;
    while !input.is_char_boundary(start) {
        start += 1;
    }
    &input[start..]
}

/// Longer than any credential that might straddle the cut, with its label: an
/// RSA-4096 private key in PEM is about 3.2 KB.
const CUT_MARGIN: usize = 4 * 1024;

fn drop_partial_line(tail: &str) -> &str {
    // The offset follows an ASCII byte, so it is a character boundary.
    &tail[partial_line_end(tail.as_bytes())..]
}

/// Where the usable text of a cut input starts: after its partial first line.
///
/// A minified bundle can print one line longer than the whole window. Then the
/// first [`CUT_MARGIN`] bytes and the word they end in are dropped instead.
/// Fails closed: without a space after the margin, nothing is usable.
pub(crate) fn partial_line_end(tail: &[u8]) -> usize {
    if let Some(i) = tail.iter().position(|&b| b == b'\n') {
        if !tail[i + 1..].trim_ascii().is_empty() {
            return i + 1;
        }
    }
    tail.iter()
        .skip(CUT_MARGIN)
        .position(u8::is_ascii_whitespace)
        .map_or(tail.len(), |i| CUT_MARGIN + i + 1)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_byte_utf16_stdin_is_aligned_and_kept() {
        let mut bytes = vec![0xff, 0xfe];
        for _ in 0..140_000 {
            bytes.extend_from_slice(b"n\0\n\0");
        }
        for byte in "Error: final marker\n".encode_utf16() {
            bytes.extend_from_slice(&byte.to_le_bytes());
        }
        bytes.push(0x7f);
        let tail = capture_tail(&bytes);
        assert!(tail.contains("final marker"), "length: {}", tail.len());
        assert!(tail.len() <= MAX_INPUT_BYTES);
    }
}
