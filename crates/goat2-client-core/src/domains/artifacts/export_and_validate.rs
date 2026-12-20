//! Closed-schema artifact frame validator, UTF-8-safe text pager, and multi-format
//! export filename/MIME resolver (`html`, `markdown`, `svg`, `mermaid`, `chart_json`, `code`).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::routing::parse_remote_thread_id;

use super::projection::{artifact_language, viewer_for};
use super::types::{
    ARTIFACT_ENVELOPE_SCHEMA_VERSION, ARTIFACT_LIST_PAGE_LIMIT, ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN,
    ARTIFACT_MAX_FRAME_ID_LEN, ARTIFACT_MAX_TEXT_BYTES, ARTIFACT_MAX_TITLE_CHARS,
    ARTIFACT_READ_DEFAULT_BYTES, ARTIFACT_READ_MAX_BYTES, ArtifactExportDescriptor,
    ArtifactStoreError, ArtifactWireFrame,
};

pub(super) const KNOWN_ARTIFACT_KINDS: &[&str] =
    &["html", "markdown", "svg", "mermaid", "chart_json", "code"];
const WINDOWS_RESERVED_BASENAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Output of UTF-8-safe local text paging (`slice_artifact_text_page`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactTextPage {
    pub text: String,
    pub start_line: i32,
    pub start_byte: i32,
    pub end_line: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_start_line: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_start_byte: Option<i32>,
    pub truncated: bool,
    pub total_lines: i32,
    pub total_bytes: i64,
}

/// Validates a durable artifact id (`art_<32 lowercase hex>`, matching `goat2-contracts::ArtifactId`).
pub fn validate_artifact_id(raw: &str) -> Result<&str, ArtifactStoreError> {
    let valid = raw.strip_prefix("art_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    });
    if valid {
        Ok(raw)
    } else {
        Err(ArtifactStoreError::InvalidInput {
            field: "artifactId",
            reason: "must be `art_` followed by 32 lowercase hex digits".to_owned(),
        })
    }
}

/// Validates and trims an artifact title (1..=200 Unicode scalar values, zero C0/C1 control chars).
pub fn validate_artifact_title(raw: &str) -> Result<String, ArtifactStoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ArtifactStoreError::InvalidInput {
            field: "title",
            reason: "cannot be empty".to_owned(),
        });
    }
    if trimmed.chars().count() > ARTIFACT_MAX_TITLE_CHARS {
        return Err(ArtifactStoreError::InvalidInput {
            field: "title",
            reason: format!("exceeds {ARTIFACT_MAX_TITLE_CHARS} characters"),
        });
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, '\u{0000}'..='\u{001F}' | '\u{007F}'..='\u{009F}'))
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "title",
            reason: "must not contain control characters".to_owned(),
        });
    }
    Ok(trimmed.to_owned())
}

/// Validates a `clientRequestId` (`1..=128` chars of `[A-Za-z0-9._:-]`).
pub fn validate_client_request_id(raw: &str) -> Result<&str, ArtifactStoreError> {
    if raw.is_empty() || raw.len() > ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN {
        return Err(ArtifactStoreError::InvalidInput {
            field: "clientRequestId",
            reason: format!(
                "must be 1 to {ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN} characters of A-Z a-z 0-9 . _ : -"
            ),
        });
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "clientRequestId",
            reason: "contains disallowed characters (allowed: A-Z a-z 0-9 . _ : -)".to_owned(),
        });
    }
    Ok(raw)
}

pub(super) fn validate_frame_id<'a>(
    field: &'static str,
    raw: &'a str,
) -> Result<&'a str, ArtifactStoreError> {
    if raw.is_empty() || raw.len() > ARTIFACT_MAX_FRAME_ID_LEN {
        return Err(ArtifactStoreError::InvalidInput {
            field,
            reason: format!("must be 1 to {ARTIFACT_MAX_FRAME_ID_LEN} bytes"),
        });
    }
    if raw.trim().is_empty() || raw.chars().any(char::is_control) {
        return Err(ArtifactStoreError::InvalidInput {
            field,
            reason: "must not be blank or contain control characters".to_owned(),
        });
    }
    Ok(raw)
}

