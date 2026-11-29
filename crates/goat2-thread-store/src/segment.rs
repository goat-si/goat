//! Sealed history segments of a compacted thread log (PRD perf finding 9: "JSONL only grows").
//!
//! When `goat.jsonl` grows past [crate::StoreOptions::compact_bytes], the lines before a checkpoint
//! the store wrote after `run.finished` move into `goat.<firstSeq>-<lastSeq>.jsonl.zst` (zstd, the
//! raw lines without a header) and `goat.jsonl` is rewritten as header + that checkpoint + the
//! tail. Segments and the hot file tile the seq range exactly: segment k ends right before segment
//! k+1 (or the hot file) begins. Each file is written as `.partial`, synced and renamed, and the
//! directory synced, before the next step.
//!
//! A segment is a run of zstd frames, each holding whole lines (about [FRAME_BYTES] of them), then
//! one zstd skippable frame that indexes them: per frame its first line (counted from 0 within the
//! segment) and its byte offset, then the frame count and the tag `G2SX`. Readers that page back
//! decode only the frames they need ([frames], [for_each_line_from]); a plain zstd decoder (or
//! [for_each_line_from] at `(0, 0)`) reads the whole segment, skipping the index frame. A segment without a valid
//! index (written before it existed) is read as one frame from its start.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::fsutil::sync_dir;
use crate::log::LOG_FILE;

const PREFIX: &str = "goat.";
const SUFFIX: &str = ".jsonl.zst";
const PARTIAL: &str = ".partial";
const LEVEL: i32 = 3;
/// Raw line bytes per zstd frame (a page is at most 1 MiB, so a page decodes at most a few frames).
pub const FRAME_BYTES: usize = 256 * 1024;
/// zstd skippable frame magic (0x184D2A50..=0x184D2A5F) used for the frame index.
const INDEX_MAGIC: u32 = 0x184D_2A5E;
const INDEX_TAG: &[u8; 4] = b"G2SX";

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
            if remove_partials {
                fs::remove_file(entry.path())?;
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

/// Compress `src[start..end)` (whole lines) into the segment `first`-`last`. Durable on return.
#[allow(clippy::too_many_arguments)] // one private caller (compaction); a struct would only rename them
pub fn write(
    dir: &Path,
    first: u64,
    last: u64,
    src: &File,
    start: u64,
    end: u64,
    fsync: bool,
    frame_bytes: usize,
) -> io::Result<Segment> {
    let path = dir.join(file_name(first, last));
    let partial = dir.join(format!("{}{PARTIAL}", file_name(first, last)));
    let result = (|| -> io::Result<()> {
        let out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&partial)?;
        let mut out = io::BufWriter::new(out);
        let mut source = src.try_clone()?;
        source.seek(SeekFrom::Start(start))?;
        let mut reader = BufReader::new(source.take(end - start));
        let frame_bytes = frame_bytes.max(1);
        let mut index: Vec<(u64, u64)> = Vec::new();
        let mut offset = 0u64;
        let mut line_no = 0u64;
        let mut frame_first = 0u64;
        let mut buf = Vec::new();
        loop {
            let n = reader.read_until(b'\n', &mut buf)?;
            if n > 0 {
                line_no += 1;
            }
            if !buf.is_empty() && (n == 0 || buf.len() >= frame_bytes) {
                let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), LEVEL)?;
                encoder.include_checksum(true)?;
                encoder.write_all(&buf)?;
                let frame = encoder.finish()?;
                out.write_all(&frame)?;
                index.push((frame_first, offset));
                offset += frame.len() as u64;
                frame_first = line_no;
                buf.clear();
            }
            if n == 0 {
                break;
            }
        }
        let mut entries = Vec::with_capacity(index.len() * 16);
        for (line, at) in &index {
            entries.extend_from_slice(&line.to_le_bytes());
            entries.extend_from_slice(&at.to_le_bytes());
        }
        let payload_len = entries.len() + 16;
        out.write_all(&INDEX_MAGIC.to_le_bytes())?;
        out.write_all(&(payload_len as u32).to_le_bytes())?;
        out.write_all(&entries)?;
        out.write_all(&index_checksum(&entries).to_le_bytes())?;
        out.write_all(&(index.len() as u32).to_le_bytes())?;
        out.write_all(INDEX_TAG)?;
        let out = out.into_inner().map_err(|e| e.into_error())?;
        if fsync {
            out.sync_all()?;
        }
        fs::rename(&partial, &path)?;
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

/// Call `f` for every line of a segment from a frame start [frames] returned (`(first line,
/// byte offset)`; `(0, 0)` reads the whole segment) up to its `end`, oldest first, until it
/// returns false. Data
/// that does not decompress (a broken frame, a checksum mismatch, a frame cut short or an empty file) goes to
/// `corrupt`; other I/O errors (the file cannot be opened or read) stay I/O errors. zstd reports
/// its own errors as `Other` and an early end of frame as `UnexpectedEof`; no OS errno maps to
/// either, and `read_until` on a file returns `Ok(0)` at a real end of file.
pub fn for_each_line_from<E: From<io::Error>>(
    seg: &Segment,
    frame: (u64, u64),
    end: u64,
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
    let mut file = File::open(&seg.path)?;
    file.seek(SeekFrom::Start(frame.1))?;
    let data = file.take(end.saturating_sub(frame.1));
    let decoder = zstd::stream::read::Decoder::new(data).map_err(classify)?;
    let mut reader = BufReader::new(decoder);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(classify)?;
        if n == 0 {
            return Ok(());
        }
        let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
        if !f(line)? {
            return Ok(());
        }
    }
}

