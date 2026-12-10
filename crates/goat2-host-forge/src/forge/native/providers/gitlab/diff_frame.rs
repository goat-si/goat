//! Frame pagination from `apps/forge-helper/src/diff-frame.ts`.
use super::{Call, DiffParams, GlError, Page};
use crate::forge::ForgeError;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const PREFIX: &str = "goat2-diff-v1:";
const LIMIT: usize = 1_048_576;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resume {
    scope: String,
    pub source: Option<String>,
    offset: usize,
    page: String,
}
fn digest(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, GlError> {
    serde_json::to_vec(value).map_err(|_| GlError::Transport)
}
pub(super) fn scope(call: &Call, p: &DiffParams) -> Result<String, GlError> {
    let id = call.api.identity();
    let configured = id.configured();
    let credential = json!([
        id.provider(),
        id.origin(),
        id.account(),
        id.source_fingerprint(),
        configured.map(|(id, _)| id.as_str()),
        configured.map(|(_, generation)| generation),
        id.secret_kind(),
        id.is_gitlab_cli().then_some("glab-cli")
    ]);
    Ok(digest(&encode(&json!([
        call.cwd,
        call.key.host,
        call.key.repository,
        call.key.number,
        p.commit,
        p.path,
        p.revision,
        credential
    ]))?))
}
pub(super) fn resume(cursor: Option<&str>, scope: &str) -> Result<Option<Resume>, GlError> {
    let Some(raw) = cursor.and_then(|c| c.strip_prefix(PREFIX)) else {
        return Ok(None);
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| GlError::Transport)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| GlError::Transport)?;
    if value
        .as_object()
        .is_none_or(|o| o.len() != 4 || !o.contains_key("source"))
    {
        return Err(GlError::Transport);
    }
    let result: Resume = serde_json::from_value(value).map_err(|_| GlError::Transport)?;
    if result.scope != scope
        || result.offset == 0
        || result.offset > 9_007_199_254_740_991
        || result.page.len() != 64
        || !result
            .page
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(GlError::Transport);
    }
    Ok(Some(result))
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResultFrame<'a> {
    patch: &'a str,
    truncated: bool,
    next_cursor: Option<&'a str>,
}
pub(super) fn frame(
    page: Page,
    scope: &str,
    source: Option<&str>,
    resume: Option<&Resume>,
) -> Result<Value, GlError> {
    let original = ResultFrame {
        patch: &page.patch,
        truncated: page.truncated,
        next_cursor: page.next.as_deref(),
    };
    let page_digest = digest(&encode(&original)?);
    if resume.is_some_and(|r| r.page != page_digest) {
        return Err(GlError::Transport);
    }
    let mut starts = Vec::new();
    if page.patch.starts_with("diff --git ") {
        starts.push(0);
    }
    starts.extend(
        page.patch
            .match_indices("\ndiff --git ")
            .map(|(i, _)| i + 1),
    );
    // Helper measures JSON.stringify({id,result,...extra}); a 16-digit id and empty extra
    // bound the host's ordinary request IDs without allowing an oversized frame.
    let fits = |result: &ResultFrame<'_>| -> Result<bool, GlError> {
        Ok(encode(&json!({"id": 9_999_999_999_999_999u64, "result": result}))?.len() <= LIMIT)
    };
    if starts.first() != Some(&0) {
        if resume.is_some() {
            return Err(GlError::Transport);
        }
        if !fits(&original)? {
            return Err(ForgeError::PayloadTooLarge.into());
        }
        return Ok(json!(original));
    }
    let offset = resume.map_or(0, |r| r.offset);
    if offset >= starts.len() {
        return Err(GlError::Transport);
    }
    let source = resume.map(|r| r.source.as_deref()).unwrap_or(source);
    let mut best = None;
    for end in offset + 1..=starts.len() {
        let last = end == starts.len();
        let next = if last {
            page.next.clone()
        } else {
            let r = Resume {
                scope: scope.to_owned(),
                source: source.map(str::to_owned),
                offset: end,
                page: page_digest.clone(),
            };
            Some(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(encode(&r)?)))
        };
        let candidate = ResultFrame {
            patch: &page.patch[starts[offset]..if last { page.patch.len() } else { starts[end] }],
            truncated: page.truncated,
            next_cursor: next.as_deref(),
        };
        if !fits(&candidate)? {
            break;
        }
        best = Some(json!(candidate));
    }
    best.ok_or_else(|| ForgeError::PayloadTooLarge.into())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn page() -> Page {
        Page {
            patch: format!(
                "diff --git a/a b/a\n{}\ndiff --git a/b b/b\n{}\n",
                "x".repeat(600_000),
                "y".repeat(600_000)
            ),
            truncated: false,
            next: Some("2".into()),
        }
    }
    #[test]
    fn split_resume_and_validate_scope_and_digest() {
        let first = frame(page(), "scope", None, None).unwrap();
        let cursor = first["nextCursor"].as_str().unwrap();
        assert!(first["patch"].as_str().unwrap().contains("a/a"));
        assert!(resume(Some(cursor), "other").is_err());
        let state = resume(Some(cursor), "scope").unwrap().unwrap();
        let second = frame(page(), "scope", None, Some(&state)).unwrap();
        assert!(second["patch"].as_str().unwrap().contains("a/b"));
        assert_eq!(second["nextCursor"], "2");
        let mut changed = page();
        changed.patch.push('x');
        assert!(frame(changed, "scope", None, Some(&state)).is_err());
    }
}
