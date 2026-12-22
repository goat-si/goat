//! Note path rules of the Notes contract (`packages/contracts/src/notes.ts`, `NotePath`).
//!
//! A path is `note.md` or `folder/note.md`, in NFC. A folder may be called `notes`, so no prefix is ever stripped.
//! Lengths are UTF-16 units and "whitespace" is what JavaScript's `trim` removes, because the hub checks them there.

use thiserror::Error;

use super::nfc::to_nfc;

/// Longest note path in UTF-16 units (`NOTE_PATH_MAX_LENGTH`).
pub const NOTE_PATH_MAX_UTF16: usize = 300;
/// Longest folder name in UTF-16 units (`NOTE_FOLDER_MAX_LENGTH`).
pub const NOTE_FOLDER_MAX_UTF16: usize = 120;
/// Hidden folder that holds files embedded in notes (`NOTE_ATTACHMENTS_FOLDER`).
pub const NOTE_ATTACHMENTS_FOLDER: &str = ".attachments";

/// Why a note path, request or stored row was refused before anything was sent.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotesWireError {
    #[error("invalid note path: {reason}")]
    InvalidPath { reason: String },
    #[error("invalid `{field}`: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("note body exceeds limit ({bytes} > {max})")]
    BodyTooLarge { bytes: u64, max: u64 },
    #[error("invalid note json: {reason}")]
    InvalidJson { reason: String },
    #[error("note edit state conflict: {reason}")]
    InvalidTransition { reason: String },
}

fn bad_path(reason: impl Into<String>) -> NotesWireError {
    NotesWireError::InvalidPath {
        reason: reason.into(),
    }
}

pub(super) fn is_js_whitespace(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

pub(super) fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && js_trim(segment) == segment
        && !segment
            .chars()
            .any(|c| c <= '\u{1f}' || matches!(c, '\u{7f}' | '\\' | '/' | ':'))
}

fn check_folder(folder: &str) -> Result<(), NotesWireError> {
    if utf16_len(folder) > NOTE_FOLDER_MAX_UTF16 {
        return Err(bad_path(format!(
            "a folder name has at most {NOTE_FOLDER_MAX_UTF16} characters"
        )));
    }
    if !is_segment(folder) {
        return Err(bad_path(
            "a folder name has no slash, colon, leading dot, outer space or control character",
        ));
    }
    Ok(())
}

/// Returns the canonical form of a note path: outer whitespace removed, NFC, then checked against the contract.
pub fn canonical_note_path(raw: &str) -> Result<String, NotesWireError> {
    let path = to_nfc(js_trim(raw));
    if utf16_len(&path) > NOTE_PATH_MAX_UTF16 {
        return Err(bad_path(format!(
            "a path has at most {NOTE_PATH_MAX_UTF16} characters"
        )));
    }
    let (folder, file) = match path.split_once('/') {
        Some((folder, file)) => (Some(folder), file),
        None => (None, path.as_str()),
    };
    if let Some(folder) = folder {
        check_folder(folder)?;
    }
    if file.contains('/') {
        return Err(bad_path("a note has at most one folder"));
    }
    if !is_segment(file) || file.strip_suffix(".md").is_none_or(str::is_empty) {
        return Err(bad_path("a note is a visible .md file name"));
    }
    Ok(path)
}

/// Returns the canonical form of one notes folder name.
pub fn canonical_note_folder(raw: &str) -> Result<String, NotesWireError> {
    let folder = to_nfc(js_trim(raw));
    check_folder(&folder)?;
    Ok(folder)
}

/// Path that identifies an outbox row. A row saved under older, looser rules keeps its own spelling in NFC, so the
/// person can still see, send or discard it.
pub fn note_outbox_path(raw: &str) -> String {
    canonical_note_path(raw).unwrap_or_else(|_| to_nfc(raw))
}

/// True for `.attachments/<16 hex>.<extension>` (`NoteAttachmentPath`).
pub fn is_note_attachment_path(path: &str) -> bool {
    let Some((name, extension)) = path
        .strip_prefix(NOTE_ATTACHMENTS_FOLDER)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|file| file.split_once('.'))
    else {
        return false;
    };
    let lower_alnum = |b: u8| b.is_ascii_digit() || b.is_ascii_lowercase();
    name.len() == 16
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && (1..=10).contains(&extension.len())
        && extension.bytes().all(lower_alnum)
}

fn percent_decode(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let high = char::from(bytes.next()?).to_digit(16)?;
        let low = char::from(bytes.next()?).to_digit(16)?;
        out.push(u8::try_from(high * 16 + low).ok()?);
    }
    String::from_utf8(out).ok()
}

fn has_scheme(src: &str) -> bool {
    src.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    })
}

/// Path from the notes root of an attachment that a note references, or `None` for anything else
/// (`resolveNoteFilePath` in `packages/client-runtime/src/notes/embeds.ts`).
pub fn resolve_note_file_path(note_path: &str, src: &str) -> Option<String> {
    if has_scheme(src) || src.starts_with("//") {
        return None;
    }
    let mut segments: Vec<String> = match note_path.rsplit_once('/') {
        Some((folder, _)) if !src.starts_with('/') => {
            folder.split('/').map(str::to_owned).collect()
        }
        _ => Vec::new(),
    };
    for raw in src.split('/') {
        if raw.is_empty() || raw == "." {
            continue;
        }
        let segment = percent_decode(raw)?;
        if segment == ".." {
            segments.pop()?;
        } else {
            segments.push(segment);
        }
    }
    let path = segments.join("/");
    is_note_attachment_path(&path).then_some(path)
}
