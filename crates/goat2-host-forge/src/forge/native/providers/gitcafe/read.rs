//! Bounded GitCafe pull and page reads.

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{admission, http, json::GitCafePullDetail};
use crate::forge::native::{
    ForgeMethod,
    providers::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Error, V1Result},
};

pub(super) fn failed() -> V1Error {
    Failure::new(FailureReason::Failed).into()
}

/// `pullPath`, GitCafePullRequestProvider.ts:291-292.
pub(super) fn pull_path(call: &Call, number: u32) -> V1Result<String> {
    let base = admission::repository_path(&call.host, &call.repository).ok_or_else(failed)?;
    Ok(format!("{base}/pulls/{number}"))
}

/// `read`, GitCafePullRequestProvider.ts:275-289: validate before retaining the JSON.
pub(super) async fn read<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
) -> V1Result<Value> {
    let value = http::request(pool, call, ForgeMethod::Get, path, None).await?;
    serde_json::from_value::<T>(value.clone()).map_err(|_| failed())?;
    Ok(value)
}

/// `readPull`, GitCafePullRequestProvider.ts:294-297.
pub(super) async fn pull(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    read::<GitCafePullDetail>(pool, call, &pull_path(call, number)?).await
}

/// `readPages`, GitCafePullRequestProvider.ts:344-359, including its ten-page bound.
pub(super) async fn pages<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
) -> V1Result<Value> {
    let mut items = Vec::new();
    let mut next: Option<String> = None;
    for _ in 0..10 {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("limit", "100");
            if let Some(cursor) = &next {
                query.append_pair("after", cursor);
            }
            query.finish()
        };
        let page: Value =
            read::<super::json::Page<T>>(pool, call, &format!("{path}?{query}")).await?;
        // GitCafeCommits adds required envelope fields beyond the common page shape.
        if path.ends_with("/commits") {
            serde_json::from_value::<super::json::GitCafeCommits>(page.clone())
                .map_err(|_| failed())?;
        }
        let batch = page["items"].as_array().ok_or_else(failed)?;
        let empty = batch.is_empty();
        items.extend(batch.iter().cloned());
        let previous = next;
        next = page["next"].as_str().map(str::to_owned);
        if next.is_none() || next == previous || empty {
            break;
        }
    }
    Ok(json!({"items": items, "next": next}))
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
    async fn pages_follow_and_stop_on_repeated_cursor() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/a/b/pulls/1/labels?limit=100", 200)
                    .json(json!({"items":["one"],"next":"x y"})),
                Exchange::new(
                    "GET",
                    "/api/repos/a/b/pulls/1/labels?limit=100&after=x+y",
                    200,
                )
                .json(json!({"items":["two"],"next":"x y"})),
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
        assert_eq!(
            pages::<String>(&pool, &call, "/repos/a/b/pulls/1/labels")
                .await
                .unwrap(),
            json!({"items":["one","two"],"next":"x y"})
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn commit_pages_require_commit_envelope() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/a/b/pulls/1/commits?limit=100", 200)
                    .json(json!({"items":[],"next":null})),
                Exchange::new("GET", "/api/repos/a/b/pulls/1/commits?limit=100", 200)
                    .json(json!({"items":[],"next":null,"headOid":"h","truncated":false})),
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
        assert!(
            pages::<super::super::json::Commit>(&pool, &call, "/repos/a/b/pulls/1/commits")
                .await
                .is_err()
        );
        assert_eq!(
            pages::<super::super::json::Commit>(&pool, &call, "/repos/a/b/pulls/1/commits")
                .await
                .unwrap(),
            json!({"items":[],"next":null})
        );
        server.finish().unwrap();
    }
}
