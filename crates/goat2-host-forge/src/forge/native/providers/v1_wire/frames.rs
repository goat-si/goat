//! The helper server's frame rules (`apps/forge-helper/src/diff-frame.ts`, `review-hunks.ts`,
//! `list-cursor.ts` and the `pr.list`/`pr.timeline` branches of `server.ts`). A native answer keeps them so a
//! page, a diff slice and its private resume cursor look the same as the helper's.

use base64::Engine as _;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::Admitted;
use crate::forge::ForgeError;

/// The helper's largest response frame (`protocol.ts` `MAX_FRAME_LENGTH`).
pub(in super::super) const MAX_FRAME_LENGTH: usize = 1_048_576;
/// `review-hunks.ts`: one review hunk, and all of a timeline's hunks as JSON.
pub(super) const MAX_REVIEW_HUNK_BYTES: usize = 8192;
pub(super) const MAX_REVIEW_HUNKS_JSON_BYTES: usize = 128 * 1024;
/// A frame carries its request id; count the widest one the host sends (a safe JS integer).
const FRAME_ID: &str = "9007199254740991";
const DIFF_CURSOR_PREFIX: &str = "goat2-diff-v1:";

fn sha256_json(value: &Value) -> Result<String, ForgeError> {
    let bytes = serde_json::to_vec(value).map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Bytes of `{"id":<id>,"result":<value>}` as the helper writes it.
pub(super) fn frame_bytes(value: &Value) -> Result<usize, ForgeError> {
    let result = serde_json::to_vec(value).map_err(|_| ForgeError::Transport)?;
    Ok(r#"{"id":"#.len() + FRAME_ID.len() + r#","result":"#.len() + result.len() + 1)
}

fn utf8_len_of_json_string(text: &str) -> Result<usize, ForgeError> {
    serde_json::to_string(text)
        .map(|encoded| encoded.len())
        .map_err(|_| ForgeError::Transport)
}

/// `boundReviewHunks`: drop review hunks past `budget` (with their line anchors), never a comment.
pub(super) fn bound_review_hunks(value: &mut Value, mut budget: usize) {
    let Some(timeline) = value.as_object_mut() else {
        return;
    };
    for key in ["reviewThreads", "overviewThreads"] {
        let Some(threads) = timeline.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for thread in threads {
            let Some(comments) = thread.get_mut("comments").and_then(Value::as_array_mut) else {
                continue;
            };
            for comment in comments {
                let Some(comment) = comment.as_object_mut() else {
                    continue;
                };
                let Some(hunk) = comment.get("diffHunk").and_then(Value::as_str) else {
                    continue;
                };
                let too_large = hunk.len() > MAX_REVIEW_HUNK_BYTES;
                let size = if too_large {
                    0
                } else {
                    utf8_len_of_json_string(hunk).unwrap_or(usize::MAX - 96) + 96
                };
                if too_large || size > budget {
                    for field in ["diffHunk", "originalStartLine", "originalLine"] {
                        comment.remove(field);
                    }
                } else {
                    budget -= size;
                }
            }
        }
    }
}

/// A private diff cursor: which provider page it continues and at which file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Resume {
    pub scope: String,
    pub source: Option<String>,
    pub offset: usize,
    pub page: String,
}

/// `diff-frame.ts` `scope`: the request and the credential the cursor belongs to.
fn diff_scope(params: &Value, credential: &Admitted) -> Result<String, ForgeError> {
    let identity = credential.identity();
    let revision = match params.get("revision") {
        Some(Value::Object(revision)) => json!([revision.get("baseSha"), revision.get("headSha")]),
        _ => Value::Null,
    };
    let configured = identity.configured();
    let secret_kind = identity
        .secret_kind()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| ForgeError::Transport)?;
    sha256_json(&json!([
        params.get("cwd"),
        params.get("host"),
        params.get("repository"),
        params.get("number"),
        params.get("commit").unwrap_or(&Value::Null),
        params.get("path").unwrap_or(&Value::Null),
        revision,
        [
            json!(identity.provider()),
            json!(identity.origin()),
            json!(identity.account()),
            json!(identity.source_fingerprint()),
            json!(configured.map(|(id, _)| id.as_str())),
            json!(configured.map(|(_, generation)| generation)),
            secret_kind.unwrap_or(Value::Null),
            Value::Null,
        ]
    ]))
}

