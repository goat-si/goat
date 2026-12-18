//! Staged composer attachment manifests (path + SHA-256 digest, never raw bytes) and iOS
//! container-UUID path rebasing (`apps/mobile/src/lib/composerAttachmentFiles.ts` parity).

use serde::{Deserialize, Serialize};
use url::Url;

use crate::composer::ComposerError;

/// Subdirectory under the app's Documents folder holding staged composer attachments.
pub const COMPOSER_ATTACHMENT_DIRECTORY: &str = "t3-composer-attachments";

/// Maximum attachments allowed on a single composer draft.
pub const MAX_ATTACHMENTS_PER_DRAFT: usize = 16;

/// Maximum individual attachment byte size (50 MiB).
pub const MAX_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;

/// Maximum aggregate attachment byte size per draft (100 MiB).
pub const MAX_TOTAL_ATTACHMENTS_BYTES: u64 = 100 * 1024 * 1024;

/// Metadata manifest for a staged attachment; references local file path and SHA-256 digest
/// rather than holding raw binary payloads in memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerAttachmentManifest {
    pub attachment_id: String,
    pub file_path: String,
    pub file_name: String,
    pub mime_type: String,
    pub byte_size: u64,
    /// Lowercase 64-character hex SHA-256 content digest.
    pub sha256_hex: String,
    pub staged_at_ms: u64,
}

/// Validate a local attachment path or `file:///` URI BEFORE any URL normalization.
///
/// Explicit local-path policy:
/// - Accepts either a local `file:///...` URI (empty host, no query/fragment) or a plain local
///   POSIX path (`/path/...` or relative `t3-composer-attachments/...`).
/// - Rejects all non-`file` schemes (including opaque `data:`, `content:`, `javascript:`, `http:`),
///   UNC/scheme-relative paths (`//host/share`), backslashes, control characters (`\0`, `\r`, `\n`),
///   and literal or percent-encoded `.` / `..` / `/` / `\` traversal segments prior to URL parsing.
///
/// Note: callers opening the file on disk must still enforce filesystem-level symlink containment.
pub fn validate_attachment_path(raw: &str) -> Result<String, ComposerError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ComposerError::InvalidAttachmentPath {
            reason: "attachment path must not be empty".into(),
        });
    }
    if trimmed.contains('\0')
        || trimmed.contains('\\')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
    {
        return Err(ComposerError::InvalidAttachmentPath {
            reason: "attachment path contains forbidden control or backslash characters".into(),
        });
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("file:") {
        if !lower.starts_with("file:///") {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "file URI must use local `file:///` form with empty host".into(),
            });
        }
        if trimmed.contains('?') || trimmed.contains('#') {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "file URI must not include query or fragment".into(),
            });
        }
        // Inspect RAW path segments BEFORE Url::parse normalizes `/../` or `/%2e%2e/`.
        let raw_path = &trimmed["file://".len()..];
        validate_raw_and_decoded_uri_segments(raw_path)?;

        let parsed = Url::parse(trimmed).map_err(|err| ComposerError::InvalidAttachmentPath {
            reason: format!("malformed file URI: {err}"),
        })?;
        if parsed.scheme() != "file"
            || parsed.host_str().is_some_and(|h| !h.is_empty())
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "file URI must not include host, query, or fragment".into(),
            });
        }
        // Also inspect post-parse decoded path as defense-in-depth.
        validate_raw_and_decoded_uri_segments(parsed.path())?;
    } else if trimmed.starts_with("//") {
        return Err(ComposerError::InvalidAttachmentPath {
            reason: "scheme-relative or UNC paths (`//host/...`) are rejected".into(),
        });
    } else if trimmed.contains(':') {
        return Err(ComposerError::InvalidAttachmentPath {
            reason: "non-file URI schemes are rejected; provide a local path or `file:///` URI"
                .into(),
        });
    } else {
        if trimmed
            .split('/')
            .any(|segment| segment == ".." || segment == ".")
        {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "attachment path must not contain `.` or `..` traversal segments".into(),
            });
        }
    }

    Ok(trimmed.to_owned())
}

