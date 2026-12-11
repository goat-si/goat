//! The durable-artifact MCP paths (GOAT Artifacts P1-B, `docs/design/artifacts-p1b.md`): the path
//! list and typed arguments the router validates with and the host handlers decode. Lane AT's
//! `artifact.pull` / `artifact.push` are not here.

use goat2_contracts::ArtifactKind;
use serde::{Deserialize, Serialize};

pub use super::artifact_read::*;

pub const ARTIFACT_PATHS: &[&str] = &[
    "artifact.create",
    "artifact.update",
    "artifact.read",
    "artifact.list",
    "artifact.delete",
    "artifact.rename",
    "artifact.promote",
];

pub fn handles(path: &str) -> bool {
    ARTIFACT_PATHS.contains(&path)
}

/// Default and largest `artifact.read` `maxBytes`.
pub const ARTIFACT_READ_DEFAULT_BYTES: u32 = 8_192;
pub const ARTIFACT_READ_MAX_BYTES: u32 = 32_768;

/// `artifact.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactCreateArgs {
    pub title: String,
    pub kind: ArtifactKind,
    pub text: String,
    #[serde(default)]
    pub project_id: Option<String>,
    /// What the artifact may do when it runs (P1-C: `{storage: true}` for `window.goat.storage`).
    #[serde(default)]
    pub capabilities: Option<goat2_contracts::ArtifactCapabilities>,
    pub client_request_id: String,
}

/// `artifact.update`: `text` replaces the whole text; `oldText` + `newText` replace the one exact
/// occurrence of `oldText`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactUpdateArgs {
    pub artifact_id: String,
    pub expected_version: u32,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub old_text: Option<String>,
    #[serde(default)]
    pub new_text: Option<String>,
    pub client_request_id: String,
}

/// `artifact.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactReadArgs {
    pub artifact_id: String,
    #[serde(default)]
    pub version: Option<u32>,
    #[serde(default)]
    pub start_line: Option<u32>,
    /// Byte offset inside `startLine` that continues a line an earlier page cut
    /// (`range.nextStartByte`); default 0.
    #[serde(default)]
    pub start_byte: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

/// `artifact.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactListArgs {
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub kind: Option<ArtifactKind>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// `artifact.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactDeleteArgs {
    pub artifact_id: String,
    pub expected_version: u32,
    pub client_request_id: String,
}

/// `artifact.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactRenameArgs {
    pub artifact_id: String,
    pub title: String,
    pub client_request_id: String,
}

/// `artifact.promote`: one UTF-8 text file of the calling thread becomes an `imported` artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPromoteArgs {
    pub path: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<ArtifactKind>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub client_request_id: String,
}

/// Checks that need no store: shapes the JSON schema cannot say. `Err` is a value-free message.
pub fn validate(path: &str, args: &serde_json::Value) -> Option<Result<(), String>> {
    fn decode<T: serde::de::DeserializeOwned>(args: &serde_json::Value) -> Result<T, String> {
        serde_json::from_value(args.clone()).map_err(|e| e.to_string())
    }
    let key_ok = |key: &str| {
        !key.is_empty()
            && key.len() <= goat2_contracts::ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    };
    const KEY: &str = "clientRequestId must be 1 to 128 characters of A-Z a-z 0-9 . _ : -";
    let checked = match path {
        "artifact.create" => decode::<ArtifactCreateArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            Ok(())
        }),
        "artifact.update" => decode::<ArtifactUpdateArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            match (&a.text, &a.old_text, &a.new_text) {
                (Some(_), None, None) | (None, Some(_), Some(_)) => Ok(()),
                _ => Err("pass either text, or oldText and newText".into()),
            }
        }),
        "artifact.read" => decode::<ArtifactReadArgs>(args).and_then(|a| {
            if a.max_bytes
                .is_some_and(|n| n == 0 || n > ARTIFACT_READ_MAX_BYTES)
            {
                return Err(format!(
                    "maxBytes must be between 1 and {ARTIFACT_READ_MAX_BYTES}"
                ));
            }
            if a.start_line == Some(0)
                || a.end_line == Some(0)
                || matches!((a.start_line, a.end_line), (Some(s), Some(e)) if e < s)
            {
                return Err("lines start at 1 and endLine is not before startLine".into());
            }
            Ok(())
        }),
        "artifact.list" => decode::<ArtifactListArgs>(args).map(|_| ()),
        "artifact.delete" => decode::<ArtifactDeleteArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            Ok(())
        }),
        "artifact.rename" => decode::<ArtifactRenameArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            Ok(())
        }),
        "artifact.promote" => decode::<ArtifactPromoteArgs>(args).and_then(|a| {
            if !key_ok(&a.client_request_id) {
                return Err(KEY.into());
            }
            Ok(())
        }),
        _ => return None,
    };
    Some(checked)
}
