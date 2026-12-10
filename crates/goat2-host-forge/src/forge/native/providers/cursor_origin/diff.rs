//! Cursor Origin diff pagination and patch rendering.

use super::super::v1_bridge::{Call, ClientPool, DiffInput, Failure, FailureReason, V1Result};
use super::{model, paths, reads, transport};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};
use std::collections::HashSet;

/// One page of a list: its items and the next page token (`OriginPullRequestProvider.ts:147`).
pub(super) async fn page<T: serde::de::DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
    field: &str,
    token: Option<&str>,
) -> V1Result<(Vec<T>, Option<String>)> {
    let query = match token {
        Some(value) => format!(
            "pageSize=100&pageToken={}",
            url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
        ),
        None => "pageSize=100".to_owned(),
    };
    let value: Value = transport::api(
        pool,
        call,
        ForgeMethod::Get,
        &format!("{path}?{query}"),
        None,
    )
    .await?;
    let obj = value
        .as_object()
        .ok_or_else(|| Failure::new(FailureReason::Failed))?;
    let mut items = Vec::new();
    match obj.get(field) {
        Some(Value::Array(array)) => {
            for value in array {
                items.push(
                    serde_json::from_value(value.clone())
                        .map_err(|_| Failure::new(FailureReason::Failed))?,
                );
            }
        }
        Some(Value::Null) | None => {}
        _ => return Err(Failure::new(FailureReason::Failed).into()),
    }
    let next = match obj.get("nextPageToken") {
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        Some(Value::String(_)) | Some(Value::Null) | None => None,
        _ => return Err(Failure::new(FailureReason::Failed).into()),
    };
    Ok((items, next))
}

/// `OriginPullRequestProvider.ts:147`: read up to ten pages, stopping on repeated tokens.
pub(super) async fn pages<T: serde::de::DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
    field: &str,
) -> V1Result<(Vec<T>, bool)> {
    let first = page(pool, call, path, field, None).await?;
    rest(pool, call, path, field, first).await
}

/// The pages after a first page already read (`items`, its next token): up to ten pages in all,
/// truncated when a token repeats or the tenth page still names a next one. The v1 provider reads
/// several lists at once, so every first page leaves before any later page; callers that read
/// several lists take their first pages, then continue each, to send requests in that order.
pub(super) async fn rest<T: serde::de::DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
    field: &str,
    (mut items, mut token): (Vec<T>, Option<String>),
) -> V1Result<(Vec<T>, bool)> {
    let mut tokens = HashSet::new();
    for _ in 1..10 {
        let Some(next) = token else {
            return Ok((items, false));
        };
        if !tokens.insert(next.clone()) {
            return Ok((items, true));
        }
        let (more, following) = page(pool, call, path, field, Some(&next)).await?;
        items.extend(more);
        token = following;
    }
    Ok((items, token.is_some()))
}

/// `originPullRequests.ts:387`: render Git-style quoted paths.
fn quote(path: &str) -> String {
    let mut body = String::new();
    let mut quoted = false;
    for ch in path.chars() {
        let escape = match ch {
            '"' => Some("\\\""),
            '\\' => Some("\\\\"),
            '\u{7}' => Some("\\a"),
            '\u{8}' => Some("\\b"),
            '\t' => Some("\\t"),
            '\n' => Some("\\n"),
            '\u{b}' => Some("\\v"),
            '\u{c}' => Some("\\f"),
            '\r' => Some("\\r"),
            _ => None,
        };
        if let Some(escape) = escape {
            body.push_str(escape);
            quoted = true;
        } else if ch < ' ' || ch == '\u{7f}' {
            use std::fmt::Write;
            let _ = write!(body, "\\{:03o}", ch as u32);
            quoted = true;
        } else {
            body.push(ch);
        }
    }
    if quoted { format!("\"{body}\"") } else { body }
}