fn validate_raw_and_decoded_uri_segments(raw_path: &str) -> Result<(), ComposerError> {
    for raw_seg in raw_path.split('/') {
        if raw_seg == "." || raw_seg == ".." {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "attachment URI must not contain `.` or `..` traversal segments".into(),
            });
        }
        let decoded = decode_percent_strict(raw_seg)?;
        if decoded.contains('\0')
            || decoded.contains('\\')
            || decoded.contains('/')
            || decoded.contains('\r')
            || decoded.contains('\n')
        {
            return Err(ComposerError::InvalidAttachmentPath {
                reason:
                    "decoded attachment URI segment contains forbidden separator or control char"
                        .into(),
            });
        }
        if decoded == "." || decoded == ".." {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "attachment URI must not contain percent-encoded `.` or `..` traversal"
                    .into(),
            });
        }
    }
    Ok(())
}

/// Validate a complete [`ComposerAttachmentManifest`].
pub fn validate_attachment_manifest(
    manifest: &ComposerAttachmentManifest,
) -> Result<(), ComposerError> {
    if manifest.attachment_id.trim().is_empty() || manifest.attachment_id.contains('\0') {
        return Err(ComposerError::InvalidDraft {
            field: "attachment_id".into(),
            reason: "attachment_id must be non-empty without NUL bytes".into(),
        });
    }
    validate_attachment_path(&manifest.file_path)?;
    if manifest.file_name.trim().is_empty()
        || manifest.file_name.contains('/')
        || manifest.file_name.contains('\\')
        || manifest.file_name.contains('\0')
        || manifest.file_name == "."
        || manifest.file_name == ".."
    {
        return Err(ComposerError::InvalidDraft {
            field: "file_name".into(),
            reason: "file_name must be a safe basename".into(),
        });
    }
    if manifest.mime_type.trim().is_empty()
        || manifest.mime_type.contains('\0')
        || !manifest.mime_type.contains('/')
    {
        return Err(ComposerError::InvalidDraft {
            field: "mime_type".into(),
            reason: "mime_type must be a valid media type (e.g. image/png)".into(),
        });
    }
    if manifest.byte_size == 0 || manifest.byte_size > MAX_ATTACHMENT_BYTES {
        return Err(ComposerError::InvalidDraft {
            field: "byte_size".into(),
            reason: format!(
                "attachment byte_size must be in 1..={MAX_ATTACHMENT_BYTES}, got {}",
                manifest.byte_size
            ),
        });
    }
    if !is_valid_sha256_hex(&manifest.sha256_hex) {
        return Err(ComposerError::InvalidDraft {
            field: "sha256_hex".into(),
            reason: "sha256_hex must be 64 lowercase hexadecimal characters".into(),
        });
    }
    Ok(())
}