/// `resumeCursor`: a private cursor this backend issued for the same request, or none.
pub(super) fn resume_cursor(
    params: &Value,
    credential: &Admitted,
) -> Result<Option<Resume>, ForgeError> {
    let Some(cursor) = params
        .get("cursor")
        .and_then(Value::as_str)
        .and_then(|cursor| cursor.strip_prefix(DIFF_CURSOR_PREFIX))
    else {
        return Ok(None);
    };
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor.trim_end_matches('='))
        .map_err(|_| ForgeError::BadRequest)?;
    let value: Value = serde_json::from_slice(&decoded).map_err(|_| ForgeError::BadRequest)?;
    let object = value.as_object().ok_or(ForgeError::BadRequest)?;
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    if keys != ["offset", "page", "scope", "source"] {
        return Err(ForgeError::BadRequest);
    }
    let scope = object
        .get("scope")
        .and_then(Value::as_str)
        .ok_or(ForgeError::BadRequest)?;
    if scope != diff_scope(params, credential)? {
        return Err(ForgeError::BadRequest);
    }
    let source = match object.get("source") {
        Some(Value::Null) => None,
        Some(Value::String(source)) => Some(source.clone()),
        _ => return Err(ForgeError::BadRequest),
    };
    let offset = object
        .get("offset")
        .and_then(Value::as_u64)
        .filter(|offset| (1..=9_007_199_254_740_991).contains(offset))
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or(ForgeError::BadRequest)?;
    let page = object
        .get("page")
        .and_then(Value::as_str)
        .filter(|page| {
            page.len() == 64 && page.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .ok_or(ForgeError::BadRequest)?;
    Ok(Some(Resume {
        scope: scope.to_owned(),
        source,
        offset,
        page: page.to_owned(),
    }))
}

/// Byte offsets where each file of a unified diff starts (`/(?:^|\n)diff --git /g`).
fn file_starts(patch: &str) -> Vec<usize> {
    const MARK: &str = "diff --git ";
    let mut starts = Vec::new();
    let mut from = 0;
    while from <= patch.len() {
        let Some(found) = patch[from..].find(MARK) else {
            break;
        };
        let at = from + found;
        if at == 0 || patch.as_bytes()[at - 1] == b'\n' {
            starts.push(at);
            from = at + MARK.len();
        } else {
            from = at + 1;
        }
    }
    starts
}

/// `frameDiff`: the largest run of whole files from the cursor's offset that fits one frame.
pub(super) fn frame_diff(
    params: &Value,
    credential: &Admitted,
    result: Value,
    resume: Option<&Resume>,
) -> Result<Value, ForgeError> {
    let diff: goat2_contracts::PullRequestDiffResult =
        serde_json::from_value(result.clone()).map_err(|_| ForgeError::Transport)?;
    let page = sha256_json(&result)?;
    if resume.is_some_and(|resume| resume.page != page) {
        return Err(ForgeError::Transport);
    }
    let patch = diff.patch.as_str();
    let starts = file_starts(patch);
    if starts.first() != Some(&0) {
        if resume.is_some() {
            return Err(ForgeError::Transport);
        }
        if frame_bytes(&result)? <= MAX_FRAME_LENGTH {
            return Ok(result);
        }
        return Err(ForgeError::PayloadTooLarge);
    }
    let offset = resume.map_or(0, |resume| resume.offset);
    if offset >= starts.len() {
        return Err(ForgeError::Transport);
    }
    let source = match resume {
        Some(resume) => resume.source.clone(),
        None => params
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    let object = result.as_object().ok_or(ForgeError::Transport)?;
    let omitted = object.get("omittedFileStats").cloned();
    let mut rest: Map<String, Value> = object.clone();
    rest.remove("omittedFileStats");
    let scope = diff_scope(params, credential)?;
    let mut best = None;
    for end in offset + 1..=starts.len() {
        let last = end == starts.len();
        let next_cursor = if last {
            object.get("nextCursor").cloned().unwrap_or(Value::Null)
        } else {
            let cursor = json!({"scope": scope, "source": source, "offset": end, "page": page});
            let text = serde_json::to_vec(&cursor).map_err(|_| ForgeError::Transport)?;
            json!(format!(
                "{DIFF_CURSOR_PREFIX}{}",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text)
            ))
        };
        let slice = if last {
            &patch[starts[offset]..]
        } else {
            &patch[starts[offset]..starts[end]]
        };
        let mut candidate = rest.clone();
        candidate.insert("patch".to_owned(), json!(slice));
        candidate.insert("nextCursor".to_owned(), next_cursor);
        if offset == 0 {
            if let Some(omitted) = &omitted {
                candidate.insert("omittedFileStats".to_owned(), omitted.clone());
            }
        }
        let candidate = Value::Object(candidate);
        if frame_bytes(&candidate)? > MAX_FRAME_LENGTH {
            break;
        }
        best = Some(candidate);
    }
    best.ok_or(ForgeError::PayloadTooLarge)
}

/// `listScopeHash` over a `pr.list` params object.
pub(in super::super) fn list_scope_hash(params: &Value) -> Result<String, ForgeError> {
    let field = |key: &str| params.get(key).cloned().unwrap_or(Value::Null);
    let has = |key: &str| params.get(key).is_some_and(|value| !value.is_null());
    let query = params
        .get("query")
        .and_then(Value::as_str)
        .map_or(String::new(), |query| js_trim(query).to_owned());
    let mut scope = vec![
        field("scopeId"),
        json!(query),
        field("state"),
        field("involvement"),
    ];
    if ["author", "draft", "review", "checks", "labels"]
        .iter()
        .any(|key| has(key))
    {
        scope.extend([field("author"), field("draft")]);
    }
    if ["review", "checks", "labels"].iter().any(|key| has(key)) {
        scope.extend([field("review"), field("checks"), field("labels")]);
    }
    sha256_json(&Value::Array(scope))
}

/// JavaScript's `String.prototype.trim` (Unicode white space and line terminators).
pub(in super::super) fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `excludeSeenAtBoundary`: drop rows the cursor already delivered at its boundary, and repeats.
pub(in super::super) fn exclude_seen_at_boundary(
    cursor: Option<&Value>,
    items: Vec<Value>,
) -> Vec<Value> {
    let boundary = cursor.and_then(|cursor| cursor.get("updatedBefore"));
    let seen: Vec<u64> = cursor
        .and_then(|cursor| cursor.get("seenAt"))
        .and_then(Value::as_array)
        .map(|seen| seen.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    let mut delivered = Vec::new();
    items
        .into_iter()
        .filter(|item| {
            let number = item.get("number").and_then(Value::as_u64);
            let at_boundary =
                boundary.is_some_and(|boundary| item.get("updatedAt") == Some(boundary));
            if (at_boundary && number.is_some_and(|number| seen.contains(&number)))
                || number.is_some_and(|number| delivered.contains(&number))
            {
                return false;
            }
            if let Some(number) = number {
                delivered.push(number);
            }
            true
        })
        .collect()
}

/// `listCursorAt`: the inclusive cursor after `items`, advanced by `advance` raw rows.
pub(in super::super) fn list_cursor_at(
    params: &Value,
    items: &[Value],
    advance: u64,
    resume_after: Option<&str>,
) -> Result<Value, ForgeError> {
    let mut boundary: Option<&str> = None;
    for item in items {
        let updated = item
            .get("updatedAt")
            .and_then(Value::as_str)
            .ok_or(ForgeError::PayloadTooLarge)?;
        if boundary.is_none_or(|boundary| js_less(updated, boundary)) {
            boundary = Some(updated);
        }
    }
    let boundary = boundary.ok_or(ForgeError::PayloadTooLarge)?;
    let cursor = params.get("cursor").filter(|cursor| cursor.is_object());
    let mut seen_at: Vec<u64> = Vec::new();
    if let Some(cursor) = cursor {
        if cursor.get("updatedBefore").and_then(Value::as_str) == Some(boundary) {
            for number in cursor
                .get("seenAt")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
            {
                if !seen_at.contains(&number) {
                    seen_at.push(number);
                }
            }
        }
    }
    for item in items {
        if item.get("updatedAt").and_then(Value::as_str) == Some(boundary) {
            if let Some(number) = item.get("number").and_then(Value::as_u64) {
                if !seen_at.contains(&number) {
                    seen_at.push(number);
                }
            }
        }
    }
    if seen_at.len() > 128 {
        return Err(ForgeError::PayloadTooLarge);
    }
    let delivered = cursor
        .and_then(|cursor| cursor.get("delivered"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(advance);
    let mut next = json!({"updatedBefore": boundary, "delivered": delivered, "seenAt": seen_at});
    if let (Some(resume_after), Some(object)) = (resume_after, next.as_object_mut()) {
        object.insert("resumeAfter".to_owned(), json!(resume_after));
    }
    if let Some(object) = next.as_object_mut() {
        object.insert("scopeHash".to_owned(), json!(list_scope_hash(params)?));
    }
    Ok(next)
}

/// JavaScript's `<` on two strings: UTF-16 code unit order.
fn js_less(left: &str, right: &str) -> bool {
    left.encode_utf16().lt(right.encode_utf16())
}

/// The `pr.list` branch of the helper server: drop trailing rows until the page fits one frame.
pub(super) fn fit_list(params: &Value, result: Value) -> Result<Value, ForgeError> {
    if frame_bytes(&result)? <= MAX_FRAME_LENGTH {
        return Ok(result);
    }
    let mut page = result.as_object().cloned().ok_or(ForgeError::Transport)?;
    let mut items = page
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .ok_or(ForgeError::Transport)?;
    loop {
        items.pop();
        if items.is_empty() {
            return Err(ForgeError::PayloadTooLarge);
        }
        let advance = u64::try_from(items.len()).map_err(|_| ForgeError::Transport)?;
        page.insert("items".to_owned(), Value::Array(items.clone()));
        page.insert("truncated".to_owned(), json!(true));
        page.insert("continues".to_owned(), json!(true));
        page.insert(
            "nextCursor".to_owned(),
            list_cursor_at(params, &items, advance, None)?,
        );
        let candidate = Value::Object(page.clone());
        if frame_bytes(&candidate)? <= MAX_FRAME_LENGTH {
            return Ok(candidate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_starts_match_the_helper_pattern() {
        assert_eq!(file_starts("diff --git a\nx\ndiff --git b\n"), vec![0, 15]);
        assert_eq!(file_starts("xdiff --git a\n"), Vec::<usize>::new());
        assert_eq!(file_starts("intro\ndiff --git a"), vec![6]);
    }

    #[test]
    fn hunks_past_the_budget_lose_their_anchors_only() {
        let mut timeline = json!({"reviewThreads": [{"comments": [
            {"id": "1", "diffHunk": "a", "originalLine": 3},
            {"id": "2", "diffHunk": "b".repeat(MAX_REVIEW_HUNK_BYTES + 1), "originalStartLine": 1, "originalLine": 2}
        ]}]});
        bound_review_hunks(&mut timeline, MAX_REVIEW_HUNKS_JSON_BYTES);
        let comments = &timeline["reviewThreads"][0]["comments"];
        assert_eq!(comments[0]["diffHunk"], "a");
        assert!(comments[1].get("diffHunk").is_none());
        assert!(comments[1].get("originalLine").is_none());
        assert_eq!(comments[1]["id"], "2");
        bound_review_hunks(&mut timeline, 0);
        assert!(
            timeline["reviewThreads"][0]["comments"][0]
                .get("diffHunk")
                .is_none()
        );
    }

    #[test]
    fn list_cursor_keeps_rows_seen_at_the_same_boundary() {
        let params = json!({"scopeId": "s", "state": "open", "involvement": "all", "cursor": {"updatedBefore": "2026-01-02T00:00:00Z", "delivered": 2, "seenAt": [9]}});
        let items = vec![
            json!({"number": 4, "updatedAt": "2026-01-03T00:00:00Z"}),
            json!({"number": 5, "updatedAt": "2026-01-02T00:00:00Z"}),
        ];
        let cursor = list_cursor_at(&params, &items, 2, Some("x")).unwrap();
        assert_eq!(cursor["updatedBefore"], "2026-01-02T00:00:00Z");
        assert_eq!(cursor["delivered"], 4);
        assert_eq!(cursor["seenAt"], json!([9, 5]));
        assert_eq!(cursor["resumeAfter"], "x");
        let kept = exclude_seen_at_boundary(
            params.get("cursor"),
            vec![
                json!({"number": 9, "updatedAt": "2026-01-02T00:00:00Z"}),
                items[0].clone(),
                items[0].clone(),
            ],
        );
        assert_eq!(kept, vec![items[0].clone()]);
    }
}