pub(super) fn validate_kind(raw: &str) -> Result<&str, ArtifactStoreError> {
    if KNOWN_ARTIFACT_KINDS.contains(&raw) {
        Ok(raw)
    } else {
        Err(ArtifactStoreError::InvalidInput {
            field: "kind",
            reason: format!(
                "unsupported artifact kind `{raw}` (expected one of: {})",
                KNOWN_ARTIFACT_KINDS.join(", ")
            ),
        })
    }
}

pub(super) fn validate_positive_version(
    field: &'static str,
    v: i32,
) -> Result<i32, ArtifactStoreError> {
    if v >= 1 {
        Ok(v)
    } else {
        Err(ArtifactStoreError::InvalidInput {
            field,
            reason: "must be >= 1".to_owned(),
        })
    }
}

pub(super) fn validate_thread_id(raw: &str) -> Result<&str, ArtifactStoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || raw.chars().any(char::is_control) {
        return Err(ArtifactStoreError::InvalidInput {
            field: "threadId",
            reason: "must be a non-empty thread id without control characters".to_owned(),
        });
    }
    if parse_remote_thread_id(trimmed).is_some() {
        return Err(ArtifactStoreError::ContractViolation {
            code: "unparsed_remote_thread_id".to_owned(),
            reason: "wire threadId must not carry `goat2-remote:` prefix".to_owned(),
        });
    }
    Ok(trimmed)
}

pub(super) fn validate_promote_path(raw: &str) -> Result<&str, ArtifactStoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || raw.contains('\0') || raw.contains('\n') || raw.contains('\r') {
        return Err(ArtifactStoreError::InvalidInput {
            field: "path",
            reason: "must be a non-empty path without NUL or newline characters".to_owned(),
        });
    }
    if trimmed.split(['/', '\\']).any(|segment| segment == "..") {
        return Err(ArtifactStoreError::InvalidInput {
            field: "path",
            reason: "must not contain `..` path traversal segments".to_owned(),
        });
    }
    Ok(trimmed)
}

pub(super) fn validate_text_size(text: &str) -> Result<(), ArtifactStoreError> {
    if text.len() > ARTIFACT_MAX_TEXT_BYTES {
        return Err(ArtifactStoreError::CapacityExceeded {
            bytes: text.len() as i64,
            max: ARTIFACT_MAX_TEXT_BYTES as i64,
        });
    }
    Ok(())
}

fn req_str<'a>(
    obj: &'a Map<String, Value>,
    field: &'static str,
) -> Result<&'a str, ArtifactStoreError> {
    obj.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| ArtifactStoreError::InvalidInput {
            field,
            reason: format!("missing or non-string `{field}`"),
        })
}

fn opt_str<'a>(
    obj: &'a Map<String, Value>,
    field: &'static str,
) -> Result<Option<&'a str>, ArtifactStoreError> {
    match obj.get(field) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(Some)
            .ok_or_else(|| ArtifactStoreError::InvalidInput {
                field,
                reason: format!("`{field}` must be a string"),
            }),
    }
}

fn req_bool(obj: &Map<String, Value>, field: &'static str) -> Result<bool, ArtifactStoreError> {
    obj.get(field)
        .and_then(Value::as_bool)
        .ok_or_else(|| ArtifactStoreError::InvalidInput {
            field,
            reason: format!("missing or non-boolean `{field}`"),
        })
}

fn parse_pos_i32(val: &Value, field: &'static str) -> Result<i32, ArtifactStoreError> {
    let raw = val
        .as_i64()
        .ok_or_else(|| ArtifactStoreError::InvalidInput {
            field,
            reason: format!("`{field}` must be a positive integer"),
        })?;
    let v = i32::try_from(raw).map_err(|_| ArtifactStoreError::InvalidInput {
        field,
        reason: format!("`{field}` out of i32 range"),
    })?;
    validate_positive_version(field, v)
}

