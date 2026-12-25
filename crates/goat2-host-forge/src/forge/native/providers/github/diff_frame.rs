//! Helper diff frame pagination. The native budget reserves envelope space for helper extras.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::super::transport::Ctx;
use crate::forge::ForgeError;

const PREFIX: &str = "goat2-diff-v1:";
// Native has no helper envelope; reserve 512 bytes for pauses, quota and snapshotRevision.
const LIMIT: usize = 1_048_576 - 512;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resume {
    scope: String,
    pub(super) source: Option<String>,
    offset: usize,
    page: String,
}

fn digest(value: &impl Serialize) -> Result<String, ForgeError> {
    let bytes = serde_json::to_vec(value).map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn scope(cx: &Ctx, params: &Value) -> Result<String, ForgeError> {
    let credential = cx.credential_snapshot();
    let revision = params
        .get("revision")
        .filter(|v| v.is_object())
        .map(|v| json!([v["baseSha"], v["headSha"]]));
    digest(&json!([
        params["cwd"],
        params["host"],
        params["repository"],
        params["number"],
        params["commit"],
        params["path"],
        revision,
        [
            credential["provider"],
            credential["origin"],
            credential["account"],
            credential["sourceFingerprint"],
            credential["credentialId"],
            credential["generation"],
            credential["secretKind"],
            null
        ]
    ]))
}

pub(super) fn resume(cx: &Ctx, params: &Value) -> Result<Option<Resume>, ForgeError> {
    let Some(encoded) = params
        .get("cursor")
        .and_then(Value::as_str)
        .and_then(|v| v.strip_prefix(PREFIX))
    else {
        return Ok(None);
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| ForgeError::Transport)?;
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| ForgeError::Transport)?;
    if raw.as_object().is_none_or(|object| {
        object.len() != 4
            || !["scope", "source", "offset", "page"]
                .iter()
                .all(|key| object.contains_key(*key))
    }) {
        return Err(ForgeError::Transport);
    }
    let value: Resume = serde_json::from_slice(&bytes).map_err(|_| ForgeError::Transport)?;
    if value.scope != scope(cx, params)?
        || value.offset == 0
        || value.offset as u64 > 9_007_199_254_740_991
        || value.page.len() != 64
        || !value
            .page
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(ForgeError::Transport);
    }
    Ok(Some(value))
}

// Preserve the insertion order used by the helper when hashing a provider page.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Page<'a> {
    patch: &'a Value,
    truncated: &'a Value,
    next_cursor: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<Revision<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "withheldFilesReadable")]
    pinned_withheld: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    omitted_file_stats: Option<Vec<Stat<'a>>>,
    #[serde(
        rename = "withheldFilesReadable",
        skip_serializing_if = "Option::is_none"
    )]
    commit_withheld: Option<&'a Value>,
}
#[derive(Serialize)]
struct Stat<'a> {
    path: &'a Value,
    additions: &'a Value,
    deletions: &'a Value,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Revision<'a> {
    base_sha: &'a Value,
    head_sha: &'a Value,
}
fn page(value: &Value) -> Result<Page<'_>, ForgeError> {
    let stats = value
        .get("omittedFileStats")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|v| Stat {
                    path: &v["path"],
                    additions: &v["additions"],
                    deletions: &v["deletions"],
                })
                .collect()
        });
    let revision = value.get("revision").map(|v| Revision {
        base_sha: &v["baseSha"],
        head_sha: &v["headSha"],
    });
    Ok(Page {
        patch: value.get("patch").ok_or(ForgeError::Transport)?,
        truncated: value.get("truncated").ok_or(ForgeError::Transport)?,
        next_cursor: value.get("nextCursor").ok_or(ForgeError::Transport)?,
        pinned_withheld: value
            .get("revision")
            .and_then(|_| value.get("withheldFilesReadable")),
        omitted_file_stats: stats,
        commit_withheld: value
            .get("revision")
            .is_none()
            .then(|| value.get("withheldFilesReadable"))
            .flatten(),
        revision,
    })
}

pub(super) fn fits(value: &Value) -> Result<bool, ForgeError> {
    Ok(serde_json::to_vec(&json!({"id":100,"result":value}))
        .map_err(|_| ForgeError::Transport)?
        .len()
        <= LIMIT)
}

pub(super) fn frame(cx: &Ctx, params: &Value, value: Value) -> Result<Value, ForgeError> {
    let resume = resume(cx, params)?;
    let page_hash = digest(&page(&value)?)?;
    if resume.as_ref().is_some_and(|r| r.page != page_hash) {
        return Err(ForgeError::Transport);
    }
    let patch = value["patch"].as_str().ok_or(ForgeError::Transport)?;
    let mut starts = Vec::new();
    if patch.starts_with("diff --git ") {
        starts.push(0);
    }
    starts.extend(
        patch
            .match_indices("\ndiff --git ")
            .map(|(index, _)| index + 1),
    );
    if starts.first() != Some(&0) {
        if resume.is_some() {
            return Err(ForgeError::Transport);
        }
        return if fits(&value)? {
            Ok(value)
        } else {
            Err(ForgeError::PayloadTooLarge)
        };
    }
    let offset = resume.as_ref().map_or(0, |r| r.offset);
    if offset >= starts.len() {
        return Err(ForgeError::Transport);
    }
    let source = resume
        .as_ref()
        .map(|r| r.source.clone())
        .unwrap_or_else(|| {
            params
                .get("cursor")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let scope = scope(cx, params)?;
    let mut best = None;
    for end in offset + 1..=starts.len() {
        let last = end == starts.len();
        let mut candidate = value.clone();
        candidate["patch"] =
            json!(&patch[starts[offset]..if last { patch.len() } else { starts[end] }]);
        if !last {
            let cursor = Resume {
                scope: scope.clone(),
                source: source.clone(),
                offset: end,
                page: page_hash.clone(),
            };
            let encoded = URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&cursor).map_err(|_| ForgeError::Transport)?);
            candidate["nextCursor"] = json!(format!("{PREFIX}{encoded}"));
        }
        if offset != 0
            && let Some(object) = candidate.as_object_mut()
        {
            object.remove("omittedFileStats");
        }
        if !fits(&candidate)? {
            break;
        }
        best = Some(candidate);
    }
    best.ok_or(ForgeError::PayloadTooLarge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_frame_limit_includes_the_envelope_and_reserve() {
        let mut value = json!({"patch":"", "truncated":false, "nextCursor":null});
        let empty_len = serde_json::to_vec(&json!({"id":100,"result":value}))
            .unwrap()
            .len();
        value["patch"] = json!("x".repeat(LIMIT - empty_len));
        assert!(fits(&value).unwrap());
        value["patch"] = json!("x".repeat(LIMIT - empty_len + 1));
        assert!(!fits(&value).unwrap());
    }
}
