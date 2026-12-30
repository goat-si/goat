//! Bounds a tool's output for the model: its start and its end stay, the middle goes, and one marker
//! line says how much is missing and where to read it. The whole output can be kept in a file of the
//! thread's folder ([write_spill]), so an agent searches or slices the missing part on demand.
//!
//! Only output on its way to the model for the first time passes here. Nothing in this module reads or
//! changes an earlier turn.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use goat2_contracts::ThreadId;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, BufReader};

use crate::private_fs;

/// Longest stdout record accepted from an engine: the tool output read bound plus a 16 MiB envelope.
pub const MAX_RECORD_BYTES: usize =
    goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES + 16 * 1024 * 1024;
const READER_BUF_CAPACITY: usize = 64 * 1024;

/// The most one spill file holds.
pub const MAX_SPILL_FILE_BYTES: usize = 8 * 1024 * 1024;
/// The spill files a thread keeps, the newest first.
pub const MAX_SPILL_FILES: usize = 32;
/// The bytes a thread's spill files take together.
pub const MAX_SPILL_TOTAL_BYTES: u64 = 32 * 1024 * 1024;

/// Folder below the thread's folder. The storage cleanup's conversation scan skips `scratch`.
const SPILL_DIR: [&str; 2] = ["scratch", "tool-output"];
const TEMP_PREFIX: &str = ".spill-";

/// Keeps one tool output of a thread under the given file name and answers its path. The host behind it
/// removes secrets and writes under the thread store's write gate; None when nothing was written.
pub type ToolOutputSink = Arc<dyn Fn(&ThreadId, &str, String) -> Option<PathBuf> + Send + Sync>;

/// A text without its middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiddleCut<'a> {
    pub head: &'a str,
    pub tail: &'a str,
    pub original_bytes: usize,
    pub original_lines: usize,
    pub omitted_bytes: usize,
    pub omitted_lines: usize,
}

impl MiddleCut<'_> {
    /// The start, a marker line and the end. `note` says where the rest is.
    pub fn render(&self, note: &str) -> String {
        let marker = format!(
            "[... {} bytes ({} lines) omitted of {} bytes ({} lines, about {} tokens). {note} ...]",
            self.omitted_bytes,
            self.omitted_lines,
            self.original_bytes,
            self.original_lines,
            approx_tokens(self.original_bytes),
        );
        let mut out = String::with_capacity(self.head.len() + marker.len() + self.tail.len() + 2);
        out.push_str(self.head);
        if !self.head.is_empty() && !self.head.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&marker);
        out.push('\n');
        out.push_str(self.tail);
        out
    }
}

/// A rough token count of `bytes` of text: one token per four bytes, rounded up.
pub fn approx_tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

/// `text` cut to at most `head_max` bytes of its start and `tail_max` of its end, or None when it fits in
/// both together. Cuts fall on character boundaries, and on a line boundary when one is within an eighth
/// of that side.
pub fn cut_middle(text: &str, head_max: usize, tail_max: usize) -> Option<MiddleCut<'_>> {
    if text.len() <= head_max.saturating_add(tail_max) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut head_end = text.floor_char_boundary(head_max);
    if let Some(at) = bytes[head_end - head_end.min(head_max / 8)..head_end]
        .iter()
        .rposition(|b| *b == b'\n')
    {
        head_end = head_end - head_end.min(head_max / 8) + at + 1;
    }
    let mut tail_start = text.ceil_char_boundary(text.len() - tail_max);
    let at_line_start = tail_start > 0 && bytes[tail_start - 1] == b'\n';
    if !at_line_start {
        let window = (tail_start + tail_max / 8).min(text.len());
        if let Some(at) = bytes[tail_start..window].iter().position(|b| *b == b'\n')
            && tail_start + at + 1 < text.len()
        {
            tail_start += at + 1;
        }
    }
    let omitted = &text[head_end..tail_start];
    Some(MiddleCut {
        head: &text[..head_end],
        tail: &text[tail_start..],
        original_bytes: text.len(),
        original_lines: text.lines().count(),
        omitted_bytes: omitted.len(),
        omitted_lines: omitted.lines().count(),
    })
}

/// The folder [write_spill] uses below a thread's folder.
pub fn spill_dir(thread_dir: &Path) -> PathBuf {
    SPILL_DIR
        .iter()
        .fold(thread_dir.to_path_buf(), |dir, part| dir.join(part))
}

