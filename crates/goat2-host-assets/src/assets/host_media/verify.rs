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

/// Checks MIME type and file header magic bytes on an already-opened descriptor, rewinding to 0.
pub(crate) fn verify_host_media_fd(
    file: &mut File,
    path: &Path,
    file_len: u64,
) -> Result<&'static str, HostMediaReject> {
    let by_ext = content_type_for_path(path);
    let safe_mime = if by_ext == "image/svg+xml" || by_ext == "application/pdf" {
        by_ext
    } else {
        normalize_safe_media_mime(by_ext).ok_or(HostMediaReject::NotMedia)?
    };
    if file_len == 0 || file_len > MAX_WORKSPACE_FILE {
        return Err(if file_len > MAX_WORKSPACE_FILE {
            HostMediaReject::TooLarge
        } else {
            HostMediaReject::Unsupported
        });
    }
    if safe_mime == "image/svg+xml" {
        if file_len > MAX_SVG_HOST_MEDIA_BYTES {
            return Err(HostMediaReject::TooLarge);
        }
        let mut header = [0u8; 4096];
        let n = read_header(file, &mut header)?;
        if !looks_like_svg(&header[..n]) {
            return Err(HostMediaReject::Unsupported);
        }
    } else if safe_mime == "application/pdf" {
        let mut header = [0u8; 16];
        let n = read_header(file, &mut header)?;
        if !header[..n].starts_with(b"%PDF-") {
            return Err(HostMediaReject::Unsupported);
        }
    } else {
        let mut header = [0u8; 512];
        let n = read_header(file, &mut header)?;
        if sniff_media_mime(&header[..n]) != Some(safe_mime) {
            return Err(HostMediaReject::Unsupported);
        }
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| HostMediaReject::Outside)?;
    Ok(safe_mime)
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