/// `originPullRequests.ts:387`: compose unified patch headers and hunks.
fn patch(files: &[model::File]) -> String {
    let mut output = String::new();
    for file in files {
        let old = file
            .previous_filename
            .as_deref()
            .filter(|x| !x.is_empty())
            .unwrap_or(&file.filename);
        let before = quote(&format!("a/{old}"));
        let after = quote(&format!("b/{}", file.filename));
        let added = file.status.as_deref() == Some("added");
        let removed = matches!(file.status.as_deref(), Some("removed" | "deleted"));
        output.push_str(&format!("diff --git {before} {after}\n"));
        if added {
            output.push_str("new file mode 100644\n");
        } else if removed {
            output.push_str("deleted file mode 100644\n");
        }
        if old != file.filename {
            let similarity = if file.patch.as_ref().is_some_and(|x| !x.is_empty())
                || file.changes.as_ref().is_some_and(|x| x.number() > 0.0)
            {
                0
            } else {
                100
            };
            let action = if file.status.as_deref() == Some("copied") {
                "copy"
            } else {
                "rename"
            };
            output.push_str(&format!(
                "similarity index {similarity}%\n{action} from {}\n{action} to {}\n",
                quote(old),
                quote(&file.filename)
            ));
        }
        if let Some(hunk) = file.patch.as_deref().filter(|x| !x.is_empty()) {
            output.push_str(&format!(
                "--- {}\n+++ {}\n",
                if added { "/dev/null" } else { &before },
                if removed { "/dev/null" } else { &after }
            ));
            output.push_str(hunk.strip_suffix('\n').unwrap_or(hunk));
            output.push('\n');
        }
    }
    output
}

/// `OriginPullRequestProvider.ts:534`: pull or commit diff, with a post-read version probe.
pub(super) async fn diff(pool: &ClientPool, call: &Call, input: &DiffInput) -> V1Result<Value> {
    let (path, version) = if let Some(commit) = &input.commit {
        (
            format!(
                "{}/commits/{}/files",
                paths::repository(&call.repository),
                paths::encode(commit)
            ),
            None,
        )
    } else {
        let pull = reads::pull(pool, call, input.number).await?;
        let version = version(&pull);
        (
            paths::pull(&call.repository, input.number, "/files"),
            version,
        )
    };
    let (files, truncated): (Vec<model::File>, _) = pages(pool, call, &path, "files").await?;
    if version.is_some() {
        // v1 uses the version comparison only to decide whether to cache this patch.
        // The native provider has no patch cache, so the comparison has no observable use.
        match reads::pull(pool, call, input.number).await {
            Err(super::super::v1_bridge::V1Error::Provider(failure))
                if matches!(
                    failure.reason,
                    FailureReason::RateLimited | FailureReason::Unauthenticated
                ) =>
            {
                return Err(failure.into());
            }
            Err(super::super::v1_bridge::V1Error::Forge(error)) => return Err(error.into()),
            _ => {}
        }
    }
    Ok(
        json!({"patch":patch(&files),"truncated":truncated || files.iter().any(|f| f.patch.is_none()),"nextCursor":null}),
    )
}

fn version(pull: &model::Pull) -> Option<String> {
    let head = pull
        .version
        .as_ref()
        .and_then(|v| v.head_sha.as_ref())
        .or(pull.head.sha.as_ref())?;
    let base = pull
        .version
        .as_ref()
        .and_then(|v| v.base_sha.as_ref())
        .or(pull.base.sha.as_ref())?;
    if head.is_empty() || base.is_empty() {
        return None;
    }
    Some(format!("{base}...{head}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_quotes_controls_but_preserves_spaces_and_unicode() {
        assert_eq!(quote("a/one space/한"), "a/one space/한");
        assert_eq!(quote("a/a\nb"), "\"a/a\\nb\"");
        let files: Vec<model::File> = serde_json::from_value(json!([
            {"filename":"new name","status":"added","patch":"@@ -0,0 +1 @@\n+hi\n"},
            {"filename":"new","previousFilename":"old","status":"renamed"}
        ]))
        .unwrap();
        assert_eq!(
            patch(&files),
            "diff --git a/new name b/new name\nnew file mode 100644\n--- /dev/null\n+++ b/new name\n@@ -0,0 +1 @@\n+hi\ndiff --git a/old b/new\nsimilarity index 100%\nrename from old\nrename to new\n"
        );
    }
    #[tokio::test]
    async fn commit_diff_reads_recorded_files_path() {
        use super::super::super::v1_bridge::Clock;
        use crate::forge::native::{
            ForgeHttpConfig,
            replay::{Exchange, ReplayServer},
        };
        use crate::secrets::SecretValue;
        let server = ReplayServer::start(
            vec![
                Exchange::new(
                    "GET",
                    "/v1/origin/repos/acme/web/commits/abc/files?pageSize=100",
                    200,
                )
                .expect_header("authorization", "Bearer test-token")
                .json(json!({"files":[]})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let input = DiffInput {
            number: 7,
            commit: Some("abc".into()),
            ..Default::default()
        };
        assert_eq!(
            diff(&pool, &call, &input).await.unwrap(),
            json!({"patch":"","truncated":false,"nextCursor":null})
        );
        server.finish().unwrap();
    }
}
