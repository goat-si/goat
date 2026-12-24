//! Blob files: `blobs/sha256/<ab>/<cd>/<sha>.zst` (zstd of the raw UTF-8 text) and in-flight
//! `blobs/tmp/<intentId>.tmp` files. Design section 5 (publication, durable handoff) and 6
//! (decode guard).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// zstd level for blob files (fast; artifact text is small).
const ZSTD_LEVEL: i32 = 3;
/// Largest zstd window a decode accepts (2^23 = 8 MiB), bounding decoder memory.
const MAX_WINDOW_LOG: u32 = 23;
/// Decode read size.
const DECODE_CHUNK: usize = 64 * 1024;

pub(super) fn blobs_dir(root: &Path) -> PathBuf {
    root.join("blobs")
}

pub(super) fn tmp_dir(root: &Path) -> PathBuf {
    blobs_dir(root).join("tmp")
}

pub(super) fn sha_dir(root: &Path) -> PathBuf {
    blobs_dir(root).join("sha256")
}

pub(super) fn tmp_path(root: &Path, intent_id: &str) -> PathBuf {
    tmp_dir(root).join(format!("{intent_id}.tmp"))
}

/// `blobs/sha256/<ab>/<cd>/<sha>.zst`.
/// The two shard directories (`<sha[2..4]>` and its parent `<sha[0..2]>`) holding a final blob.
fn shard_dirs(fin: &Path) -> io::Result<(&Path, &Path)> {
    let cd = fin
        .parent()
        .ok_or_else(|| io::Error::other("blob path has no shard directory"))?;
    let ab = cd
        .parent()
        .ok_or_else(|| io::Error::other("blob path has no shard parent directory"))?;
    Ok((cd, ab))
}

pub(super) fn final_path(root: &Path, sha: &str) -> PathBuf {
    sha_dir(root)
        .join(&sha[0..2])
        .join(&sha[2..4])
        .join(format!("{sha}.zst"))
}

/// Whether `value` is 64 lowercase hex digits.
pub(super) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The hash a final blob file name stands for, when the name is one the store writes.
pub(super) fn sha_of_file_name(name: &str) -> Option<&str> {
    name.strip_suffix(".zst").filter(|sha| is_sha256_hex(sha))
}

pub(super) fn compress(raw: &[u8]) -> io::Result<Vec<u8>> {
    zstd::bulk::compress(raw, ZSTD_LEVEL)
}

/// Why a decode failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DecodeError {
    /// The output would pass the cap; decoding stopped before the buffer grew past it.
    TooLarge,
    /// Not a valid zstd stream (or it needs a larger window than allowed).
    Corrupt,
}

/// Streams a zstd decode of `compressed` into memory, stopping as soon as the output would pass
/// `cap` bytes. The buffer starts at `min(hint, cap)` and never grows past `cap`, so a
/// decompression bomb costs at most `cap` bytes of memory before it is refused.
pub(super) fn decode_bounded(
    compressed: &[u8],
    cap: u64,
    hint: u64,
) -> Result<Vec<u8>, DecodeError> {
    let cap = usize::try_from(cap).unwrap_or(usize::MAX);
    let hint = usize::try_from(hint).unwrap_or(usize::MAX);
    let mut decoder =
        zstd::stream::read::Decoder::with_buffer(compressed).map_err(|_| DecodeError::Corrupt)?;
    decoder
        .window_log_max(MAX_WINDOW_LOG)
        .map_err(|_| DecodeError::Corrupt)?;
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(hint.min(cap))
        .map_err(|_| DecodeError::TooLarge)?;
    let mut chunk = vec![0u8; DECODE_CHUNK];
    loop {
        let n = match decoder.read(&mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(DecodeError::Corrupt),
        };
        let needed = out.len().checked_add(n).ok_or(DecodeError::TooLarge)?;
        if needed > cap {
            return Err(DecodeError::TooLarge);
        }
        if out.capacity() < needed {
            // Grow geometrically, but never past the cap.
            let target = needed.max(out.capacity().saturating_mul(2)).min(cap);
            out.try_reserve_exact(target - out.len())
                .map_err(|_| DecodeError::TooLarge)?;
        }
        out.extend_from_slice(&chunk[..n]);
    }
}

