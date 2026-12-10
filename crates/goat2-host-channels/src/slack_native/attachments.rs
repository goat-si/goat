//! Attachment checks, mirroring Slack `attachments.ts` and `routing.ts`.

use super::validate::{js_trim, utf16_len};
use serde::Serialize;
use serde_json::{Number, Value};
use std::collections::HashSet;

const ALLOWED_MIME_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/tiff",
    "image/avif",
    "text/plain",
    "text/markdown",
    "text/x-markdown",
    "text/csv",
    "text/tab-separated-values",
    "text/yaml",
    "text/x-yaml",
    "text/css",
    "text/x-log",
    "text/x-diff",
    "text/x-patch",
    "text/x-python",
    "text/x-rust",
    "text/x-typescript",
    "text/x-go",
    "text/x-c",
    "text/x-c++",
    "text/x-java-source",
    "text/x-sql",
    "application/json",
    "application/pdf",
    "application/yaml",
    "application/x-yaml",
    "application/toml",
    "application/x-toml",
    "application/sql",
];
const BLOCKED_MIME_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-dosexec",
    "application/vnd.microsoft.portable-executable",
    "application/x-executable",
    "application/x-mach-binary",
    "application/x-elf",
    "application/x-apple-diskimage",
    "application/x-msi",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-csh",
    "application/x-bat",
    "application/x-powershell",
    "text/x-shellscript",
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "text/javascript",
    "application/javascript",
    "application/ecmascript",
    "application/java-archive",
    "application/x-java-archive",
    "application/hta",
    "application/x-ms-shortcut",
    "application/x-iso9660-image",
    "application/vnd.ms-cab-compressed",
];
const BLOCKED_EXTENSIONS: &[&str] = &[
    ".exe", ".dll", ".com", ".scr", ".pif", ".dmg", ".pkg", ".mpkg", ".app", ".sh", ".bash",
    ".zsh", ".csh", ".ksh", ".bat", ".cmd", ".ps1", ".psm1", ".msi", ".msp", ".vbs", ".vbe",
    ".wsf", ".wsh", ".hta", ".jar", ".war", ".ear", ".html", ".htm", ".xhtml", ".svg", ".svgz",
    ".lnk", ".iso", ".cab", ".deb", ".rpm", ".apk", ".ipa", ".elf", ".so", ".dylib", ".sys",
    ".drv", ".reg",
];
const SAFE_TEXT_FALLBACK_EXTENSIONS: &[&str] = &[
    ".txt",
    ".md",
    ".markdown",
    ".json",
    ".csv",
    ".tsv",
    ".log",
    ".yaml",
    ".yml",
    ".toml",
    ".ini",
    ".conf",
    ".diff",
    ".patch",
    ".ts",
    ".tsx",
    ".py",
    ".rs",
    ".go",
    ".java",
    ".c",
    ".h",
    ".cpp",
    ".hpp",
    ".sql",
    ".css",
    ".scss",
    ".rb",
];

/// Default per-file size limit from `attachments.ts`.
pub const DEFAULT_MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// Default maximum attachment count from `attachments.ts`.
pub const DEFAULT_MAX_ATTACHMENTS_PER_MESSAGE: usize = 10;
/// Default total size limit from `attachments.ts`.
pub const DEFAULT_MAX_TOTAL_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum filename UTF-16 length from `attachments.ts`.
pub const MAX_SANITIZED_FILENAME_LENGTH: usize = 180;

/// Parsed Slack file from `parseSlackFiles` in `routing.ts`.
#[derive(Debug, Clone, Default)]
pub struct SlackFileObject {
    /// Slack file identifier.
    pub id: String,
    /// File name.
    pub name: Option<String>,
    /// File title.
    pub title: Option<String>,
    /// Reported MIME type.
    pub mimetype: Option<String>,
    /// Reported file type.
    pub filetype: Option<String>,
    /// Reported size.
    pub size: Option<Number>,
    /// Private URL.
    pub url_private: Option<String>,
    /// Private download URL.
    pub url_private_download: Option<String>,
    /// Permalink.
    pub permalink: Option<String>,
    /// Slack mode.
    pub mode: Option<String>,
}
/// Policy overrides from `attachments.ts`.
#[derive(Debug, Clone, Default)]
pub struct AttachmentPolicy {
    /// Maximum file bytes.
    pub max_bytes_per_file: Option<u64>,
    /// Maximum accepted count.
    pub max_attachments_per_message: Option<usize>,
    /// Maximum total bytes.
    pub max_total_bytes: Option<u64>,
    /// Additional allowed MIME types.
    pub extra_allowed_mime_types: HashSet<String>,
}
/// Accepted attachment from `validateSlackAttachment`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedAttachment {
    /// File ID.
    pub id: String,
    /// Safe filename.
    pub filename: String,
    /// Effective MIME type.
    pub mime_type: String,
    /// Original JSON size.
    pub size_bytes: Number,
    /// Private download URL.
    pub download_url: String,
    /// Safe title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}