/// Rebase an owned staged attachment URI across iOS application container UUID rotations.
///
/// Mirrors `resolveOwnedComposerAttachmentFileUri` in `apps/mobile/src/lib/composerAttachmentFiles.ts`:
/// - Only paths directly inside `<Documents>/t3-composer-attachments/<filename>` are accepted.
/// - Rebase across differing iOS container UUIDs is permitted ONLY when both paths share the same
///   `.../Containers/Data/Application/` prefix (case-insensitive) and `<filename>` begins with a
///   generated UUID prefix.
pub fn rebase_ios_container_attachment_path(
    attachment_uri: &str,
    current_documents_uri: &str,
) -> Result<String, ComposerError> {
    validate_attachment_path(attachment_uri)?;
    validate_attachment_path(current_documents_uri)?;

    let source_path = extract_file_path(attachment_uri)?;
    let target_doc_path = extract_file_path(current_documents_uri)?
        .trim_end_matches('/')
        .to_owned();

    let (source_doc_path, file_name) = split_owned_attachment(&source_path).ok_or_else(|| {
        ComposerError::InvalidAttachmentPath {
            reason: format!("attachment is not directly inside `{COMPOSER_ATTACHMENT_DIRECTORY}`"),
        }
    })?;

    if source_doc_path != target_doc_path {
        let src_prefix = ios_container_prefix(&source_doc_path);
        let dst_prefix = ios_container_prefix(&target_doc_path);
        if src_prefix.is_none() || src_prefix != dst_prefix || !has_generated_uuid_prefix(file_name)
        {
            return Err(ComposerError::InvalidAttachmentPath {
                reason: "attachment container does not match current documents root".into(),
            });
        }
    }

    if current_documents_uri
        .to_ascii_lowercase()
        .starts_with("file:")
    {
        let mut resolved = Url::parse(current_documents_uri).map_err(|err| {
            ComposerError::InvalidAttachmentPath {
                reason: format!("invalid documents URI: {err}"),
            }
        })?;
        let base_path = resolved.path().trim_end_matches('/');
        let encoded_name = percent_encode_filename(file_name);
        resolved.set_path(&format!(
            "{base_path}/{COMPOSER_ATTACHMENT_DIRECTORY}/{encoded_name}"
        ));
        Ok(resolved.into())
    } else {
        let base = current_documents_uri.trim_end_matches('/');
        Ok(format!(
            "{base}/{COMPOSER_ATTACHMENT_DIRECTORY}/{file_name}"
        ))
    }
}

fn extract_file_path(raw: &str) -> Result<String, ComposerError> {
    let path = if raw.to_ascii_lowercase().starts_with("file:") {
        let parsed = Url::parse(raw).map_err(|err| ComposerError::InvalidAttachmentPath {
            reason: format!("malformed file URI: {err}"),
        })?;
        decode_percent_strict(parsed.path())?
    } else {
        raw.to_owned()
    };
    Ok(path
        .strip_prefix("/private/var/")
        .map_or(path.clone(), |rest| format!("/var/{rest}")))
}

fn split_owned_attachment(path: &str) -> Option<(String, &str)> {
    let marker = format!("/{COMPOSER_ATTACHMENT_DIRECTORY}/");
    let idx = path.rfind(&marker)?;
    let name = &path[idx + marker.len()..];
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return None;
    }
    Some((path[..idx].to_owned(), name))
}

fn ios_container_prefix(doc_path: &str) -> Option<String> {
    const MARKER: &str = "/containers/data/application/";
    const SUFFIX: &str = "/documents";
    let lower = doc_path.to_ascii_lowercase();
    let marker_idx = lower.find(MARKER)?;
    let rest = &lower[marker_idx + MARKER.len()..];
    let uuid = rest.strip_suffix(SUFFIX)?;
    if is_uuid_segment(uuid) {
        Some(lower[..marker_idx + MARKER.len()].to_owned())
    } else {
        None
    }
}

fn has_generated_uuid_prefix(file_name: &str) -> bool {
    file_name.len() > 37
        && file_name.as_bytes().get(36) == Some(&b'-')
        && is_uuid_segment(&file_name[..36])
}

fn is_uuid_segment(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn decode_percent_strict(input: &str) -> Result<String, ComposerError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(ComposerError::InvalidAttachmentPath {
                    reason: "truncated percent-encoding in attachment URI".into(),
                });
            }
            let hi =
                hex_nibble(bytes[i + 1]).ok_or_else(|| ComposerError::InvalidAttachmentPath {
                    reason: "invalid hex escape in attachment URI".into(),
                })?;
            let lo =
                hex_nibble(bytes[i + 2]).ok_or_else(|| ComposerError::InvalidAttachmentPath {
                    reason: "invalid hex escape in attachment URI".into(),
                })?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ComposerError::InvalidAttachmentPath {
        reason: "decoded attachment URI is not valid UTF-8".into(),
    })
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0f));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}
