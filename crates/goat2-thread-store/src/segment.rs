//! Sealed history segments of a compacted thread log (PRD perf finding 9: "JSONL only grows").
//!
//! When `goat.jsonl` grows past [crate::StoreOptions::compact_bytes], the lines before a checkpoint
//! the store wrote after `run.finished` move into `goat.<firstSeq>-<lastSeq>.jsonl.zst` (zstd, the
//! raw lines without a header) and `goat.jsonl` is rewritten as header + that checkpoint + the
//! tail. Segments and the hot file tile the seq range exactly: segment k ends right before segment
//! k+1 (or the hot file) begins. Each file is written as `.partial`, synced and renamed, and the
//! directory synced, before the next step.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::fsutil::sync_dir;
use crate::log::LOG_FILE;

const PREFIX: &str = "goat.";
const SUFFIX: &str = ".jsonl.zst";
const PARTIAL: &str = ".partial";
const LEVEL: i32 = 3;
/// Cap zstd decoder window allocation at 2^23 (8 MiB) instead of zstd's 128 MiB default.
/// Segments written at `LEVEL = 3` use at most windowLog 20..22 (<= 4 MiB).
const MAX_DECODER_WINDOW_LOG: u32 = 23;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub first: u64,
    pub last: u64,
    pub path: PathBuf,
}

pub fn file_name(first: u64, last: u64) -> String {
    format!("{PREFIX}{first}-{last}{SUFFIX}")
}

fn parse_name(name: &str) -> Option<(u64, u64)> {
    let range = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (a, b) = range.split_once('-')?;
    let (first, last) = (a.parse().ok()?, b.parse().ok()?);
    (first >= 1 && last >= first).then_some((first, last))
}

/// Segments in `dir`, oldest first. With `remove_partials` (startup or first touch, never while a
/// compaction of the thread may be running), leftover `.partial` files from a crash are deleted.
pub fn list(dir: &Path, remove_partials: bool) -> io::Result<Vec<Segment>> {
    let mut out = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(PREFIX) && name.ends_with(PARTIAL) {
            if remove_partials && let Err(e) = fs::remove_file(entry.path()) {
                // Skipped either way: a partial that another process holds without delete
                // sharing (Windows os error 32 or 5: a scanner, an indexer, a backup tool) stays
                // for the next start instead of making the thread's history unreadable
                // (docs/design/windows-landmine-audit.md unlink-while-open-ebusy).
                if !(cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))) {
                    return Err(e);
                }
            }
            continue;
        }
        if let Some((first, last)) = parse_name(name) {
            out.push(Segment {
                first,
                last,
                path: entry.path(),
            });
        }
    }
    out.sort_by_key(|s| (s.first, s.last));
    Ok(out)
}

/// How the segments relate to the hot file, whose first line has seq `hot_first`.
#[derive(Debug, PartialEq, Eq)]
pub enum Layout {
    /// Segments tile 1..hot_first exactly.
    Tiled(Vec<Segment>),
    /// The last segment starts where the hot file starts: a compaction wrote it but did not swap
    /// the hot file. The swap is redone at seq `last + 1`.
    Interrupted {
        tiled: Vec<Segment>,
        pending: Segment,
    },
}

pub fn check(segments: Vec<Segment>, hot_first: u64) -> Result<Layout, String> {
    let mut expected = 1u64;
    let mut tiled = Vec::new();
    let count = segments.len();
    for (i, seg) in segments.into_iter().enumerate() {
        if i + 1 == count && seg.first == hot_first && seg.first == expected {
            return Ok(Layout::Interrupted {
                tiled,
                pending: seg,
            });
        }
        if seg.first != expected {
            return Err(format!(
                "segment {}-{} does not start at seq {expected}",
                seg.first, seg.last
            ));
        }
        expected = seg.last + 1;
        tiled.push(seg);
    }
    if expected != hot_first {
        return Err(format!(
            "segments end before seq {expected} but goat.jsonl starts at seq {hot_first}"
        ));
    }
    Ok(Layout::Tiled(tiled))
}