/// Rejected attachment from `validateSlackAttachment`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedAttachment {
    /// File ID.
    pub id: String,
    /// Safe filename.
    pub filename: String,
    /// Rejection reason.
    pub reason: &'static str,
    /// Human-readable detail.
    pub detail: String,
}
/// Validation outcome from `validateSlackAttachment`.
#[derive(Debug, Clone, PartialEq)]
pub enum AttachmentValidationResult {
    /// Accepted file.
    Accepted(SanitizedAttachment),
    /// Rejected file.
    Rejected(RejectedAttachment),
}
/// Batch result from `filterSlackAttachments`.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentFilterResult {
    /// Accepted files.
    pub accepted: Vec<SanitizedAttachment>,
    /// Rejected files.
    pub rejected: Vec<RejectedAttachment>,
    /// Total size of accepted files.
    pub total_accepted_bytes: f64,
}
/// Mirrors `isAllowedSlackDownloadUrl` in `attachments.ts`.
pub fn is_allowed_slack_download_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(js_trim(raw)) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let valid = host.split('.').all(|label| {
        !label.is_empty()
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    });
    valid
        && (host == "files.slack.com"
            || host.ends_with(".slack.com")
            || host.ends_with(".slack-files.com"))
}
fn extension(s: &str) -> String {
    match s.rfind('.') {
        Some(i) if i > 0 && i + 1 < s.len() => s.get(i..).unwrap_or_default().to_lowercase(),
        _ => String::new(),
    }
}
fn cut(s: &str, units: usize) -> &str {
    let mut count = 0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if count + c.len_utf16() > units {
            break;
        }
        count += c.len_utf16();
        end = i + c.len_utf8();
    }
    s.get(..end).unwrap_or_default()
}
fn trim_dots(s: &str) -> &str {
    s.trim_end_matches(|c: char| c == '.' || c.is_whitespace() || c == '\u{feff}')
}
fn fallback(id: Option<&str>) -> String {
    let id: String = id
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(32)
        .collect();
    if id.is_empty() {
        "attachment".into()
    } else {
        format!("attachment-{id}")
    }
}
/// Mirrors `sanitizeSlackFilename` in `attachments.ts`.
pub fn sanitize_slack_filename(raw: Option<&str>, fallback_id: Option<&str>) -> String {
    let cleaned: String = raw.unwrap_or_default().chars().filter(|c| !matches!(*c, '\u{0000}'..='\u{001f}' | '\u{007f}' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).map(|c| if c == '\\' { '/' } else { c }).collect();
    let base = cleaned
        .split('/')
        .map(js_trim)
        .rfind(|s| !s.is_empty() && !s.chars().all(|c| c == '.'))
        .unwrap_or_default();
    let base = trim_dots(base.trim_start_matches('.'));
    let mut normalized = String::new();
    let mut dots = 0;
    for c in base.chars().chain(std::iter::once('\0')) {
        if c == '.' {
            dots += 1;
        } else {
            if dots == 1 {
                normalized.push('.');
            } else if dots > 1 {
                normalized.push('_');
            }
            dots = 0;
            if c != '\0' {
                normalized.push(c);
            }
        }
    }
    let base = js_trim(trim_dots(normalized.trim_start_matches('.')));
    if base.is_empty() {
        return fallback(fallback_id);
    }
    if utf16_len(base) <= MAX_SANITIZED_FILENAME_LENGTH {
        return base.into();
    }
    let ext = extension(base);
    if !ext.is_empty() && utf16_len(&ext) <= 16 {
        let stem = trim_dots(cut(
            base,
            MAX_SANITIZED_FILENAME_LENGTH
                .saturating_sub(utf16_len(&ext))
                .max(1),
        ));
        return format!("{}{ext}", if stem.is_empty() { "file" } else { stem });
    }
    let truncated = trim_dots(cut(base, MAX_SANITIZED_FILENAME_LENGTH));
    if truncated.is_empty() {
        fallback(fallback_id)
    } else {
        truncated.into()
    }
}
/// Mirrors `parseSlackFiles` in `routing.ts`.
pub fn parse_slack_files(raw: &Value) -> Vec<SlackFileObject> {
    raw.as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let obj = entry.as_object()?;
            let s = |key: &str| obj.get(key).and_then(Value::as_str).map(str::to_owned);
            Some(SlackFileObject {
                id: s("id").filter(|v| !v.is_empty())?,
                name: s("name"),
                title: s("title"),
                mimetype: s("mimetype"),
                filetype: s("filetype"),
                size: obj.get("size").and_then(Value::as_number).cloned(),
                url_private: s("url_private"),
                url_private_download: s("url_private_download"),
                permalink: s("permalink"),
                mode: s("mode"),
            })
        })
        .collect()
}
/// Mirrors `validateSlackAttachment` in `attachments.ts`.
pub fn validate_slack_attachment(
    file: &SlackFileObject,
    policy: &AttachmentPolicy,
) -> AttachmentValidationResult {
    let filename = sanitize_slack_filename(
        file.name.as_deref().or(file.title.as_deref()),
        Some(&file.id),
    );
    let reject = |reason, detail| {
        AttachmentValidationResult::Rejected(RejectedAttachment {
            id: file.id.clone(),
            filename: filename.clone(),
            reason,
            detail,
        })
    };
    let url = file
        .url_private_download
        .as_deref()
        .or(file.url_private.as_deref())
        .unwrap_or_default();
    if !is_allowed_slack_download_url(url) {
        return reject(
            "disallowed_url",
            "Attachment URL is not an allowed HTTPS Slack file host".into(),
        );
    }
    let Some((size, number)) = file
        .size
        .as_ref()
        .and_then(|n| n.as_f64().map(|s| (s, n)))
        .filter(|(s, _)| s.is_finite() && *s >= 0.0)
    else {
        return reject(
            "invalid_size",
            "Attachment size is missing or invalid".into(),
        );
    };
    let max = policy
        .max_bytes_per_file
        .unwrap_or(DEFAULT_MAX_ATTACHMENT_BYTES);
    if size > max as f64 {
        return reject(
            "size_exceeded",
            format!("Attachment size {size} exceeds per-file limit {max}"),
        );
    }
    let mime = js_trim(
        file.mimetype
            .as_deref()
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default(),
    )
    .to_lowercase();
    let ext = extension(&filename);
    let filetype = js_trim(file.filetype.as_deref().unwrap_or_default()).to_lowercase();
    let filetype = filetype.trim_start_matches('.');
    let filetype_ext = if filetype.is_empty() {
        String::new()
    } else {
        format!(".{filetype}")
    };
    if BLOCKED_MIME_TYPES.contains(&mime.as_str())
        || BLOCKED_EXTENSIONS.contains(&ext.as_str())
        || BLOCKED_EXTENSIONS.contains(&filetype_ext.as_str())
    {
        return reject(
            "blocked_type",
            format!(
                "Blocked attachment type (mime={}, ext={})",
                if mime.is_empty() { "unknown" } else { &mime },
                if !ext.is_empty() {
                    &ext
                } else if !filetype_ext.is_empty() {
                    &filetype_ext
                } else {
                    "none"
                }
            ),
        );
    }
    let allowed = ALLOWED_MIME_TYPES.contains(&mime.as_str())
        || policy.extra_allowed_mime_types.contains(&mime);
    let fallback = (mime.is_empty() || mime == "application/octet-stream")
        && (SAFE_TEXT_FALLBACK_EXTENSIONS.contains(&ext.as_str())
            || SAFE_TEXT_FALLBACK_EXTENSIONS.contains(&filetype_ext.as_str()));
    if !allowed && !fallback {
        return reject(
            "disallowed_mime",
            format!(
                "MIME type \"{}\" is not allowed",
                if mime.is_empty() { "unknown" } else { &mime }
            ),
        );
    }
    let title = file
        .title
        .as_deref()
        .filter(|s| !js_trim(s).is_empty())
        .map(|s| sanitize_slack_filename(Some(s), Some(&file.id)));
    AttachmentValidationResult::Accepted(SanitizedAttachment {
        id: file.id.clone(),
        filename,
        mime_type: if allowed { mime } else { "text/plain".into() },
        size_bytes: number.clone(),
        download_url: url.into(),
        title,
    })
}
/// Mirrors `filterSlackAttachments` in `attachments.ts`.
pub fn filter_slack_attachments(
    files: &[SlackFileObject],
    policy: &AttachmentPolicy,
) -> AttachmentFilterResult {
    let mut result = AttachmentFilterResult {
        accepted: vec![],
        rejected: vec![],
        total_accepted_bytes: 0.0,
    };
    let max_count = policy
        .max_attachments_per_message
        .unwrap_or(DEFAULT_MAX_ATTACHMENTS_PER_MESSAGE);
    let max_total = policy
        .max_total_bytes
        .unwrap_or(DEFAULT_MAX_TOTAL_ATTACHMENT_BYTES);
    for file in files {
        if result.accepted.len() >= max_count {
            result.rejected.push(RejectedAttachment {
                id: file.id.clone(),
                filename: sanitize_slack_filename(
                    file.name.as_deref().or(file.title.as_deref()),
                    Some(&file.id),
                ),
                reason: "count_exceeded",
                detail: format!("Exceeds maximum {max_count} attachments per message"),
            });
            continue;
        }
        match validate_slack_attachment(file, policy) {
            AttachmentValidationResult::Rejected(rejected) => result.rejected.push(rejected),
            AttachmentValidationResult::Accepted(accepted) => {
                let size = accepted.size_bytes.as_f64().unwrap_or_default();
                if result.total_accepted_bytes + size > max_total as f64 {
                    result.rejected.push(RejectedAttachment {
                        id: file.id.clone(),
                        filename: accepted.filename,
                        reason: "total_size_exceeded",
                        detail: format!(
                            "Cumulative attachment size exceeds batch limit {max_total}"
                        ),
                    });
                } else {
                    result.total_accepted_bytes += size;
                    result.accepted.push(accepted);
                }
            }
        }
    }
    result
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
