//! Safe Unicode NFC `<= 240` UTF-8 byte extension-preserving download filename sanitizer.
//!
//! Defends against path traversal, control/bidi spoofing, multi-byte UTF-8 byte-limit overflows
//! (e.g. CJK filenames exceeding filesystem limits), and Windows reserved device names
//! (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`).

use unicode_normalization::UnicodeNormalization;

/// Maximum UTF-8 byte length of a sanitized download filename (leaves headroom for temp/unique
/// suffixes under 255-byte filesystem component caps).
pub const MAX_DOWNLOAD_FILENAME_BYTES: usize = 240;

/// Maximum UTF-8 byte length preserved for a file extension during stem truncation.
const MAX_EXTENSION_BYTES: usize = 32;

const FALLBACK_FILENAME: &str = "download";

/// Compound extensions preserved intact when truncating long stems.
const COMPOUND_EXTENSIONS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4"];

fn is_forbidden_unicode(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

fn is_illegal_path_char(ch: char) -> bool {
    matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem).trim_end_matches(' ');
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Splits `name` into `(stem, extension)` preserving safe compound or single extensions.
fn split_stem_and_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for compound in COMPOUND_EXTENSIONS {
        if lower.ends_with(compound) && name.len() > compound.len() {
            let split_at = name.len() - compound.len();
            if name.is_char_boundary(split_at) {
                return (&name[..split_at], &name[split_at..]);
            }
        }
    }
    if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        let ext = &name[dot..];
        let valid_ext = ext.len() > 1
            && ext.len() <= MAX_EXTENSION_BYTES
            && ext[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        if valid_ext {
            return (&name[..dot], ext);
        }
    }
    (name, "")
}

/// Truncates `s` to at most `max_bytes` UTF-8 bytes without splitting any Unicode scalar value.
fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = 0usize;
    for (idx, ch) in s.char_indices() {
        let next = idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    &s[..end]
}

/// Sanitizes an untrusted browser download filename into a safe, NFC-normalized filename of at
/// most [`MAX_DOWNLOAD_FILENAME_BYTES`] (240) UTF-8 bytes, preserving the extension and prefixing
/// Windows reserved device names with `_`.
pub fn sanitize_download_filename(raw: &str) -> String {
    // 1. Strip directory prefixes across both POSIX `/` and Windows `\` separators.
    let base = raw
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or("");

    // 2. Unicode NFC normalization, control/bidi removal, and illegal char replacement.
    let mut cleaned = String::with_capacity(base.len());
    for ch in base.nfc() {
        if is_forbidden_unicode(ch) {
            continue;
        }
        if is_illegal_path_char(ch) {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }

    // 3. Trim leading spaces and trailing dots/spaces (Windows silently strips trailing dots/spaces).
    let trimmed = cleaned.trim_start_matches(' ').trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '.') {
        return FALLBACK_FILENAME.to_owned();
    }

    let (raw_stem, ext) = split_stem_and_ext(trimmed);
    let mut stem = raw_stem.trim_end_matches(['.', ' ']).to_owned();
    if stem.is_empty() || stem.chars().all(|c| c == '.') {
        stem = FALLBACK_FILENAME.to_owned();
    }

    // 4. Prefix Windows reserved device names (bare or with any extension) with `_`.
    if is_windows_reserved_stem(&stem) {
        stem.insert(0, '_');
    }

    // 5. Enforce <= 240 UTF-8 bytes while preserving the extension on valid char boundaries.
    let max_stem_bytes = MAX_DOWNLOAD_FILENAME_BYTES.saturating_sub(ext.len());
    if stem.len() > max_stem_bytes {
        stem = truncate_utf8_bytes(&stem, max_stem_bytes)
            .trim_end_matches(['.', ' '])
            .to_owned();
        if stem.is_empty() || stem.chars().all(|c| c == '.') {
            stem = truncate_utf8_bytes(FALLBACK_FILENAME, max_stem_bytes).to_owned();
        }
        if is_windows_reserved_stem(&stem) {
            let reduced = max_stem_bytes.saturating_sub(1);
            stem = format!("_{}", truncate_utf8_bytes(&stem, reduced));
        }
    }

    let out = format!("{stem}{ext}");
    if out.is_empty() {
        FALLBACK_FILENAME.to_owned()
    } else if out.len() > MAX_DOWNLOAD_FILENAME_BYTES {
        truncate_utf8_bytes(&out, MAX_DOWNLOAD_FILENAME_BYTES).to_owned()
    } else {
        out
    }
}
