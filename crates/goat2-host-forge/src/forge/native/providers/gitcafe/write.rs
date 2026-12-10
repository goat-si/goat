//! Versioned GitCafe comment writes.

use serde_json::{Map, Value, json};

use super::{http, read};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, V1Result},
};

fn id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn written(value: &Value) -> V1Result<()> {
    value
        .get("id")
        .and_then(Value::as_str)
        .filter(|v| id(v))
        .ok_or_else(read::failed)?;
    Ok(())
}

/// `comment`, GitCafePullRequestProvider.ts:1130-1141.
pub(super) async fn comment(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    body: &str,
) -> V1Result<()> {
    let path = format!("{}/comments/", read::pull_path(call, number)?);
    written(
        &http::request(
            pool,
            call,
            ForgeMethod::Post,
            &path,
            Some(json!({"body": body})),
        )
        .await?,
    )
}

/// `replyToThread`, GitCafePullRequestProvider.ts:1276-1290.
pub(super) async fn reply(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    thread: &str,
    body: &str,
) -> V1Result<()> {
    if !id(thread) {
        return Err(read::failed());
    }
    let path = format!(
        "{}/comments/{thread}/replies",
        read::pull_path(call, number)?
    );
    written(
        &http::request(
            pool,
            call,
            ForgeMethod::Post,
            &path,
            Some(json!({"body": body})),
        )
        .await?,
    )
}

/// `updateComment`, GitCafePullRequestProvider.ts:1142-1153.
pub(super) async fn update_comment(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    comment: &str,
    body: &str,
) -> V1Result<()> {
    if !id(comment) {
        return Err(read::failed());
    }
    let path = format!("{}/comments/{comment}", read::pull_path(call, number)?);
    let detail = http::request(
        pool,
        call,
        ForgeMethod::Get,
        &format!("{path}/detail"),
        None,
    )
    .await?;
    written(&detail)?;
    let version = detail
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(read::failed)?;
    written(
        &http::request(
            pool,
            call,
            ForgeMethod::Patch,
            &path,
            Some(json!({"body":body,"expectedVersion":version})),
        )
        .await?,
    )
}

/// `updateChangeRequest`, GitCafePullRequestProvider.ts:1107-1129.
pub(super) async fn update_change_request(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
) -> V1Result<()> {
    let pull = read::pull(pool, call, number).await?;
    let version = pull["version"].as_u64().ok_or_else(read::failed)?;
    let mut body = Map::new();
    body.insert("expectedVersion".into(), json!(version));
    if let Some(title) = input.get("title") {
        body.insert("title".into(), title.clone());
    }
    if let Some(description) = input.get("body") {
        body.insert("description".into(), description.clone());
    }
    let response = http::request(
        pool,
        call,
        ForgeMethod::Patch,
        &read::pull_path(call, number)?,
        Some(Value::Object(body)),
    )
    .await?;
    response
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(read::failed)?;
    Ok(())
}

/// `submitReview`, GitCafePullRequestProvider.ts:1154-1178.
pub(super) async fn submit_review(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
    request_id: &(dyn Fn() -> String + Send + Sync),
) -> V1Result<()> {
    if !input
        .get("comments")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return Err(read::failed());
    }
    let pull = read::pull(pool, call, number).await?;
    let head = pull["headOid"].as_str().ok_or_else(read::failed)?;
    let version = pull["version"].as_u64().ok_or_else(read::failed)?;
    let verdict = input
        .get("verdict")
        .and_then(Value::as_str)
        .ok_or_else(read::failed)?;
    let verdict = if verdict == "request-changes" {
        "request_changes"
    } else {
        verdict
    };
    let body = input
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(read::failed)?;
    let mut payload = json!({"verdict":verdict,"commitOid":input.get("expectedHeadSha").and_then(Value::as_str).unwrap_or(head),"expectedVersion":version,"requestId":request_id()});
    if !body.is_empty() {
        payload["body"] = json!(body);
    }
    let response = http::request(
        pool,
        call,
        ForgeMethod::Post,
        &format!("{}/reviews", read::pull_path(call, number)?),
        Some(payload),
    )
    .await?;
    written(&response)
}

/// `setThreadResolution`, GitCafePullRequestProvider.ts:1319-1341.
pub(super) async fn resolve(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    thread: &str,
    resolved: bool,
) -> V1Result<()> {
    let path = read::pull_path(call, number)?;
    let comments =
        read::pages::<super::json::GitCafeComment>(pool, call, &format!("{path}/comments")).await?;
    let root = comments["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|c| c["id"] == thread && c["threadId"] == thread)
        })
        .ok_or_else(read::failed)?;
    let root_id = root["id"]
        .as_str()
        .filter(|v| id(v))
        .ok_or_else(read::failed)?;
    let version = root["version"].as_u64().ok_or_else(read::failed)?;
    if resolved != root["resolvedAt"].is_null() {
        return Ok(());
    }
    let verb = if resolved { "resolve" } else { "unresolve" };
    let response = http::request(
        pool,
        call,
        ForgeMethod::Post,
        &format!("{path}/comments/{root_id}/{verb}"),
        Some(json!({"expectedVersion":version})),
    )
    .await?;
    written(&response)
}