fn req_pos_i32(obj: &Map<String, Value>, field: &'static str) -> Result<i32, ArtifactStoreError> {
    let val = obj
        .get(field)
        .ok_or_else(|| ArtifactStoreError::InvalidInput {
            field,
            reason: format!("missing `{field}`"),
        })?;
    parse_pos_i32(val, field)
}

fn opt_pos_i32(
    obj: &Map<String, Value>,
    field: &'static str,
) -> Result<Option<i32>, ArtifactStoreError> {
    obj.get(field).map(|v| parse_pos_i32(v, field)).transpose()
}

fn validate_optional_machine(obj: &Map<String, Value>) -> Result<(), ArtifactStoreError> {
    let Some(val) = obj.get("machine") else {
        return Ok(());
    };
    let m = val
        .as_object()
        .ok_or_else(|| ArtifactStoreError::ContractViolation {
            code: "invalid_machine_ref".to_owned(),
            reason: "`machine` must be a closed `{ nodeId, name }` object".to_owned(),
        })?;
    for key in m.keys() {
        if !matches!(key.as_str(), "nodeId" | "name") {
            return Err(ArtifactStoreError::ContractViolation {
                code: "closed_frame_unknown_field".to_owned(),
                reason: format!("`machine` rejects unknown field `{key}`"),
            });
        }
    }
    validate_frame_id("nodeId", req_str(m, "nodeId")?)?;
    validate_frame_id("name", req_str(m, "name")?)?;
    Ok(())
}

