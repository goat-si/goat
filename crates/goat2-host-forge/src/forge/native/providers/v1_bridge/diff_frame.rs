//! File-boundary diff frames, ported from `apps/forge-helper/src/diff-frame.ts:1-42`.
//!
//! Native cursors stay within one host process. Their deterministic digest uses serde's sorted
//! JSON object keys rather than JavaScript insertion order (see the lane's lead decision).

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::forge::ForgeError;

const PREFIX: &str = "goat2-diff-v1:";
const MAX_FRAME_LENGTH: usize = 1_048_576;
// The helper's numeric request ids are safe integers. Use the largest safe integer's width,
// which conservatively reserves space for any such ID in the serialized envelope.
const FRAME_ID: u64 = 9_007_199_254_740_991;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    scope: String,
    #[serde(deserialize_with = "Option::deserialize")]
    source: Option<String>,
    offset: usize,
    page: String,
}

fn digest(value: &Value) -> Result<String, ForgeError> {
    let bytes = serde_json::to_vec(value).map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// `diff-frame.ts:9-10` (`scope`): bind a resume to request and credential identity.
fn scope(input: &Value) -> Result<String, ForgeError> {
    let field = |key: &str| input.get(key).cloned().unwrap_or(Value::Null);
    let revision = input
        .get("revision")
        .filter(|v| v.is_object())
        .map(|v| json!([v.get("baseSha"), v.get("headSha")]));
    let credential = input.get("credential").filter(|v| v.is_object()).map(|v| {
        json!([
            v.get("provider"),
            v.get("origin"),
            v.get("account"),
            v.get("sourceFingerprint"),
            v.get("credentialId"),
            v.get("generation"),
            v.get("secretKind"),
            v.get("source")
        ])
    });
    digest(&json!([
        field("cwd"),
        field("host"),
        field("repository"),
        field("number"),
        field("commit"),
        field("path"),
        revision,
        credential
    ]))
}

/// `diff-frame.ts:11-20` (`resumeCursor`): parse and validate a scoped native cursor.
fn resume(input: &Value) -> Result<Option<Resume>, ForgeError> {
    let Some(encoded) = input
        .get("cursor")
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix(PREFIX))
    else {
        return Ok(None);
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| ForgeError::BadRequest)?;
    let cursor: Resume = serde_json::from_slice(&bytes).map_err(|_| ForgeError::BadRequest)?;
    if cursor.scope != scope(input)?
        || cursor.offset == 0
        || cursor.offset > 9_007_199_254_740_991usize
        || cursor.page.len() != 64
        || !cursor
            .page
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ForgeError::BadRequest);
    }
    Ok(Some(cursor))
}

/// Upstream cursor for a native resume (`pr-reads.ts` / `diff-frame.ts:11-20`).
pub(crate) fn source_cursor(input: &Value) -> Result<Option<String>, ForgeError> {
    Ok(match resume(input)? {
        Some(cursor) => cursor.source,
        None => input
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// `diff-frame.ts:21-42` (`frameDiff`): split on complete file boundaries and issue a resume.
pub(crate) fn frame_diff(input: &Value, result: &Value) -> Result<Value, ForgeError> {
    let cursor = resume(input)?;
    let page = digest(result)?;
    if cursor.as_ref().is_some_and(|c| c.page != page) {
        return Err(ForgeError::Transport);
    }
    let patch = result
        .get("patch")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let starts: Vec<usize> = patch
        .match_indices("diff --git ")
        .filter_map(|(i, _)| {
            (i == 0 || patch.as_bytes().get(i.wrapping_sub(1)) == Some(&b'\n')).then_some(i)
        })
        .collect();
    let fits = |result: &Value| -> Result<bool, ForgeError> {
        Ok(
            serde_json::to_vec(&json!({"id": FRAME_ID, "result": result}))
                .map_err(|_| ForgeError::Transport)?
                .len()
                <= MAX_FRAME_LENGTH,
        )
    };
    if starts.first() != Some(&0) {
        if cursor.is_some() {
            return Err(ForgeError::Transport);
        }
        return if fits(result)? {
            Ok(result.clone())
        } else {
            Err(ForgeError::PayloadTooLarge)
        };
    }
    let offset = cursor.as_ref().map_or(0, |c| c.offset);
    if offset >= starts.len() {
        return Err(ForgeError::Transport);
    }
    let source = match &cursor {
        Some(c) => c.source.clone(),
        None => input
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    let mut best = None;
    for end in offset + 1..=starts.len() {
        let last = end == starts.len();
        let mut candidate = result.as_object().cloned().ok_or(ForgeError::Transport)?;
        candidate.insert(
            "patch".into(),
            Value::String(
                patch[starts[offset]..if last { patch.len() } else { starts[end] }].to_owned(),
            ),
        );
        if !last {
            let next = Resume {
                scope: scope(input)?,
                source: source.clone(),
                offset: end,
                page: page.clone(),
            };
            let bytes = serde_json::to_vec(&next).map_err(|_| ForgeError::Transport)?;
            candidate.insert(
                "nextCursor".into(),
                Value::String(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))),
            );
        }
        if offset != 0 {
            candidate.remove("omittedFileStats");
        }
        let candidate = Value::Object(candidate);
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
    fn diff_resume_frames_and_binds_scope() {
        let mut input = json!({"cwd":"/repo", "host":"example", "repository":"a/b", "number":1, "cursor":"upstream"});
        let file = format!("diff --git a/x b/x\n{}\n", "a".repeat(600_000));
        let result =
            json!({"patch":format!("{file}{file}"), "nextCursor":"next", "omittedFileStats": 2});
        let first = frame_diff(&input, &result).unwrap();
        assert_eq!(first["patch"], file);
        input["cursor"] = first["nextCursor"].clone();
        assert_eq!(source_cursor(&input).unwrap().as_deref(), Some("upstream"));
        let second = frame_diff(&input, &result).unwrap();
        assert_eq!(second["nextCursor"], "next");
        assert!(second.get("omittedFileStats").is_none());
        input["number"] = json!(2);
        assert_eq!(source_cursor(&input), Err(ForgeError::BadRequest));
    }

    #[test]
    fn diff_rejects_bad_cursor_changed_page_and_oversized_file() {
        let mut input = json!({"cursor":"goat2-diff-v1:not-valid"});
        assert_eq!(source_cursor(&input), Err(ForgeError::BadRequest));
        input["cursor"] = Value::Null;
        let huge =
            json!({"patch": format!("diff --git a/x b/x\n{}", "x".repeat(MAX_FRAME_LENGTH))});
        assert_eq!(frame_diff(&input, &huge), Err(ForgeError::PayloadTooLarge));
        let file = format!("diff --git a/x b/x\n{}\n", "x".repeat(600_000));
        let result = json!({"patch":format!("{file}{file}"), "nextCursor":null});
        let first = frame_diff(&input, &result).unwrap();
        input["cursor"] = first["nextCursor"].clone();
        assert_eq!(
            frame_diff(&input, &json!({"patch":"changed"})),
            Err(ForgeError::Transport)
        );
    }

    #[test]
    fn diff_rejects_resume_without_source_field() {
        let mut input = json!({"cwd": "/repo"});
        let cursor = json!({"scope": scope(&input).unwrap(), "offset": 1, "page": "0".repeat(64)});
        input["cursor"] = json!(format!(
            "{PREFIX}{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).unwrap())
        ));
        assert_eq!(source_cursor(&input), Err(ForgeError::BadRequest));
    }
}
