use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use crate::files::paths;

use super::super::{
    MAX_WORKSPACE_FILE, content_type_for_path, normalize_safe_media_mime, sniff_media_mime,
};
use super::{HostMediaReject, MAX_SVG_HOST_MEDIA_BYTES};

/// Cap on parent-directory scan entries during macOS screenshot whitespace fallback.
const MAX_UNICODE_FALLBACK_SCAN_ENTRIES: usize = 2048;

/// Normalizes macOS screenshot whitespace characters (`U+202F` narrow NBSP, `U+00A0` NBSP) to ASCII space.
fn normalize_screenshot_spaces(name: &str) -> String {
    name.replace(['\u{202F}', '\u{00A0}'], " ")
}

/// When a requested path is absent on disk and its basename contains spaces (typical of macOS
/// `Screenshot YYYY-MM-DD at H.MM.SS\u{202F}AM.png` referenced with ASCII spaces), scans the parent
/// directory (bounded) for a unique normalized-whitespace match.
pub(in super::super) fn resolve_unicode_whitespace_fallback(candidate: &Path) -> Option<PathBuf> {
    if std::fs::symlink_metadata(candidate).is_ok() {
        return None;
    }
    let parent = candidate.parent()?;
    let target_name = candidate.file_name()?.to_str()?;
    if !target_name.contains([' ', '\u{202F}', '\u{00A0}']) {
        return None;
    }
    let want = normalize_screenshot_spaces(target_name);
    let entries = std::fs::read_dir(parent).ok()?;
    let mut found: Option<PathBuf> = None;
    for (idx, entry) in entries.enumerate() {
        if idx >= MAX_UNICODE_FALLBACK_SCAN_ENTRIES {
            break;
        }
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str != target_name && normalize_screenshot_spaces(name_str) == want {
            if found.is_some() {
                // Ambiguous match: refuse to guess.
                return None;
            }
            found = Some(parent.join(name));
        }
    }
    found
}

pub(in super::super) fn names_dos_device_segment(path: &Path) -> bool {
    cfg!(windows)
        && path.components().any(|c| match c {
            Component::Normal(name) => {
                goat2_thread_store::is_windows_reserved_device_name(&name.to_string_lossy())
            }
            _ => false,
        })
}

pub(super) fn has_raw_parent_dir(raw: &str) -> bool {
    paths::has_raw_parent_dir_segment(raw)
}

/// Verifies that `header` begins with valid UTF-8 SVG markup (skipping optional BOM, whitespace,
/// XML declarations, comments, and DOCTYPE declarations).
pub(crate) fn looks_like_svg(header: &[u8]) -> bool {
    // Only inspect up to the last valid UTF-8 character boundary of the header slice.
    let valid_text = match std::str::from_utf8(header) {
        Ok(s) => s,
        Err(e) => match std::str::from_utf8(&header[..e.valid_up_to()]) {
            Ok(s) => s,
            Err(_) => return false,
        },
    };
    let mut rest = valid_text.strip_prefix('\u{FEFF}').unwrap_or(valid_text);
    for _ in 0..8 {
        rest = rest.trim_start();
        if let Some(after_xml) = rest.strip_prefix("<?xml") {
            let Some(end) = after_xml.find("?>") else {
                return false;
            };
            rest = &after_xml[end + 2..];
            continue;
        }
        if let Some(after_comment) = rest.strip_prefix("<!--") {
            let Some(end) = after_comment.find("-->") else {
                return false;
            };
            rest = &after_comment[end + 3..];
            continue;
        }
        if rest.len() >= 9 && rest[..9].eq_ignore_ascii_case("<!doctype") {
            let Some(end) = rest.find('>') else {
                return false;
            };
            rest = &rest[end + 1..];
            continue;
        }
        break;
    }
    let rest = rest.trim_start();
    if rest.len() < 4 || !rest[..4].eq_ignore_ascii_case("<svg") {
        return false;
    }
    matches!(
        rest.as_bytes().get(4),
        None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/' | b':')
    )
}

/// Verified media type and actual readable byte length (derived from descriptor reads rather than
/// trusting `st_size` alone, which can report 0 or encrypted-block overhead on FUSE/gocryptfs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VerifiedHostMedia {
    pub(crate) mime: &'static str,
    pub(crate) actual_len: u64,
}