/// FNV-1a over the index entries: a damaged index (even one whose entries still look ordered) is
/// never used to seek.
fn index_checksum(entries: &[u8]) -> u64 {
    entries.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &byte| {
        (h ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Where a segment's lines can be read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frames {
    /// Frame starts, oldest first: `(first line within the segment, byte offset)`.
    pub starts: Vec<(u64, u64)>,
    /// Where the zstd data frames end: the start of the index frame, or the file length.
    pub end: u64,
}

/// The frame starts of a segment. A segment without an index (written before it existed) is one
/// frame from its start, `[(0, 0)]`. An index that does not check out (bad header, checksum or
/// entries) is not used to seek either: the segment is read whole, up to the index frame when its
/// place is known, which is always correct, only slower.
pub fn frames(seg: &Segment) -> io::Result<Frames> {
    let mut file = File::open(&seg.path)?;
    let len = file.metadata()?.len();
    let whole = |end: u64| Frames {
        starts: vec![(0, 0)],
        end,
    };
    if len < 24 {
        return Ok(whole(len));
    }
    let mut tail = [0u8; 8];
    file.seek(SeekFrom::Start(len - 8))?;
    file.read_exact(&mut tail)?;
    if &tail[4..] != INDEX_TAG {
        return Ok(whole(len));
    }
    let count = u64::from(u32::from_le_bytes(tail[..4].try_into().expect("4 bytes")));
    let payload = count * 16 + 16;
    let Some(start) = len.checked_sub(payload + 8) else {
        return Ok(whole(len));
    };
    let mut bytes = vec![0u8; (payload + 8) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut bytes)?;
    let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().expect("4 bytes"));
    let entries = &bytes[8..8 + count as usize * 16];
    let sum = u64::from_le_bytes(
        bytes[8 + entries.len()..16 + entries.len()]
            .try_into()
            .expect("8 bytes"),
    );
    if word(0) != INDEX_MAGIC
        || u64::from(word(4)) != payload
        || count == 0
        || sum != index_checksum(entries)
    {
        return Ok(whole(start));
    }
    let mut starts = Vec::with_capacity(count as usize);
    for entry in entries.chunks_exact(16) {
        let line = u64::from_le_bytes(entry[..8].try_into().expect("8 bytes"));
        let offset = u64::from_le_bytes(entry[8..].try_into().expect("8 bytes"));
        let ordered = starts
            .last()
            .is_none_or(|&(l, o): &(u64, u64)| line > l && offset > o);
        if !ordered || offset >= start {
            return Ok(whole(start));
        }
        starts.push((line, offset));
    }
    if starts[0] != (0, 0) {
        return Ok(whole(start));
    }
    Ok(Frames { starts, end: start })
}

/// Rewrite `goat.jsonl` as its header (`[0, header_end)`) plus everything from `cut` (the start of
/// the checkpoint line the compaction ends at). Durable on return. Returns the new length.
pub fn rewrite_hot(dir: &Path, header_end: u64, cut: u64, fsync: bool) -> io::Result<u64> {
    let path = dir.join(LOG_FILE);
    let partial = dir.join(format!("{LOG_FILE}{PARTIAL}"));
    let result = (|| -> io::Result<u64> {
        let src = File::open(&path)?;
        let len = src.metadata()?.len();
        if cut < header_end || cut > len {
            return Err(io::Error::other(format!(
                "cut {cut} is outside goat.jsonl ({header_end}..{len})"
            )));
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&partial)?;
        let mut reader = src.try_clone()?;
        reader.seek(SeekFrom::Start(0))?;
        io::copy(&mut (&mut reader).take(header_end), &mut out)?;
        reader.seek(SeekFrom::Start(cut))?;
        io::copy(&mut reader.take(len - cut), &mut out)?;
        out.flush()?;
        if fsync {
            out.sync_all()?;
        }
        fs::rename(&partial, &path)?;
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

    fn source(lines: usize) -> (tempfile::TempDir, File, u64, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let text: Vec<String> = (0..lines)
            .map(|i| format!("line {i} {}", "z".repeat(i % 37)))
            .collect();
        let path = dir.path().join("src");
        fs::write(
            &path,
            text.iter().map(|l| format!("{l}\n")).collect::<String>(),
        )
        .unwrap();
        let file = File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        (dir, file, len, text)
    }

    fn read_whole(seg: &Segment) -> Result<Vec<String>, io::Error> {
        let f = frames(seg)?;
        read_from(seg, (0, 0), f.end)
    }

    fn read_from(seg: &Segment, frame: (u64, u64), end: u64) -> Result<Vec<String>, io::Error> {
        let mut out = Vec::new();
        for_each_line_from(seg, frame, end, io::Error::other, |l| {
            out.push(String::from_utf8(l.to_vec()).unwrap());
            Ok::<_, io::Error>(true)
        })?;
        Ok(out)
    }

    /// The index frame of a segment file: (start of the index frame, entries start, count).
    fn index_layout(bytes: &[u8]) -> (usize, usize, usize) {
        let count = u32::from_le_bytes(bytes[bytes.len() - 8..bytes.len() - 4].try_into().unwrap())
            as usize;
        let entries = bytes.len() - 16 - count * 16;
        (entries - 8, entries, count)
    }

    #[test]
    fn a_segment_is_indexed_frames_that_each_start_on_a_line() {
        let (dir, file, len, text) = source(500);
        let seg = write(dir.path(), 1, 500, &file, 0, len, false, 600).unwrap();
        let f = frames(&seg).unwrap();
        assert!(f.starts.len() > 10, "{} frames", f.starts.len());
        assert_eq!(f.starts[0], (0, 0));
        let bytes = fs::read(&seg.path).unwrap();
        assert_eq!(f.end as usize, index_layout(&bytes).0);
        for &(line, offset) in &f.starts {
            assert_eq!(
                read_from(&seg, (line, offset), f.end).unwrap(),
                text[line as usize..].to_vec(),
                "frame at line {line}"
            );
        }
        // A plain zstd decoder reads every line and skips the index frame.
        let all = zstd::stream::decode_all(File::open(&seg.path).unwrap()).unwrap();
        let joined: String = text.iter().map(|l| format!("{l}\n")).collect();
        assert_eq!(String::from_utf8(all).unwrap(), joined);
        // One frame when the frame size is larger than the segment.
        let seg = write(dir.path(), 1, 500, &file, 0, len, false, usize::MAX).unwrap();
        assert_eq!(frames(&seg).unwrap().starts, vec![(0, 0)]);
        assert_eq!(read_whole(&seg).unwrap(), text);
    }

    #[test]
    fn a_segment_without_a_usable_index_is_read_whole() {
        let (dir, file, len, text) = source(200);
        // Written before the index existed: one frame, no index, read to the end of the file.
        let old = dir.path().join(file_name(1, 200));
        let mut encoder =
            zstd::stream::write::Encoder::new(File::create(&old).unwrap(), LEVEL).unwrap();
        encoder.include_checksum(true).unwrap();
        io::copy(&mut file.try_clone().unwrap(), &mut encoder).unwrap();
        encoder.finish().unwrap();
        let seg = Segment {
            first: 1,
            last: 200,
            path: old.clone(),
        };
        let f = frames(&seg).unwrap();
        assert_eq!(f.starts, vec![(0, 0)]);
        assert_eq!(f.end, fs::metadata(&old).unwrap().len());
        assert_eq!(read_whole(&seg).unwrap(), text);
        let fresh = || {
            let seg = write(dir.path(), 1, 200, &file, 0, len, false, 300).unwrap();
            let bytes = fs::read(&seg.path).unwrap();
            assert!(frames(&seg).unwrap().starts.len() > 2);
            (seg, bytes)
        };
        // Damaged indexes are never used to seek, and the intact data frames before them are
        // still read whole: a bad magic, a bad length, a bad first entry, and (review cc-02 P1)
        // a later entry changed so the entries still look ordered.
        for case in ["magic", "length", "first entry", "ordered entry"] {
            let (seg, mut bytes) = fresh();
            let (header, entries, _) = index_layout(&bytes);
            match case {
                "magic" => bytes[header] ^= 0xff,
                "length" => bytes[header + 4] ^= 0x01,
                "first entry" => bytes[entries] = 7,
                _ => bytes[entries + 16] += 1,
            }
            fs::write(&seg.path, &bytes).unwrap();
            let f = frames(&seg).unwrap();
            assert_eq!(f.starts, vec![(0, 0)], "{case}");
            assert_eq!(f.end as usize, header, "{case}");
            assert_eq!(read_whole(&seg).unwrap(), text, "{case}");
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
}