/// Validates a serialized closed-schema artifact WebSocket `ClientFrame` JSON string.
///
/// Rejects unknown keys, `null` optional fields (`present_nonnull`), missing required fields,
/// wrong JSON types, invalid ids/versions/limits, and (when `phone_only == true`) `"machine"`
/// pivots and `LocalUiOnly` methods.
pub fn validate_artifact_wire_frame(
    frame_json: &str,
    phone_only: bool,
) -> Result<ArtifactWireFrame, ArtifactStoreError> {
    let value: Value =
        serde_json::from_str(frame_json).map_err(|e| ArtifactStoreError::ContractViolation {
            code: "invalid_json".to_owned(),
            reason: e.to_string(),
        })?;
    let obj = value
        .as_object()
        .ok_or_else(|| ArtifactStoreError::ContractViolation {
            code: "invalid_frame".to_owned(),
            reason: "frame must be a JSON object".to_owned(),
        })?;
    let frame_type = obj.get("type").and_then(Value::as_str).ok_or_else(|| {
        ArtifactStoreError::ContractViolation {
            code: "missing_type".to_owned(),
            reason: "missing string `type`".to_owned(),
        }
    })?;

    if phone_only && obj.contains_key("machine") {
        return Err(ArtifactStoreError::ContractViolation {
            code: "local_ui_only".to_owned(),
            reason: "phone artifact frames are strictly 1-hop and must not include `machine`"
                .to_owned(),
        });
    }

    let allowed_keys: &[&str] = match frame_type {
        "subscribe_artifacts" => &["type", "subId", "machine"],
        "artifact_list" => &[
            "type",
            "reqId",
            "clientRequestId",
            "projectId",
            "threadId",
            "kind",
            "limit",
            "cursor",
            "machine",
        ],
        "artifact_get" => &["type", "reqId", "clientRequestId", "artifactId", "machine"],
        "artifact_read_text" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "machine",
        ],
        "artifact_create" => &[
            "type",
            "reqId",
            "clientRequestId",
            "title",
            "kind",
            "text",
            "projectId",
            "threadId",
            "machine",
        ],
        "artifact_promote" => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "path",
            "title",
            "kind",
            "machine",
        ],
        "artifact_set_pinned" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "pinned",
            "machine",
        ],
        "artifact_set_starred" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "starred",
            "machine",
        ],
        "artifact_rename" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "title",
            "machine",
        ],
        "artifact_restore" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "expectedVersion",
            "machine",
        ],
        "artifact_update" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "expectedVersion",
            "text",
            "machine",
        ],
        "artifact_delete" => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "expectedVersion",
            "machine",
        ],
        other => {
            return Err(ArtifactStoreError::ContractViolation {
                code: "unsupported_artifact_frame".to_owned(),
                reason: format!("unknown or non-artifact frame type `{other}`"),
            });
        }
    };

    for (key, val) in obj {
        if !allowed_keys.contains(&key.as_str()) {
            return Err(ArtifactStoreError::ContractViolation {
                code: "closed_frame_unknown_field".to_owned(),
                reason: format!("`{frame_type}` rejects unknown field `{key}`"),
            });
        }
        if val.is_null() {
            return Err(ArtifactStoreError::ContractViolation {
                code: "null_field_rejected".to_owned(),
                reason: format!("`{frame_type}.{key}` must be omitted instead of null"),
            });
        }
    }

    let (phone_allowed, required_scope) = match frame_type {
        "subscribe_artifacts" | "artifact_list" | "artifact_get" | "artifact_read_text" => {
            (!obj.contains_key("machine"), Some("orchestration:read"))
        }
        "artifact_set_pinned"
        | "artifact_set_starred"
        | "artifact_rename"
        | "artifact_restore"
        | "artifact_update"
        | "artifact_delete" => (!obj.contains_key("machine"), Some("orchestration:operate")),
        "artifact_create" | "artifact_promote" => (false, Some("local_ui_only")),
        _ => (false, None),
    };

    if phone_only && !phone_allowed {
        return Err(ArtifactStoreError::ContractViolation {
            code: "local_ui_only".to_owned(),
            reason: format!("`{frame_type}` is LocalUiOnly on paired phones"),
        });
    }

    validate_optional_machine(obj)?;

    let client_request_id = if frame_type == "subscribe_artifacts" {
        validate_frame_id("subId", req_str(obj, "subId")?)?.to_owned()
    } else {
        validate_frame_id("reqId", req_str(obj, "reqId")?)?;
        validate_client_request_id(req_str(obj, "clientRequestId")?)?.to_owned()
    };

    match frame_type {
        "subscribe_artifacts" => {}
        "artifact_list" => {
            if let Some(pid) = opt_str(obj, "projectId")? {
                validate_frame_id("projectId", pid)?;
            }
            if let Some(tid) = opt_str(obj, "threadId")? {
                validate_thread_id(tid)?;
            }
            if let Some(kind) = opt_str(obj, "kind")? {
                validate_kind(kind)?;
            }
            if let Some(limit) = opt_pos_i32(obj, "limit")?
                && limit > ARTIFACT_LIST_PAGE_LIMIT
            {
                return Err(ArtifactStoreError::InvalidInput {
                    field: "limit",
                    reason: format!("must be between 1 and {ARTIFACT_LIST_PAGE_LIMIT}"),
                });
            }
            if let Some(cursor) = opt_str(obj, "cursor")? {
                validate_frame_id("cursor", cursor)?;
            }
        }
        "artifact_get" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
        }
        "artifact_read_text" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            opt_pos_i32(obj, "version")?;
        }
        "artifact_create" => {
            validate_artifact_title(req_str(obj, "title")?)?;
            validate_kind(req_str(obj, "kind")?)?;
            validate_text_size(req_str(obj, "text")?)?;
            if let Some(pid) = opt_str(obj, "projectId")? {
                validate_frame_id("projectId", pid)?;
            }
            if let Some(tid) = opt_str(obj, "threadId")? {
                validate_thread_id(tid)?;
            }
        }
        "artifact_promote" => {
            validate_thread_id(req_str(obj, "threadId")?)?;
            validate_promote_path(req_str(obj, "path")?)?;
            if let Some(title) = opt_str(obj, "title")? {
                validate_artifact_title(title)?;
            }
            if let Some(kind) = opt_str(obj, "kind")? {
                validate_kind(kind)?;
            }
        }
        "artifact_set_pinned" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            req_pos_i32(obj, "version")?;
            req_bool(obj, "pinned")?;
        }
        "artifact_set_starred" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            req_bool(obj, "starred")?;
        }
        "artifact_rename" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            validate_artifact_title(req_str(obj, "title")?)?;
        }
        "artifact_restore" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            req_pos_i32(obj, "version")?;
            req_pos_i32(obj, "expectedVersion")?;
        }
        "artifact_update" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            req_pos_i32(obj, "expectedVersion")?;
            validate_text_size(req_str(obj, "text")?)?;
        }
        "artifact_delete" => {
            validate_artifact_id(req_str(obj, "artifactId")?)?;
            req_pos_i32(obj, "expectedVersion")?;
        }
        _ => {}
    }

    Ok(ArtifactWireFrame {
        schema_version: ARTIFACT_ENVELOPE_SCHEMA_VERSION,
        method: frame_type.to_owned(),
        client_request_id,
        payload_json: frame_json.to_owned(),
        phone_allowed,
        required_scope: required_scope.map(str::to_owned),
    })
}