/// Checks MIME type, file header magic bytes, and actual readable byte length on an already-opened
/// descriptor, rewinding to offset 0 before returning.
pub(crate) fn verify_host_media_fd(
    file: &mut File,
    path: &Path,
    reported_len: u64,
) -> Result<VerifiedHostMedia, HostMediaReject> {
    let by_ext = content_type_for_path(path);
    let safe_mime = if by_ext == "image/svg+xml" || by_ext == "application/pdf" {
        by_ext
    } else {
        normalize_safe_media_mime(by_ext).ok_or(HostMediaReject::NotMedia)?
    };
    let cap = if safe_mime == "image/svg+xml" {
        MAX_SVG_HOST_MEDIA_BYTES
    } else {
        MAX_WORKSPACE_FILE
    };
    let (header_read, header_buf_len) = if safe_mime == "image/svg+xml" {
        let mut header = [0u8; 4096];
        let n = read_header(file, &mut header)?;
        if n == 0 || !looks_like_svg(&header[..n]) {
            return Err(HostMediaReject::Unsupported);
        }
        (n, header.len())
    } else if safe_mime == "application/pdf" {
        let mut header = [0u8; 16];
        let n = read_header(file, &mut header)?;
        if n == 0 || !header[..n].starts_with(b"%PDF-") {
            return Err(HostMediaReject::Unsupported);
        }
        (n, header.len())
    } else {
        let mut header = [0u8; 512];
        let n = read_header(file, &mut header)?;
        if n == 0 || sniff_media_mime(&header[..n]) != Some(safe_mime) {
            return Err(HostMediaReject::Unsupported);
        }
        (n, header.len())
    };
    let actual_len =
        verify_actual_readable_bytes(file, reported_len, cap, header_read, header_buf_len)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|_| HostMediaReject::Outside)?;
    Ok(VerifiedHostMedia {
        mime: safe_mime,
        actual_len,
    })
}

/// Verifies the actual readable byte length of an already-opened descriptor (allowing legitimately
/// empty 0-byte non-media files) without blindly trusting `st_size`, then rewinds to offset 0.
pub(crate) fn verify_actual_file_len_allow_empty(
    file: &mut File,
    reported_len: u64,
    cap: u64,
) -> Result<u64, HostMediaReject> {
    let mut probe = [0u8; 512];
    let n = read_header(file, &mut probe)?;
    let actual_len = if n == 0 {
        0
    } else {
        verify_actual_readable_bytes(file, reported_len, cap, n, probe.len())?
    };
    file.seek(SeekFrom::Start(0))
        .map_err(|_| HostMediaReject::Outside)?;
    Ok(actual_len)
}

/// Verifies actual readable bytes on `file` against `cap` without blindly trusting `reported_len`
/// (`st_size`), handling FUSE/gocryptfs mounts where `st_size` may be `0`, under-reported, or
/// inflated by encryption metadata.
fn verify_actual_readable_bytes(
    file: &mut File,
    reported_len: u64,
    cap: u64,
    header_read: usize,
    header_buf_len: usize,
) -> Result<u64, HostMediaReject> {
    if header_read == 0 {
        return Err(HostMediaReject::Unsupported);
    }
    let header_len_u64 = header_read as u64;
    if header_read < header_buf_len {
        if header_len_u64 > cap {
            return Err(HostMediaReject::TooLarge);
        }
        return Ok(header_len_u64);
    }
    if reported_len > cap {
        if has_byte_at(file, cap)? {
            return Err(HostMediaReject::TooLarge);
        }
        return count_actual_bytes_from(file, header_len_u64, cap);
    }
    if reported_len > header_len_u64 {
        file.seek(SeekFrom::Start(reported_len - 1))
            .map_err(|_| HostMediaReject::Outside)?;
        let mut tail = [0u8; 2];
        let got = read_header(file, &mut tail)?;
        return match got {
            1 => Ok(reported_len),
            2 => {
                if has_byte_at(file, cap)? {
                    return Err(HostMediaReject::TooLarge);
                }
                count_actual_bytes_from(file, reported_len.saturating_add(1), cap)
            }
            _ => count_actual_bytes_from(file, header_len_u64, cap),
        };
    }
    if has_byte_at(file, cap)? {
        return Err(HostMediaReject::TooLarge);
    }
    count_actual_bytes_from(file, header_len_u64, cap)
}