/// Creates `path` as a `0o700` directory if it is missing and makes the new entry durable by
/// syncing its parent. An existing path must be a real directory (no symlink).
pub(super) fn ensure_dir_durable(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact store path is not a directory",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(e),
    }
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Makes a directory's entries durable (Unix). Windows has no directory fsync in std; NTFS journals
/// the metadata, so this is a no-op there (design section 5, step 6).
pub(super) fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Writes `bytes` to a new `0o600` file at `path` and flushes it to disk.
pub(super) fn write_tmp(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Publishes the tmp file as the final blob. The caller holds the publish lock, so the existence
/// check and the rename are one step. An existing final file stays when a live row owns it
/// (`owned`) or when it holds the same bytes (another writer published the same content); the tmp
/// file is removed then. Any other one is a leftover no row describes (an orphan of a crash or of
/// a restored database, perhaps compressed differently or damaged) and is replaced. Returns
/// whether this call renamed.
pub(super) fn publish(
    root: &Path,
    tmp: &Path,
    sha: &str,
    owned: bool,
    compressed: &[u8],
) -> io::Result<bool> {
    let fin = final_path(root, sha);
    let (cd, ab) = shard_dirs(&fin)?;
    ensure_dir_durable(ab)?;
    ensure_dir_durable(cd)?;
    match fs::symlink_metadata(&fin) {
        Ok(meta) => {
            let same = || {
                meta.is_file()
                    && meta.len() == compressed.len() as u64
                    && fs::read(&fin).is_ok_and(|bytes| bytes == compressed)
            };
            if owned || same() {
                remove_if_exists(tmp)?;
                return Ok(false);
            }
            fs::rename(tmp, &fin)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::rename(tmp, &fin)?;
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

/// The durable handoff (design section 5, step 6): every writer about to reference `sha` syncs
/// the directory chain itself, so it never depends on another writer having finished.
pub(super) fn sync_chain(root: &Path, sha: &str) -> io::Result<()> {
    let fin = final_path(root, sha);
    let (cd, ab) = shard_dirs(&fin)?;
    sync_dir(cd)?;
    sync_dir(ab)?;
    sync_dir(&sha_dir(root))
}

/// Removes a file; a missing file is success.
pub(super) fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Reads a whole final blob (the caller holds the shared blob gate); the handle is closed before
/// this returns.
pub(super) fn read_blob(root: &Path, sha: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
    let file = File::open(final_path(root, sha))?;
    let mut out = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)?;
    if out.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "blob larger than expected",
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_round_trips_and_refuses_a_bomb_before_growing_past_the_cap() {
        let text = "hello artifact ".repeat(1000);
        let packed = compress(text.as_bytes()).unwrap();
        assert_eq!(
            decode_bounded(&packed, 1 << 20, text.len() as u64).unwrap(),
            text.as_bytes()
        );

        // 30 MiB of zeros compresses to a few KiB: past the 25 MiB guard.
        let bomb = compress(&vec![0u8; 30 << 20]).unwrap();
        assert!(bomb.len() < 64 * 1024);
        assert_eq!(
            decode_bounded(&bomb, 25 << 20, 0),
            Err(DecodeError::TooLarge)
        );
        // A lying size hint cannot make the buffer start past the cap either.
        assert_eq!(
            decode_bounded(&bomb, 1 << 20, u64::MAX),
            Err(DecodeError::TooLarge)
        );
        assert_eq!(
            decode_bounded(b"not zstd", 1 << 20, 0),
            Err(DecodeError::Corrupt)
        );
    }

    #[test]
    fn hash_names_are_strict() {
        let sha = "ab".repeat(32);
        assert_eq!(sha_of_file_name(&format!("{sha}.zst")), Some(sha.as_str()));
        assert_eq!(sha_of_file_name(&format!("{}.zst", "AB".repeat(32))), None);
        assert_eq!(sha_of_file_name("notes.txt"), None);
    }
}