/// UTF-8-char-boundary-safe local text pager matching `artifact.read` (`startLine`/`startByte`/`endLine`/`maxBytes`).
pub fn slice_artifact_text_page(
    text: &str,
    start_line: Option<i32>,
    start_byte: Option<i32>,
    end_line: Option<i32>,
    max_bytes: Option<i32>,
) -> Result<ArtifactTextPage, ArtifactStoreError> {
    let start_line = start_line.unwrap_or(1);
    let start_byte = start_byte.unwrap_or(0);
    let max_bytes = max_bytes.unwrap_or(ARTIFACT_READ_DEFAULT_BYTES);
    if start_line < 1 {
        return Err(ArtifactStoreError::InvalidInput {
            field: "startLine",
            reason: "lines start at 1".to_owned(),
        });
    }
    if let Some(el) = end_line
        && (el < 1 || el < start_line)
    {
        return Err(ArtifactStoreError::InvalidInput {
            field: "endLine",
            reason: "endLine must be >= startLine and >= 1".to_owned(),
        });
    }
    if start_byte < 0 {
        return Err(ArtifactStoreError::InvalidInput {
            field: "startByte",
            reason: "must be >= 0".to_owned(),
        });
    }
    if !(1..=ARTIFACT_READ_MAX_BYTES).contains(&max_bytes) {
        return Err(ArtifactStoreError::InvalidInput {
            field: "maxBytes",
            reason: format!("must be between 1 and {ARTIFACT_READ_MAX_BYTES}"),
        });
    }

    let lines: Vec<&str> = text.split('\n').collect();
    let total_lines = i32::try_from(lines.len()).unwrap_or(i32::MAX);
    let total_bytes = text.len() as i64;
    let start_idx = (start_line - 1) as usize;
    if start_idx >= lines.len() {
        return Ok(ArtifactTextPage {
            text: String::new(),
            start_line,
            start_byte,
            end_line: start_line,
            next_start_line: None,
            next_start_byte: None,
            truncated: false,
            total_lines,
            total_bytes,
        });
    }

    let end_idx = end_line
        .map(|el| ((el - 1) as usize).min(lines.len().saturating_sub(1)))
        .unwrap_or_else(|| lines.len().saturating_sub(1));
    let budget = max_bytes as usize;
    let mut out = String::new();
    let mut last_line = start_line;
    let mut next_start_line = None;
    let mut next_start_byte = None;
    let mut truncated = false;

    for (offset, line) in lines[start_idx..=end_idx].iter().enumerate() {
        let cur_line_no = start_line.saturating_add(offset as i32);
        let safe_start = if offset == 0 {
            let mut off = (start_byte as usize).min(line.len());
            while off < line.len() && !line.is_char_boundary(off) {
                off += 1;
            }
            off
        } else {
            0
        };
        let line_slice = &line[safe_start..];
        let sep_len = usize::from(offset > 0);
        if out
            .len()
            .saturating_add(sep_len)
            .saturating_add(line_slice.len())
            <= budget
        {
            if sep_len == 1 {
                out.push('\n');
            }
            out.push_str(line_slice);
            last_line = cur_line_no;
            continue;
        }

        let avail = budget.saturating_sub(out.len().saturating_add(sep_len));
        let mut take = avail.min(line_slice.len());
        while take > 0 && !line_slice.is_char_boundary(take) {
            take -= 1;
        }
        // Guarantee forward progress when max_bytes is smaller than the first UTF-8 scalar.
        if offset == 0 && take == 0 && !line_slice.is_empty() {
            take = line_slice.chars().next().map_or(0, char::len_utf8);
        }

        if take > 0 {
            if sep_len == 1 {
                out.push('\n');
            }
            out.push_str(&line_slice[..take]);
            last_line = cur_line_no;
            let consumed_to = safe_start.saturating_add(take);
            if consumed_to < line.len() {
                next_start_line = Some(cur_line_no);
                next_start_byte = i32::try_from(consumed_to).ok();
                truncated = true;
            } else if cur_line_no < total_lines {
                next_start_line = Some(cur_line_no.saturating_add(1));
                next_start_byte = Some(0);
                truncated = true;
            }
            break;
        }

        next_start_line = Some(cur_line_no);
        next_start_byte = if offset == 0 {
            i32::try_from(safe_start).ok()
        } else {
            Some(0)
        };
        truncated = true;
        break;
    }

    if !truncated && next_start_line.is_none() && end_idx + 1 < lines.len() {
        next_start_line = Some((end_idx as i32) + 2);
        next_start_byte = Some(0);
    }

    Ok(ArtifactTextPage {
        text: out,
        start_line,
        start_byte,
        end_line: last_line,
        next_start_line,
        next_start_byte,
        truncated,
        total_lines,
        total_bytes,
    })
}