/// A new temporary name in `dir` for a file that will become `base`. It starts with `goat.` and ends
/// with `.partial` (so [list] with `remove_partials` sweeps a leftover) and is unique per call, so a
/// partial is always made with `create_new`: opening it never truncates or reuses an existing file,
/// and the caller's identity check on the new handle runs before any byte is written.
fn unique_partial(dir: &Path, base: &str) -> PathBuf {
    dir.join(format!("{base}.{}{PARTIAL}", crate::fsutil::random_hex(8)))
}

/// Compress `src[start..end)` (whole lines) into the segment `first`-`last`. Durable on return.
/// `check_new` runs on the new partial's handle before anything is written to it (the store reads
/// its identity there); an error from it leaves nothing behind.
#[allow(clippy::too_many_arguments)]
pub fn write(
    dir: &Path,
    first: u64,
    last: u64,
    src: &File,
    start: u64,
    end: u64,
    fsync: bool,
    check_new: &mut dyn FnMut(&File, &Path) -> io::Result<()>,
) -> io::Result<Segment> {
    let path = dir.join(file_name(first, last));
    let partial = unique_partial(dir, &file_name(first, last));
    let result = (|| -> io::Result<()> {
        let out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        check_new(&out, &partial)?;
        let mut encoder = zstd::stream::write::Encoder::new(out, LEVEL)?;
        encoder.include_checksum(true)?;
        let mut reader = src.try_clone()?;
        reader.seek(SeekFrom::Start(start))?;
        io::copy(&mut reader.take(end - start), &mut encoder)?;
        let out = encoder.finish()?;
        if fsync {
            out.sync_all()?;
        }
        drop(out);
        crate::fsutil::rename_durable(&partial, &path)?;
        if fsync {
            sync_dir(dir)?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&partial);
        return Err(e);
    }
    Ok(Segment { first, last, path })
}

#[cfg(test)]
thread_local! {
    /// Segments this thread opened for reading, so a test can count what one read costs.
    pub(crate) static OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Call `f` for every line of a segment, oldest first, until it returns false, enforcing optional
/// per-line and total decompressed byte caps so a malformed segment cannot allocate or decompress
/// unbounded memory. Data that does not decompress (a broken frame, a checksum mismatch, a frame
/// cut short or an empty file) goes to `corrupt`; other I/O errors (the file cannot be opened or
/// read) stay I/O errors. zstd reports its own errors as `Other` and an early end of frame as
/// `UnexpectedEof`; no OS errno maps to either, and `read_until` on a file returns `Ok(0)` at a
/// real end of file.
pub fn for_each_line_bounded<E: From<io::Error>>(
    seg: &Segment,
    max_line_bytes: Option<usize>,
    max_total_bytes: Option<usize>,
    corrupt: impl Fn(String) -> E,
    mut f: impl FnMut(&[u8]) -> Result<bool, E>,
) -> Result<(), E> {
    let classify = |e: io::Error| -> E {
        if matches!(
            e.kind(),
            io::ErrorKind::Other | io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
        ) {
            corrupt(format!("does not decompress: {e}"))
        } else {
            e.into()
        }
    };
    #[cfg(test)]
    OPENS.set(OPENS.get() + 1);
    let file = File::open(&seg.path)?;
    let mut decoder = zstd::stream::read::Decoder::new(file).map_err(classify)?;
    decoder
        .window_log_max(MAX_DECODER_WINDOW_LOG)
        .map_err(classify)?;
    let mut reader = BufReader::new(decoder);
    let mut buf = Vec::new();
    let mut total_read: usize = 0;
    loop {
        buf.clear();
        let line_cap = max_line_bytes.map(|limit| limit.saturating_add(1));
        let total_cap =
            max_total_bytes.map(|max_total| max_total.saturating_sub(total_read).saturating_add(1));
        let iter_cap = match (line_cap, total_cap) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let n = match iter_cap {
            Some(cap) => {
                let mut limited = (&mut reader).take(cap as u64);
                limited.read_until(b'\n', &mut buf).map_err(classify)?
            }
            None => reader.read_until(b'\n', &mut buf).map_err(classify)?,
        };
        if n == 0 {
            return Ok(());
        }
        if let Some(max_total) = max_total_bytes {
            total_read = total_read
                .checked_add(n)
                .filter(|&b| b <= max_total)
                .ok_or_else(|| corrupt(format!("segment exceeds {max_total} byte limit")))?;
        }
        if let Some(limit) = max_line_bytes {
            let line_len = buf.strip_suffix(b"\n").map_or(buf.len(), |s| s.len());
            if line_len > limit || (buf.len() > limit && !buf.ends_with(b"\n")) {
                return Err(corrupt(format!("line exceeds {limit} byte limit")));
            }
        }
        let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
        if !f(line)? {
            return Ok(());
        }
    }
}

/// Rewrite `goat.jsonl` as its header (`[0, header_end)`) plus everything from `cut` (the start of
/// the checkpoint line the compaction ends at), read from `src`: the handle the caller checked (its
/// identity), never a new open of the path. Consume that handle so Windows can replace the
/// destination once the copy is complete. Durable on return. Returns the new length.
///
/// `check_new` runs on the new partial's handle before anything is written to it, and
/// `before_rename` immediately before the partial replaces `goat.jsonl` (the store's last identity
/// check of the destination). An error from either leaves `goat.jsonl` untouched.
pub fn rewrite_hot(
    dir: &Path,
    mut src: File,
    header_end: u64,
    cut: u64,
    fsync: bool,
    check_new: &mut dyn FnMut(&File, &Path) -> io::Result<()>,
    before_rename: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<u64> {
    let path = dir.join(LOG_FILE);
    let partial = unique_partial(dir, LOG_FILE);
    let result = (|| -> io::Result<u64> {
        let len = src.metadata()?.len();
        if cut < header_end || cut > len {
            return Err(io::Error::other(format!(
                "cut {cut} is outside goat.jsonl ({header_end}..{len})"
            )));
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        check_new(&out, &partial)?;
        src.seek(SeekFrom::Start(0))?;
        io::copy(&mut (&mut src).take(header_end), &mut out)?;
        src.seek(SeekFrom::Start(cut))?;
        io::copy(&mut (&mut src).take(len - cut), &mut out)?;
        drop(src);
        out.flush()?;
        if fsync {
            out.sync_all()?;
        }
        drop(out);
        before_rename()?;
        crate::fsutil::rename_durable(&partial, &path)?;
        if fsync {
            sync_dir(dir)?;
        }
        Ok(header_end + (len - cut))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Replace a sealed segment under its own name by what `write_lines` writes. Durable on return; on
/// an error the old segment stays.
pub fn rewrite(
    seg: &Segment,
    fsync: bool,
    write_lines: impl FnOnce(&mut dyn Write) -> crate::Result<()>,
) -> crate::Result<()> {
    let dir = seg.path.parent().unwrap_or(Path::new("."));
    let partial = unique_partial(dir, &file_name(seg.first, seg.last));
    let result = (|| -> crate::Result<()> {
        let out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        let mut encoder = zstd::stream::write::Encoder::new(out, LEVEL)?;
        encoder.include_checksum(true)?;
        write_lines(&mut encoder)?;
        let out = encoder.finish()?;
        if fsync {
            out.sync_all()?;
        }
        drop(out);
        crate::fsutil::rename_durable(&partial, &seg.path)?;
        if fsync {
            sync_dir(dir)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Replace `goat.jsonl` by what `write` writes (header included), after `before_rename` agreed.
/// Durable on return, with the new length. An error says whether the new file is in place already.
/// No handle on the old file may outlive `write`: Windows cannot replace a file that is open, so a
/// `write` that copies from it takes that handle by value.
pub fn replace_hot(
    dir: &Path,
    fsync: bool,
    write: impl FnOnce(&mut io::BufWriter<File>, &Path) -> crate::Result<()>,
    before_rename: impl FnOnce() -> crate::Result<()>,
) -> Result<u64, (bool, crate::StoreError)> {
    let path = dir.join(LOG_FILE);
    let partial = unique_partial(dir, LOG_FILE);
    let prepared = (|| -> crate::Result<u64> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        let mut out = io::BufWriter::new(file);
        write(&mut out, &partial)?;
        let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        if fsync {
            file.sync_all()?;
        }
        let len = file.metadata()?.len();
        drop(file);
        before_rename()?;
        crate::fsutil::rename_durable(&partial, &path)?;
        Ok(len)
    })();
    let len = prepared.map_err(|error| {
        let _ = fs::remove_file(&partial);
        (false, error)
    })?;
    if fsync {
        sync_dir(dir).map_err(|error| (true, error.into()))?;
    }
    Ok(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(first: u64, last: u64) -> Segment {
        Segment {
            first,
            last,
            path: PathBuf::from(file_name(first, last)),
        }
    }

    #[test]
    fn names_round_trip_and_reject_bad_ranges() {
        assert_eq!(parse_name(&file_name(1, 40)), Some((1, 40)));
        assert_eq!(parse_name("goat.0-4.jsonl.zst"), None);
        assert_eq!(parse_name("goat.9-4.jsonl.zst"), None);
        assert_eq!(parse_name("goat.jsonl"), None);
        assert_eq!(parse_name("goat.1-4.jsonl.zst.partial"), None);
    }

    /// A leftover partial that another process holds without delete sharing (a scanner, an
    /// indexer, a backup tool reading the file a crash left) cannot be deleted on Windows (os error
    /// 32). It is skipped either way, so the listing goes on and the next start removes it; the
    /// thread's history stays readable (docs/design/windows-landmine-audit.md
    /// unlink-while-open-ebusy).
    #[cfg(windows)]
    #[test]
    fn a_held_leftover_partial_does_not_fail_the_listing() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(file_name(1, 9)), b"").unwrap();
        let partial = dir.path().join(format!("{}{PARTIAL}", file_name(10, 20)));
        fs::write(&partial, b"").unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
        let reader = OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(&partial)
            .unwrap();
        let listed = list(dir.path(), true).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].first, listed[0].last), (1, 9));
        assert!(partial.exists(), "kept for the next start");
        drop(reader);
        assert_eq!(list(dir.path(), true).unwrap().len(), 1);
        assert!(!partial.exists(), "removed once released");
    }

    #[test]
    fn segments_must_tile_up_to_the_hot_file() {
        assert_eq!(check(vec![], 1), Ok(Layout::Tiled(vec![])));
        assert_eq!(
            check(vec![seg(1, 9), seg(10, 20)], 21),
            Ok(Layout::Tiled(vec![seg(1, 9), seg(10, 20)]))
        );
        assert!(check(vec![], 5).is_err(), "history missing");
        assert!(check(vec![seg(1, 9), seg(11, 20)], 21).is_err(), "gap");
        assert!(check(vec![seg(1, 9), seg(5, 20)], 21).is_err(), "overlap");
        assert!(
            check(vec![seg(1, 9)], 15).is_err(),
            "gap before the hot file"
        );
        assert_eq!(
            check(vec![seg(1, 9), seg(10, 30)], 10),
            Ok(Layout::Interrupted {
                tiled: vec![seg(1, 9)],
                pending: seg(10, 30)
            })
        );
    }

    #[test]
    fn bounded_line_reader_rejects_oversized_line_without_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(file_name(1, 1));
        {
            let file = File::create(&path).unwrap();
            let mut enc = zstd::stream::write::Encoder::new(file, LEVEL).unwrap();
            enc.include_checksum(true).unwrap();
            enc.write_all(&vec![b'a'; 1024]).unwrap();
            enc.finish().unwrap();
        }
        let seg = Segment {
            first: 1,
            last: 1,
            path,
        };
        let err = for_each_line_bounded(&seg, Some(64), None, io::Error::other, |_| Ok(true))
            .unwrap_err();
        assert!(
            err.to_string().contains("exceeds 64 byte limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn bounded_line_reader_enforces_total_byte_cap_before_reading_full_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(file_name(1, 1));
        {
            let file = File::create(&path).unwrap();
            let mut enc = zstd::stream::write::Encoder::new(file, LEVEL).unwrap();
            enc.include_checksum(true).unwrap();
            enc.write_all(&vec![b'x'; 4096]).unwrap();
            enc.finish().unwrap();
        }
        let seg = Segment {
            first: 1,
            last: 1,
            path,
        };
        for max_line in [None, Some(1024)] {
            let err =
                for_each_line_bounded(&seg, max_line, Some(64), io::Error::other, |_| Ok(true))
                    .unwrap_err();
            assert!(
                err.to_string().contains("segment exceeds 64 byte limit"),
                "unexpected error for max_line={max_line:?}: {err}"
            );
        }

        // Exact boundary passes cleanly.
        let exact_path = dir.path().join(file_name(1, 2));
        {
            let file = File::create(&exact_path).unwrap();
            let mut enc = zstd::stream::write::Encoder::new(file, LEVEL).unwrap();
            enc.include_checksum(true).unwrap();
            enc.write_all(b"line1\nline2\n").unwrap();
            enc.finish().unwrap();
        }
        let exact_seg = Segment {
            first: 1,
            last: 2,
            path: exact_path,
        };
        let mut seen = Vec::new();
        for_each_line_bounded(&exact_seg, Some(5), Some(12), io::Error::other, |raw| {
            seen.push(raw.to_vec());
            Ok(true)
        })
        .unwrap();
        assert_eq!(seen, vec![b"line1".to_vec(), b"line2".to_vec()]);
    }

    #[test]
    fn bounded_line_reader_enforces_decoder_window_log_limit() {
        let dir = tempfile::tempdir().unwrap();

        // Legitimate segments compressed by `segment::write` decode cleanly under MAX_DECODER_WINDOW_LOG.
        let src_path = dir.path().join("src.jsonl");
        let payload = b"first-line\nsecond-line\nthird-line\n";
        fs::write(&src_path, payload).unwrap();
        let src_file = File::open(&src_path).unwrap();
        let normal_seg = write(
            dir.path(),
            1,
            3,
            &src_file,
            0,
            payload.len() as u64,
            false,
            &mut |_, _| Ok(()),
        )
        .unwrap();
        let mut lines = Vec::new();
        for_each_line_bounded(
            &normal_seg,
            Some(1024),
            Some(4096),
            io::Error::other,
            |raw| {
                lines.push(raw.to_vec());
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(
            lines,
            vec![
                b"first-line".to_vec(),
                b"second-line".to_vec(),
                b"third-line".to_vec(),
            ]
        );

        // Crafted zstd frame advertising a window larger than MAX_DECODER_WINDOW_LOG is rejected.
        let crafted_path = dir.path().join(file_name(4, 4));
        {
            let file = File::create(&crafted_path).unwrap();
            let mut enc = zstd::stream::write::Encoder::new(file, LEVEL).unwrap();
            enc.window_log(MAX_DECODER_WINDOW_LOG + 2).unwrap();
            enc.include_checksum(true).unwrap();
            enc.write_all(b"crafted-large-window-line\n").unwrap();
            enc.finish().unwrap();
        }
        let crafted_seg = Segment {
            first: 4,
            last: 4,
            path: crafted_path,
        };
        let err = for_each_line_bounded(
            &crafted_seg,
            Some(1024),
            Some(4096),
            io::Error::other,
            |_| Ok(true),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("does not decompress"),
            "expected corrupt decompression error for oversized windowLog, got: {err}"
        );
    }
}
