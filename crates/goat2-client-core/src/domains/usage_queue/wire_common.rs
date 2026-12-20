//! Shared closed-schema wire validation helpers and output types for `usage_queue`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{USAGE_QUEUE_SCHEMA_VERSION, UsageQueueError};

/// Maximum UTF-16 code units allowed for `client_frame_id` / entity IDs (`goat2-contracts`).
pub const MAX_CLIENT_FRAME_ID_UTF16: usize = 256;
/// Maximum safe JS integer (`2^53 - 1`), matching `goat2_contracts::serde_util::safe_u64`.
pub const MAX_SAFE_JS_INT: i64 = 9_007_199_254_740_991;
/// Maximum UTF-16 code units allowed for workspace relative paths.
pub const MAX_WORKSPACE_FILE_PATH_UTF16: usize = 4096;
/// Maximum UTF-8 bytes allowed for `workspace_write_file` contents.
pub const MAX_WORKSPACE_FILE_CONTENTS_BYTES: usize = 1024 * 1024;
/// Maximum UTF-8 bytes allowed for `workspace_write_file.expected_version`.
pub const MAX_WORKSPACE_FILE_VERSION_BYTES: usize = 128;
/// Maximum UTF-16 code units allowed for `browse_directory` paths (`BROWSE_PATH_MAX_UTF16`).
pub const MAX_BROWSE_PATH_UTF16: usize = 512;
/// Maximum number of targets in `stop_agents`.
pub const MAX_STOP_AGENTS_TARGETS: usize = 256;
/// Maximum number of paths in `vcs_patch`.
pub const MAX_VCS_PATCH_PATHS: usize = 2000;
/// Maximum limit for `workspace_search_contents`.
pub const MAX_SEARCH_CONTENTS_LIMIT: i64 = 500;

/// Built wire frame paired with its schema version and wire discriminant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireFrameOutput {
    pub schema_version: i32,
    pub frame_type: String,
    pub frame_json: String,
}

/// Canonical closed `MachineRef` matching `goat2_contracts::MachineRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireMachineRef {
    pub node_id: String,
    pub name: String,
}

impl WireMachineRef {
    pub fn validated(self, field: &str) -> Result<Self, UsageQueueError> {
        let node_id = self.node_id.trim().to_owned();
        if node_id.is_empty() || node_id.encode_utf16().count() > MAX_CLIENT_FRAME_ID_UTF16 {
            return Err(UsageQueueError::invalid_input(
                format!("{field}.nodeId"),
                "must be 1..=256 UTF-16 units",
            ));
        }
        let mut chars = node_id.chars();
        let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
        let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !first_ok || !rest_ok {
            return Err(UsageQueueError::invalid_input(
                format!("{field}.nodeId"),
                "must match ^[A-Za-z0-9][A-Za-z0-9._-]*$",
            ));
        }

        let name = self.name.trim_matches(is_ecmascript_whitespace).to_owned();
        if name.is_empty()
            || name.encode_utf16().count() > MAX_CLIENT_FRAME_ID_UTF16
            || name.chars().any(char::is_control)
            || name.contains(['\u{2028}', '\u{2029}'])
        {
            return Err(UsageQueueError::invalid_input(
                format!("{field}.name"),
                "must be non-empty display name without control or line separator characters",
            ));
        }
        Ok(Self { node_id, name })
    }
}

pub fn is_ecmascript_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{FEFF}'
            | '\u{000A}'
            | '\u{000D}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

pub fn validate_frame_id(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    if raw.is_empty() || raw.encode_utf16().count() > MAX_CLIENT_FRAME_ID_UTF16 {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be 1..=256 UTF-16 units",
        ));
    }
    Ok(raw.to_owned())
}

pub fn validate_optional_frame_id(
    raw: Option<String>,
    field: &str,
) -> Result<Option<String>, UsageQueueError> {
    raw.map(|v| validate_frame_id(&v, field)).transpose()
}

pub fn validate_optional_machine(
    machine: Option<WireMachineRef>,
) -> Result<Option<WireMachineRef>, UsageQueueError> {
    machine.map(|m| m.validated("machine")).transpose()
}

