//! Cursor Origin pull request mutations.

use super::super::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Result};
use super::{model, paths, transport};
use crate::forge::native::ForgeMethod;
use serde_json::{Map, Value, json};

fn unsupported() -> super::super::v1_bridge::V1Error {
    Failure::new(FailureReason::Failed).into()
}

// `OriginPullRequestProvider.ts:356`: the parent number is interpolated using JS number
// formatting, including exponential notation outside the ordinary decimal range.
fn number_segment(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value == f64::INFINITY {
        return "Infinity".to_owned();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    if !(1e-6..1e21).contains(&value.abs()) {
        let formatted = format!("{value:e}");
        if let Some((mantissa, exponent)) = formatted.split_once('e')
            && let Ok(exponent) = exponent.parse::<i32>()
        {
            return format!(
                "{mantissa}e{}{exponent}",
                if exponent >= 0 { "+" } else { "" }
            );
        }
    }
    value.to_string()
}

/// `OriginPullRequestProvider.ts:323`: write answers are ignored after JSON decoding.
async fn write(
    pool: &ClientPool,
    call: &Call,
    method: ForgeMethod,
    path: &str,
    body: Value,
) -> V1Result<()> {
    let _: Value = transport::api(pool, call, method, path, Some(&body)).await?;
    Ok(())
}

/// `OriginPullRequestProvider.ts:559`: actions, including the stacked merge guard.
pub(super) async fn action(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
) -> V1Result<Option<Value>> {
    let path = paths::pull(&call.repository, number, "");
    let (method, path, body) = match input.get("action").and_then(Value::as_str) {
        Some("merge") => {
            let pull: model::Pull =
                transport::api(pool, call, ForgeMethod::Get, &path, None).await?;
            if let Some(parent) = pull.stack.and_then(|s| s.parent_pull_request) {
                let parent_number = number_segment(parent.number.number());
                // v1 converts the numeric parent to a URL segment; avoid silently truncating it.
                let parent_path = format!(
                    "{}/pulls/{parent_number}",
                    paths::repository(&call.repository)
                );
                let parent: model::Pull =
                    transport::api(pool, call, ForgeMethod::Get, &parent_path, None).await?;
                if model::state(&parent) == "open" {
                    return Err(unsupported());
                }
            }
            let merge_method = if input.get("mergeMethod").and_then(Value::as_str) == Some("squash")
            {
                "squash"
            } else {
                "merge"
            };
            (
                ForgeMethod::Post,
                format!("{path}/merge"),
                json!({"mergeMethod": merge_method}),
            )
        }
        Some("close") => (ForgeMethod::Patch, path, json!({"state":"closed"})),
        Some("reopen") => (ForgeMethod::Patch, path, json!({"state":"open"})),
        Some("ready") => (ForgeMethod::Patch, path, json!({"draft":false})),
        Some("draft") => (ForgeMethod::Patch, path, json!({"draft":true})),
        _ => return Err(unsupported()),
    };
    write(pool, call, method, &path, body).await?;
    Ok(None)
}

/// `OriginPullRequestProvider.ts:599`: update title and body only.
pub(super) async fn update(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
) -> V1Result<()> {
    let mut body = Map::new();
    for key in ["title", "body"] {
        if let Some(value) = input.get(key) {
            body.insert(key.into(), value.clone());
        }
    }
    write(
        pool,
        call,
        ForgeMethod::Patch,
        &paths::pull(&call.repository, number, ""),
        Value::Object(body),
    )
    .await
}

/// `OriginPullRequestProvider.ts:605`: create a discussion comment.
pub(super) async fn comment(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    body: &str,
) -> V1Result<()> {
    write(
        pool,
        call,
        ForgeMethod::Post,
        &paths::pull(&call.repository, number, "/comments"),
        json!({"body":body}),
    )
    .await
}

/// `OriginPullRequestProvider.ts:611`: edit an existing comment.
pub(super) async fn update_comment(
    pool: &ClientPool,
    call: &Call,
    input: &Map<String, Value>,
) -> V1Result<()> {
    let id = input
        .get("commentId")
        .and_then(Value::as_str)
        .ok_or_else(unsupported)?;
    let body = input.get("body").ok_or_else(unsupported)?;
    let path = format!(
        "{}/pulls/comments/{}",
        paths::repository(&call.repository),
        paths::encode(id)
    );
    write(pool, call, ForgeMethod::Patch, &path, json!({"body":body})).await
}

/// `OriginPullRequestProvider.ts:620`: submit review and map inline positions.
pub(super) async fn review(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
) -> V1Result<()> {
    let verdict = input
        .get("verdict")
        .and_then(Value::as_str)
        .ok_or_else(unsupported)?;
    let verdict = if verdict == "request-changes" {
        "request_changes"
    } else {
        verdict
    };
    let comments = input
        .get("comments")
        .and_then(Value::as_array)
        .ok_or_else(unsupported)?;
    let mut mapped = Vec::with_capacity(comments.len());
    for comment in comments {
        let position = comment
            .get("position")
            .and_then(Value::as_object)
            .ok_or_else(unsupported)?;
        let kind = position
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(unsupported)?;
        let side = match kind {
            "deleted" => "left",
            "added" => "right",
            _ => position
                .get("side")
                .and_then(Value::as_str)
                .ok_or_else(unsupported)?,
        };
        let line = position
            .get(if side == "left" { "oldLine" } else { "newLine" })
            .ok_or_else(unsupported)?;
        mapped.push(json!({"body":comment.get("body").ok_or_else(unsupported)?,"inline":{"path":comment.get("path").ok_or_else(unsupported)?,"side":side,"startLine":line,"endLine":line}}));
    }
    let mut body = json!({"verdict":verdict,"comments":mapped});
    if let Some(value) = input.get("body") {
        body["body"] = value.clone();
    }
    write(
        pool,
        call,
        ForgeMethod::Post,
        &paths::pull(&call.repository, number, "/reviews"),
        body,
    )
    .await
}

/// `OriginPullRequestProvider.ts:648`: reply to a review thread.
pub(super) async fn reply(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    thread: &str,
    body: &str,
) -> V1Result<()> {
    write(
        pool,
        call,
        ForgeMethod::Post,
        &paths::pull(&call.repository, number, "/comments"),
        json!({"body":body,"threadId":thread}),
    )
    .await
}

/// `OriginPullRequestProvider.ts:655`: resolve or reopen a review thread.
pub(super) async fn resolution(
    pool: &ClientPool,
    call: &Call,
    thread: &str,
    resolved: bool,
) -> V1Result<()> {
    let path = format!(
        "{}/pulls/threads/{}",
        paths::repository(&call.repository),
        paths::encode(thread)
    );
    write(
        pool,
        call,
        ForgeMethod::Patch,
        &path,
        json!({"resolved":resolved}),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::super::super::v1_bridge::Clock;
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;

    #[tokio::test]
    async fn mutation_requests_match_origin_contract() {
        let base = "/v1/origin/repos/acme/web/pulls/7";
        let exchanges = vec![
            Exchange::new("PATCH", base, 200).expect_json(json!({"state":"closed"})).json(json!({})),
            Exchange::new("PATCH", base, 200).expect_json(json!({"title":"New","body":"Text"})).json(json!({})),
            Exchange::new("POST", &format!("{base}/comments"), 200).expect_json(json!({"body":"Hello"})).json(json!({})),
            Exchange::new("PATCH", "/v1/origin/repos/acme/web/pulls/comments/id%2F1", 200).expect_json(json!({"body":"Edited"})).json(json!({})),
            Exchange::new("POST", &format!("{base}/reviews"), 200).expect_json(json!({"verdict":"request_changes","body":"Review","comments":[{"body":"Fix","inline":{"path":"a.rs","side":"left","startLine":4,"endLine":4}}]})).json(json!({})),
            Exchange::new("POST", &format!("{base}/comments"), 200).expect_json(json!({"body":"Reply","threadId":"t/1"})).json(json!({})),
            Exchange::new("PATCH", "/v1/origin/repos/acme/web/pulls/threads/t%2F1", 200).expect_json(json!({"resolved":true})).json(json!({})),
        ];
        let server = ReplayServer::start(exchanges, "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        action(
            &pool,
            &call,
            7,
            json!({"action":"close"}).as_object().unwrap(),
        )
        .await
        .unwrap();
        update(
            &pool,
            &call,
            7,
            json!({"title":"New","body":"Text","baseRefName":"ignored"})
                .as_object()
                .unwrap(),
        )
        .await
        .unwrap();
        comment(&pool, &call, 7, "Hello").await.unwrap();
        update_comment(
            &pool,
            &call,
            json!({"commentId":"id/1","body":"Edited"})
                .as_object()
                .unwrap(),
        )
        .await
        .unwrap();
        review(&pool, &call, 7, json!({"verdict":"request-changes","body":"Review","comments":[{"body":"Fix","path":"a.rs","position":{"kind":"deleted","oldLine":4}}]}).as_object().unwrap()).await.unwrap();
        reply(&pool, &call, 7, "t/1", "Reply").await.unwrap();
        resolution(&pool, &call, "t/1", true).await.unwrap();
        server.finish().unwrap();
    }
    #[tokio::test]
    async fn merge_checks_open_stack_parent_before_post() {
        let pull = |number, state, stack| json!({"number":number,"title":"Change","state":state,"webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature"},"base":{"ref":"main"},"stack":stack});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200)
                    .expect_header("authorization", "Bearer test-token")
                    .json(pull(7, "open", json!({"parentPullRequest":{"number":6}}))),
                Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/6", 200).json(pull(
                    6,
                    "open",
                    Value::Null,
                )),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert!(
            action(
                &pool,
                &call,
                7,
                json!({"action":"merge"}).as_object().unwrap()
            )
            .await
            .is_err()
        );
        server.finish().unwrap();
    }
    #[tokio::test]
    async fn squash_merge_matches_recorded_requests() {
        let server = ReplayServer::start(vec![
            Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200).expect_header("authorization", "Bearer test-token").json(json!({"number":7,"title":"Change","webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature"},"base":{"ref":"main"}})),
            Exchange::new("POST", "/v1/origin/repos/acme/web/pulls/7/merge", 200).expect_header("authorization", "Bearer test-token").expect_json(json!({"mergeMethod":"squash"})).json(json!({})),
        ], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert_eq!(
            action(
                &pool,
                &call,
                7,
                json!({"action":"merge","mergeMethod":"squash"})
                    .as_object()
                    .unwrap()
            )
            .await
            .unwrap(),
            None
        );
        server.finish().unwrap();
    }
    #[tokio::test]
    async fn draft_ready_and_reopen_match_recorded_actions() {
        let base = "/v1/origin/repos/acme/web/pulls/7";
        let server = ReplayServer::start(
            vec![
                Exchange::new("PATCH", base, 200)
                    .expect_json(json!({"draft":true}))
                    .json(json!({})),
                Exchange::new("PATCH", base, 200)
                    .expect_json(json!({"draft":false}))
                    .json(json!({})),
                Exchange::new("PATCH", base, 200)
                    .expect_json(json!({"state":"open"}))
                    .json(json!({})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "acme/web".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        for name in ["draft", "ready", "reopen"] {
            assert!(
                action(&pool, &call, 7, json!({"action":name}).as_object().unwrap())
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        server.finish().unwrap();
    }
    #[test]
    fn parent_number_segments_follow_js_exponent_boundaries() {
        for (value, expected) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
        ] {
            assert_eq!(number_segment(value), expected);
        }
        assert_eq!(number_segment(f64::NAN), "NaN");
    }
}