/// Whether `root` is a [spill_dir] that is, or lies in, a symlink: such a folder is not the host's.
pub fn is_linked_spill_dir(root: &Path) -> bool {
    let linked = |dir: &Path| fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_symlink());
    root.ends_with(SPILL_DIR.iter().collect::<PathBuf>())
        && (linked(root) || root.parent().is_some_and(linked))
}

/// Writes `bytes` as `name` into the spill folder of the thread folder `thread_dir`, private to the user,
/// then removes the oldest files over [MAX_SPILL_FILES] and [MAX_SPILL_TOTAL_BYTES]. The caller holds the
/// thread store's write gate and removed secrets before. The thread folder is never made here, so a
/// removed thread stays removed. Refuses a symlink on the way and more than [MAX_SPILL_FILE_BYTES].
pub fn write_spill(thread_dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    if bytes.len() > MAX_SPILL_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "the tool output is larger than a spill file may be",
        ));
    }
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    if name.is_empty() || name.len() > 128 || name.starts_with('.') || !name.bytes().all(plain) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a spill file name",
        ));
    }
    let mut dir = thread_dir.to_path_buf();
    plain_dir(&dir)?;
    for part in SPILL_DIR {
        dir.push(part);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        plain_dir(&dir)?;
    }
    private_fs::restrict_dir(&dir)?;
    let temp = dir.join(format!("{TEMP_PREFIX}{}", uuid::Uuid::new_v4().simple()));
    let target = dir.join(name);
    let written = private_fs::create_private_file(&temp)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(&temp, &target));
    if let Err(e) = written {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    prune(&dir, name);
    Ok(target)
}

/// A real folder, not a symlink to one.
fn plain_dir(dir: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dir)?.is_dir() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::NotADirectory,
        "the spill folder is not a plain folder",
    ))
}

/// Best effort: what cannot be listed or removed now goes with a later write or with the thread.
fn prune(dir: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut kept_bytes = 0u64;
    let mut others: Vec<(SystemTime, PathBuf, u64)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name();
        if name == keep {
            kept_bytes = meta.len();
        } else if name.to_string_lossy().starts_with(TEMP_PREFIX) {
            // The write gate admits one writer per thread, so another temp file is a crashed one.
            let _ = fs::remove_file(entry.path());
        } else {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            others.push((modified, entry.path(), meta.len()));
        }
    }
    others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (index, (_, path, bytes)) in others.into_iter().enumerate() {
        kept_bytes = kept_bytes.saturating_add(bytes);
        if index + 1 >= MAX_SPILL_FILES || kept_bytes > MAX_SPILL_TOTAL_BYTES {
            let _ = fs::remove_file(path);
        }
    }
}

/// Hands on each LF-delimited line (never split on U+2028) as lossy UTF-8 without its line ending,
/// the unterminated last one included. A line over max_line_bytes is dropped unbuffered and only its
/// size reported. The line buffer shrinks after a large record.
pub async fn read_bounded_lines<R, F, D>(
    stdout: R,
    max_line_bytes: usize,
    on_line: F,
    on_oversized: D,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    F: FnMut(&str),
    D: FnMut(usize),
{
    let mut line = Vec::new();
    read_bounded_lines_into(stdout, max_line_bytes, &mut line, on_line, on_oversized).await
}

async fn read_bounded_lines_into<R, F, D>(
    stdout: R,
    max_line_bytes: usize,
    line: &mut Vec<u8>,
    mut on_line: F,
    mut on_oversized: D,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    F: FnMut(&str),
    D: FnMut(usize),
{
    let mut reader = BufReader::with_capacity(READER_BUF_CAPACITY, stdout);
    let mut dropping = false;
    let mut dropped_bytes: usize = 0;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if dropping {
                on_oversized(dropped_bytes);
            } else if !line.is_empty() {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let text = String::from_utf8_lossy(line);
                on_line(&text);
                line.clear();
                if line.capacity() > READER_BUF_CAPACITY {
                    line.shrink_to(READER_BUF_CAPACITY);
                }
            }
            return Ok(());
        }
        let (chunk, newline) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&available[..at], true),
            None => (available, false),
        };
        if dropping {
            dropped_bytes = dropped_bytes.saturating_add(chunk.len());
        } else {
            let content = if newline && chunk.last() == Some(&b'\r') {
                &chunk[..chunk.len() - 1]
            } else {
                chunk
            };
            // Strip a trailing `\r` from the previous chunk when `\r\n` split across chunks.
            if newline && chunk.is_empty() && line.last() == Some(&b'\r') {
                line.pop();
            }
            // Allow one extra trailing `\r` when not yet at `\n` in case the next chunk starts
            // with `\n` (`\r\n` split across reads).
            let effective_limit = if !newline && content.last() == Some(&b'\r') {
                max_line_bytes.saturating_add(1)
            } else {
                max_line_bytes
            };
            if line.len().saturating_add(content.len()) > effective_limit {
                dropped_bytes = line.len().saturating_add(chunk.len());
                line.clear();
                line.shrink_to(0);
                dropping = true;
            } else {
                line.extend_from_slice(content);
            }
        }
        let consumed = chunk.len() + usize::from(newline);
        reader.consume(consumed);
        if !newline {
            continue;
        }
        if dropping {
            on_oversized(dropped_bytes);
            dropping = false;
            dropped_bytes = 0;
        } else {
            let text = String::from_utf8_lossy(line);
            on_line(&text);
            line.clear();
            if line.capacity() > READER_BUF_CAPACITY {
                line.shrink_to(READER_BUF_CAPACITY);
            }
        }
    }
}