/// Resolves safe export filename, file extension, MIME type, source language, and viewer mode
/// across all durable artifact kinds (`html`, `markdown`, `svg`, `mermaid`, `chart_json`, `code`).
pub fn resolve_export_descriptor(title: &str, kind: &str) -> ArtifactExportDescriptor {
    let language = artifact_language(kind, title);
    let (extension, mime_type): (String, &'static str) = match kind {
        "html" => ("html".to_owned(), "text/html"),
        "markdown" => ("md".to_owned(), "text/markdown"),
        "svg" => ("svg".to_owned(), "image/svg+xml"),
        "mermaid" => ("mmd".to_owned(), "text/plain"),
        "chart_json" => ("json".to_owned(), "application/json"),
        "code" => {
            let ext = if language != "code" {
                language.clone()
            } else {
                "txt".to_owned()
            };
            (ext, "text/plain")
        }
        _ => ("txt".to_owned(), "text/plain"),
    };
    let stem = sanitize_export_stem(title);
    let suffix = format!(".{extension}");
    let filename = if stem.len() > suffix.len() && stem.to_ascii_lowercase().ends_with(&suffix) {
        stem
    } else {
        format!("{stem}{suffix}")
    };
    ArtifactExportDescriptor {
        filename,
        extension,
        mime_type: mime_type.to_owned(),
        language,
        viewer_mode: viewer_for(kind),
    }
}

fn sanitize_export_stem(title: &str) -> String {
    let mut raw = String::with_capacity(title.len().min(100));
    let mut prev_underscore = false;
    for ch in title.chars() {
        if ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            raw.push(ch);
            prev_underscore = false;
        } else if !prev_underscore {
            raw.push('_');
            prev_underscore = true;
        }
    }
    while raw.contains("..") {
        raw = raw.replace("..", "_");
    }
    let trimmed = raw.trim_matches(|c| c == '_' || c == '.');
    let mut capped: String = trimmed.chars().take(100).collect();
    while capped.ends_with('_') || capped.ends_with('.') {
        capped.pop();
    }
    if capped.is_empty() {
        return "artifact".to_owned();
    }
    let upper_base = capped
        .split('.')
        .next()
        .unwrap_or(&capped)
        .to_ascii_uppercase();
    if WINDOWS_RESERVED_BASENAMES.contains(&upper_base.as_str()) {
        return format!("artifact_{capped}");
    }
    capped
}
