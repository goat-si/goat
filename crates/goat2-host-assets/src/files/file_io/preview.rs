//! Strict offline previews. Korean source offsets always refer to the original file.
use super::read_file::escaped_len;
use super::*;

fn binary_control(c: char) -> bool {
    c.is_control() && !matches!(c, '\t' | '\r' | '\n')
}

/// The low-level reader also serves legacy callers which inspect lossy results. Public reads
/// must never return lossy contents. The viewer already refuses edits to unsupported encodings.
pub fn checked_preview(file: WorkspaceFile) -> Outcome<WorkspaceFile> {
    if file.contents.chars().any(binary_control) {
        return Err(FileFailure::BinaryFile);
    }
    if file
        .text_format
        .as_ref()
        .is_some_and(|f| f.encoding == WorkspaceTextEncoding::Unsupported)
        && file.contents.contains(char::REPLACEMENT_CHARACTER)
    {
        return Err(FileFailure::UnsupportedTextFormat);
    }
    Ok(file)
}

/// WHATWG EUC-KR includes CP949 extensions. Require a complete, valid stream and actual
/// Hangul. In particular, a lone invalid UTF-8 byte isn't enough evidence for a guess.
pub(super) fn korean(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(BOM) || std::str::from_utf8(bytes).is_ok() {
        return None;
    }
    let decoded = encoding_rs::EUC_KR.decode_without_bom_handling_and_without_replacement(bytes)?;
    if !decoded.chars().any(|c| ('가'..='힣').contains(&c)) || decoded.chars().any(binary_control)
    {
        return None;
    }
    Some(decoded.into_owned())
}

pub(super) fn render(
    bytes: &[u8],
    decoded: &str,
    relative_path: String,
    range: Option<WorkspaceFileRange>,
    budget: usize,
) -> Outcome<WorkspaceFile> {
    let start = range.as_ref().map_or(0, |r| r.offset as usize);
    let end = range
        .as_ref()
        .map_or(bytes.len(), |r| start.saturating_add(r.length as usize));
    let mut raw = 0;
    let mut escaped = 0;
    let mut contents = String::new();
    for c in decoded.chars() {
        // EUC-KR maps ASCII to one byte, all other scalars to one two-byte sequence.
        let next = raw + if c.is_ascii() { 1 } else { 2 };
        if raw < start {
            if next > start {
                return Err(FileFailure::OperationFailed);
            }
        } else {
            escaped += escaped_len(c);
            if next > end
                || escaped > budget
                || contents.len() + c.len_utf8() > limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES
            {
                break;
            }
            contents.push(c);
        }
        raw = next;
    }
    let truncated = raw < bytes.len();
    if truncated && raw == start {
        return Err(FileFailure::OperationFailed);
    }
    let paged = range.is_some() || truncated;
    Ok(WorkspaceFile {
        relative_path,
        version: (start == 0 && !truncated).then(|| version_of(bytes)),
        byte_length: bytes.len() as u64,
        truncated,
        text_format: Some(text_format(
            &contents,
            WorkspaceTextEncoding::Unsupported,
            false,
        )),
        contents,
        exists: Some(true),
        offset: paged.then_some(start as u64),
        next_offset: paged.then_some(raw as u64),
    })
}