/// Keeps the first max_bytes of stdout and drains the rest, so a noisy child never gets SIGPIPE.
pub async fn read_bounded_stdout_bytes<R: AsyncRead + Unpin>(
    stdout: Option<R>,
    max_bytes: usize,
) -> Vec<u8> {
    let Some(mut stdout) = stdout else {
        return Vec::new();
    };
    if max_bytes == 0 {
        crate::process::drain_to_eof(stdout).await;
        return Vec::new();
    }
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(kept.len());
                if remaining > 0 {
                    kept.extend_from_slice(&buf[..n.min(remaining)]);
                }
                if kept.len() >= max_bytes {
                    crate::process::drain_to_eof(stdout).await;
                    break;
                }
            }
        }
    }
    kept
}

/// [read_bounded_stdout_bytes] as lossy UTF-8.
pub async fn read_bounded_stdout<R: AsyncRead + Unpin>(
    stdout: Option<R>,
    max_bytes: usize,
) -> String {
    let kept = read_bounded_stdout_bytes(stdout, max_bytes).await;
    String::from_utf8_lossy(&kept).into_owned()
}

#[cfg(test)]
#[path = "output_cap_tests.rs"]
mod tests;

#[cfg(test)]
mod reader_tests {
    use super::*;
    use tokio::io::AsyncWriteExt as _;

    #[tokio::test]
    async fn read_bounded_lines_splits_caps_decodes_and_releases_its_buffer() {
        let kept = "a".repeat(256 << 10) + "\nsmall";
        let (cap, long) = (512 << 10, "a".repeat(600 << 10));
        let (kept_lines, mixed) = (kept.lines().collect(), &b"\na\xffb\n123456\nend"[..]);
        let mixed_lines = vec!["1234", "a\u{FFFD}b", "end"];
        for (first, rest, max, lines, oversized) in [
            (&b"1234\r"[..], mixed, 4, mixed_lines, vec![6]),
            (b"1234\r", b"", 4, vec!["1234"], vec![]),
            (b"xxxxxxxxxx", b"xxxxxxxxxx", 8, vec![], vec![20]),
            (kept.as_bytes(), b"", cap, kept_lines, vec![]),
            (long.as_bytes(), b"", cap, vec![], vec![600 << 10]),
        ] {
            let (mut buf, mut got, mut over) = (Vec::new(), Vec::new(), Vec::new());
            let on_line = |line: &str| got.push(line.to_owned());
            read_bounded_lines_into(first.chain(rest), max, &mut buf, on_line, |n| over.push(n))
                .await
                .unwrap();
            assert!(got == lines, "lines of the case capped at {max}");
            assert_eq!(over, oversized);
            assert!(buf.capacity() <= READER_BUF_CAPACITY, "{}", buf.capacity());
        }
    }

    #[tokio::test]
    async fn read_bounded_stdout_caps_and_drains_excess_to_eof() {
        let (mut tx, rx) = tokio::io::duplex(128);
        let writer = tokio::spawn(async move { tx.write_all(&[b'x'; 16 * 1024]).await });
        assert_eq!(read_bounded_stdout(Some(rx), 64).await, "x".repeat(64));
        writer
            .await
            .unwrap()
            .expect("excess is drained, no broken pipe");
        assert_eq!(read_bounded_stdout(None::<&[u8]>, 64).await, "");
        assert_eq!(read_bounded_stdout(Some(&b"abc"[..]), 0).await, "");
    }
}
