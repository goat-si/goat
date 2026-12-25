//! Reads a session file line by line (#7315), so a session of hundreds of megabytes is never held
//! in memory, and one damaged line costs only itself.

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::ops::ControlFlow;
use std::path::Path;

use serde_json::Value;

/// Longest line read. A longer one (an inline image) is skipped.
const LINE_MAX_BYTES: usize = 8 * 1024 * 1024;

/// One line of a session file.
pub enum Line {
    Record(Value),
    /// Not JSON, or too long.
    Skipped,
}

/// Read one line into `line` without its line feed. `Ok(None)` at the end of the file, and
/// `Some(false)` when the line was longer than `max` (it is passed over, never held).
fn next_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    max: usize,
) -> io::Result<Option<bool>> {
    line.clear();
    let (mut fits, mut any) = (true, false);
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(any.then_some(fits));
        }
        any = true;
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        fits = fits && line.len() + part.len() <= max;
        if fits {
            line.extend_from_slice(part);
        }
        let used = end.map_or(chunk.len(), |at| at + 1);
        reader.consume(used);
        if end.is_some() {
            return Ok(Some(fits));
        }
    }
}

/// Hand every line of `path` to `each` until it breaks.
pub fn read(path: &Path, each: &mut dyn FnMut(Line) -> ControlFlow<()>) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(256 * 1024, File::open(path)?);
    let mut line = Vec::new();
    while let Some(fits) = next_line(&mut reader, &mut line, LINE_MAX_BYTES)? {
        if fits && line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let read = match serde_json::from_slice(&line) {
            Ok(record) if fits => Line::Record(record),
            _ => Line::Skipped,
        };
        if each(read).is_break() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_is_passed_over_and_the_next_one_is_read() {
        let text = b"short\nthis one is too long\n\nlast";
        let mut reader = BufReader::with_capacity(4, &text[..]);
        let (mut line, mut seen) = (Vec::new(), Vec::new());
        while let Some(fits) = next_line(&mut reader, &mut line, 8).expect("read") {
            seen.push((fits, String::from_utf8_lossy(&line).into_owned()));
        }
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0], (true, "short".into()));
        assert!(!seen[1].0);
        assert_eq!(seen[2], (true, String::new()));
        assert_eq!(seen[3], (true, "last".into()));
    }
}