/// `setReaction`, GitCafePullRequestProvider.ts:1291-1318.
pub(super) async fn reaction(
    pool: &ClientPool,
    call: &Call,
    number: u32,
    input: &Map<String, Value>,
) -> V1Result<()> {
    let path = format!("{}/reactions/", read::pull_path(call, number)?);
    let content = input
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(read::failed)?;
    let emoji = match content {
        "thumbs-up" => "👍",
        "thumbs-down" => "👎",
        "laugh" => "😄",
        "hooray" => "🎉",
        "confused" => "😕",
        "heart" => "❤️",
        "rocket" => "🚀",
        "eyes" => "👀",
        _ => return Err(read::failed()),
    };
    let reacted = input
        .get("reacted")
        .and_then(Value::as_bool)
        .ok_or_else(read::failed)?;
    let (kind, subject) = match input.get("subjectId").and_then(Value::as_str) {
        Some(subject) => ("pull_request_comment", subject.to_owned()),
        None => (
            "pull_request",
            read::pull(pool, call, number).await?["id"]
                .as_str()
                .ok_or_else(read::failed)?
                .to_owned(),
        ),
    };
    let reactions = read::pages::<super::json::Reaction>(pool, call, &path).await?;
    let mine = reactions["items"]
        .as_array()
        .ok_or_else(read::failed)?
        .iter()
        .find(|item| {
            item["subject"]["kind"] == kind
                && item["subject"]["id"] == subject
                && item["emoji"]["kind"] == "unicode"
                && item["emoji"]["value"]
                    .as_str()
                    .and_then(super::mapping::reaction_content)
                    == Some(content)
        })
        .and_then(|item| item["viewerReactionId"].as_str());
    if reacted == mine.is_some() {
        return Ok(());
    }
    if reacted {
        http::request_raw(pool, call, ForgeMethod::Post, &path, Some(json!({"subject":{"kind":kind,"id":subject},"emoji":{"kind":"unicode","value":emoji}}))).await?;
    } else if let Some(mine) = mine {
        if !id(mine) {
            return Err(read::failed());
        }
        http::request_raw(
            pool,
            call,
            ForgeMethod::Delete,
            &format!("{path}{mine}"),
            None,
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        providers::v1_bridge::Clock,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;
    #[tokio::test]
    async fn comment_reply_and_update_use_correct_requests() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("POST", "/api/repos/a/b/pulls/3/comments/", 200)
                    .expect_json(json!({"body":"hi"}))
                    .json(json!({"id":"c1"})),
                Exchange::new("POST", "/api/repos/a/b/pulls/3/comments/c1/replies", 200)
                    .expect_json(json!({"body":"reply"}))
                    .json(json!({"id":"c2"})),
                Exchange::new("GET", "/api/repos/a/b/pulls/3/comments/c1/detail", 200)
                    .json(json!({"id":"c1","version":7})),
                Exchange::new("PATCH", "/api/repos/a/b/pulls/3/comments/c1", 200)
                    .expect_json(json!({"body":"edited","expectedVersion":7}))
                    .json(json!({"id":"c1"})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        comment(&pool, &call, 3, "hi").await.unwrap();
        reply(&pool, &call, 3, "c1", "reply").await.unwrap();
        update_comment(&pool, &call, 3, "c1", "edited")
            .await
            .unwrap();
        assert!(reply(&pool, &call, 3, "../escape", "bad").await.is_err());
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn reactions_add_and_remove_only_when_state_changes() {
        let base = "/api/repos/a/b/pulls/3/reactions/";
        let existing = json!({"subject":{"kind":"pull_request_comment","id":"c"},"emoji":{"kind":"unicode","value":"👍"},"count":1,"viewerReactionId":"r1","reactors":[]});
        let server=ReplayServer::start(vec![
            Exchange::new("GET",&format!("{base}?limit=100"),200).json(json!({"items":[],"next":null})),
            Exchange::new("POST",base,204).expect_json(json!({"subject":{"kind":"pull_request_comment","id":"c"},"emoji":{"kind":"unicode","value":"👍"}})),
            Exchange::new("GET",&format!("{base}?limit=100"),200).json(json!({"items":[existing],"next":null})),
            Exchange::new("DELETE",&format!("{base}r1"),204),
        ],"test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let add = json!({"subjectId":"c","content":"thumbs-up","reacted":true});
        let remove = json!({"subjectId":"c","content":"thumbs-up","reacted":false});
        reaction(&pool, &call, 3, add.as_object().unwrap())
            .await
            .unwrap();
        reaction(&pool, &call, 3, remove.as_object().unwrap())
            .await
            .unwrap();
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn resolution_uses_root_version_and_skips_when_unchanged() {
        let comment = json!({"id":"root","threadId":"root","version":4,"author":{"kind":"local","actorId":"a","handle":"author","displayName":null,"avatarUrl":null},"body":"hi","createdAt":"time","path":"a","line":1,"side":"right","commitOid":"head","resolvedAt":null});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/a/b/pulls/3/comments?limit=100", 200)
                    .json(json!({"items":[comment.clone()],"next":null})),
                Exchange::new("POST", "/api/repos/a/b/pulls/3/comments/root/resolve", 200)
                    .expect_json(json!({"expectedVersion":4}))
                    .json(json!({"id":"root"})),
                Exchange::new("GET", "/api/repos/a/b/pulls/3/comments?limit=100", 200)
                    .json(json!({"items":[comment],"next":null})),
            ],
            "test-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        resolve(&pool, &call, 3, "root", true).await.unwrap();
        resolve(&pool, &call, 3, "root", false).await.unwrap();
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn submit_review_rejects_inline_comments_without_a_request() {
        let server = ReplayServer::start(vec![], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: String::new(),
            host: "git.cafe".into(),
            repository: "a/b".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let input = json!({"verdict":"comment","body":"","comments":[{"body":"inline"}]});
        assert!(
            submit_review(&pool, &call, 3, input.as_object().unwrap(), &|| "id".into())
                .await
                .is_err()
        );
        server.finish().unwrap();
    }
}