fn has_byte_at(file: &mut File, offset: u64) -> Result<bool, HostMediaReject> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| HostMediaReject::Outside)?;
    let mut probe = [0u8; 1];
    Ok(read_header(file, &mut probe)? > 0)
}

fn count_actual_bytes_from(
    file: &mut File,
    start_offset: u64,
    cap: u64,
) -> Result<u64, HostMediaReject> {
    file.seek(SeekFrom::Start(start_offset))
        .map_err(|_| HostMediaReject::Outside)?;
    let mut total = start_offset;
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Ok(total),
            Ok(n) => {
                total = total.saturating_add(n as u64);
                if total > cap {
                    return Err(HostMediaReject::TooLarge);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(HostMediaReject::Outside),
        }
    }
}

fn read_header(file: &mut File, buf: &mut [u8]) -> Result<usize, HostMediaReject> {
    let mut n = 0;
    while n < buf.len() {
        match file.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(read) => n += read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(HostMediaReject::Outside),
        }
    }
    Ok(n)
}

#[cfg(test)]
mod fuse_actual_bytes_tests {
    use super::*;
    use std::io::Write;

    const VALID_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89";

    #[test]
    fn accepts_media_when_st_size_is_zero_or_over_reported_and_returns_actual_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let small_png = dir.path().join("small.png");
        std::fs::write(&small_png, VALID_PNG).unwrap();

        // FUSE/gocryptfs reports st_size = 0 on a non-empty PNG.
        let mut f = File::open(&small_png).unwrap();
        let verified = verify_host_media_fd(&mut f, &small_png, 0).unwrap();
        assert_eq!(verified.mime, "image/png");
        assert_eq!(verified.actual_len, VALID_PNG.len() as u64);

        // FUSE/gocryptfs over-reports ciphertext st_size above MAX_WORKSPACE_FILE while actual
        // readable bytes are small and valid.
        let mut f2 = File::open(&small_png).unwrap();
        let verified2 =
            verify_host_media_fd(&mut f2, &small_png, MAX_WORKSPACE_FILE + 4096).unwrap();
        assert_eq!(verified2.mime, "image/png");
        assert_eq!(verified2.actual_len, VALID_PNG.len() as u64);

        // Larger PNG (> 512 header buffer) with st_size = 0 and with over-reported st_size.
        let big_png = dir.path().join("big.png");
        let mut payload = VALID_PNG.to_vec();
        payload.resize(2048, 0xAB);
        std::fs::write(&big_png, &payload).unwrap();

        for reported in [0u64, 600, 4096, MAX_WORKSPACE_FILE + 128] {
            let mut fh = File::open(&big_png).unwrap();
            let v = verify_host_media_fd(&mut fh, &big_png, reported).unwrap();
            assert_eq!(v.mime, "image/png", "reported={reported}");
            assert_eq!(v.actual_len, payload.len() as u64, "reported={reported}");
        }
    }

    #[test]
    fn rejects_empty_file_even_with_nonzero_st_size_and_rejects_oversized_even_with_small_st_size()
    {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.png");
        std::fs::write(&empty, b"").unwrap();
        let mut f = File::open(&empty).unwrap();
        assert_eq!(
            verify_host_media_fd(&mut f, &empty, 4096),
            Err(HostMediaReject::Unsupported)
        );

        // Oversized SVG (> MAX_SVG_HOST_MEDIA_BYTES) whose FUSE st_size falsely claims 128 bytes.
        let huge_svg = dir.path().join("huge.svg");
        let mut svg_file = File::create(&huge_svg).unwrap();
        svg_file
            .write_all(b"<svg xmlns=\"http://www.w3.org/2000/svg\">")
            .unwrap();
        svg_file.set_len(MAX_SVG_HOST_MEDIA_BYTES + 1).unwrap();
        drop(svg_file);

        let mut f_svg = File::open(&huge_svg).unwrap();
        assert_eq!(
            verify_host_media_fd(&mut f_svg, &huge_svg, 128),
            Err(HostMediaReject::TooLarge)
        );
    }
}