pub fn validate_project_text(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    if units == 0 || units > MAX_WORKSPACE_FILE_PATH_UTF16 || trimmed.contains('\0') {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be non-empty text (<= 4096 UTF-16 units, no NUL)",
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(UsageQueueError::invalid_input(
            field,
            "must not contain control characters",
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn validate_trimmed_bounded(
    raw: &str,
    field: &str,
    min_utf16: usize,
    max_utf16: usize,
    allow_newlines: bool,
) -> Result<String, UsageQueueError> {
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    if units < min_utf16 || units > max_utf16 || trimmed.contains('\0') {
        return Err(UsageQueueError::invalid_input(
            field,
            format!("must be {min_utf16}..={max_utf16} UTF-16 units without NUL"),
        ));
    }
    if !allow_newlines && trimmed.chars().any(char::is_control) {
        return Err(UsageQueueError::invalid_input(
            field,
            "must not contain control characters",
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn validate_browse_path(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    let trimmed = raw.trim_matches(is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    if units == 0 || units > MAX_BROWSE_PATH_UTF16 || trimmed.contains('\0') {
        return Err(UsageQueueError::invalid_input(
            field,
            format!("must be 1..={MAX_BROWSE_PATH_UTF16} UTF-16 units without NUL"),
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn validate_trimmed_non_empty_exact(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    let units = raw.encode_utf16().count();
    if raw.is_empty()
        || raw.trim() != raw
        || units > MAX_WORKSPACE_FILE_PATH_UTF16
        || raw.contains('\0')
    {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be non-empty without leading/trailing whitespace or NUL",
        ));
    }
    Ok(raw.to_owned())
}

pub fn validate_workspace_relative_path(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    let units = raw.encode_utf16().count();
    if units == 0 || units > MAX_WORKSPACE_FILE_PATH_UTF16 || raw.contains('\0') {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be 1..=4096 UTF-16 units without NUL",
        ));
    }
    Ok(raw.to_owned())
}

pub fn validate_absolute_worktree_path(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be a non-empty absolute path without NUL",
        ));
    }
    let bytes = raw.as_bytes();
    let is_unix = bytes.first() == Some(&b'/');
    let is_unc = bytes.len() >= 2 && bytes[0] == b'\\' && bytes[1] == b'\\';
    let is_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\');
    if !(is_unix || is_unc || is_drive) {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be an absolute path (leading /, drive letter, or UNC prefix)",
        ));
    }
    Ok(raw.to_owned())
}

pub fn validate_lowercase_sha256(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(UsageQueueError::invalid_input(
            field,
            "must be a 64-character lowercase hexadecimal SHA-256 digest",
        ));
    }
    Ok(raw.to_owned())
}

pub fn validate_safe_nonneg_i64(raw: i64, field: &str) -> Result<u64, UsageQueueError> {
    if !(0..=MAX_SAFE_JS_INT).contains(&raw) {
        return Err(UsageQueueError::invalid_input(
            field,
            format!("must be in 0..={MAX_SAFE_JS_INT}"),
        ));
    }
    u64::try_from(raw).map_err(|_| UsageQueueError::invalid_input(field, "must be non-negative"))
}

pub fn validate_u32_from_i64(raw: i64, field: &str, min: i64) -> Result<u32, UsageQueueError> {
    let max = i64::from(u32::MAX);
    if raw < min || raw > max {
        return Err(UsageQueueError::invalid_input(
            field,
            format!("must be in {min}..={max}"),
        ));
    }
    u32::try_from(raw)
        .map_err(|_| UsageQueueError::invalid_input(field, format!("must be in {min}..={max}")))
}

pub fn parse_closed_params<T: for<'de> Deserialize<'de>>(
    params_json: &str,
) -> Result<T, UsageQueueError> {
    serde_json::from_str::<T>(params_json)
        .map_err(|err| UsageQueueError::invalid_json(err.to_string()))
}

pub fn build_frame_output(
    frame_type: &str,
    frame_value: &Value,
) -> Result<WireFrameOutput, UsageQueueError> {
    let frame_json = serde_json::to_string(frame_value)
        .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?;
    Ok(WireFrameOutput {
        schema_version: USAGE_QUEUE_SCHEMA_VERSION,
        frame_type: frame_type.to_owned(),
        frame_json,
    })
}

/// Deserializer helper matching `goat2_contracts::serde_util::present_nonnull`: rejects explicit
/// `null` on optional non-nullable fields while allowing omission via `#[serde(default)]`.
pub fn deserialize_present_nonnull<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Deserializer helper that distinguishes omitted field (`None`), explicit `null` (`Some(None)`),
/// and explicit string value (`Some(Some(s))`) for `change_thread_workspace`.
pub fn deserialize_present_nullable_string<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}
