//! Forgejo's JSON reads and paging helpers.
use super::{
    super::v1_bridge::{Call, ClientPool, Failure, FailureReason, V1Result},
    http,
};
use crate::forge::native::ForgeMethod;
use serde::de::DeserializeOwned;

/// `readLinked`, `ForgejoPullRequestProvider.ts:144-158`.
pub(super) async fn read_linked<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
) -> V1Result<(T, bool)> {
    let response = http::request(pool, call, ForgeMethod::Get, path, None).await?;
    let next = response.header("link").is_some_and(has_next_link);
    let value = response
        .json()
        .map_err(|_| Failure::new(FailureReason::Failed))?;
    Ok((value, next))
}

/// `read`, `ForgejoPullRequestProvider.ts:159-163`.
pub(super) async fn read<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
) -> V1Result<T> {
    read_linked(pool, call, path).await.map(|(value, _)| value)
}

/// `readArray`, `ForgejoPullRequestProvider.ts:164-165`.
pub(super) async fn read_array<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
) -> V1Result<Vec<T>> {
    let value: Option<Vec<T>> = read(pool, call, path).await?;
    Ok(value.unwrap_or_default())
}

fn has_next_link(link: &str) -> bool {
    // The JS regular expression `/rel="?next"?/i` permits an optional quote on either side.
    let lower = link.to_ascii_lowercase();
    lower.contains("rel=next") || lower.contains("rel=\"next")
}

/// `readPage`, `ForgejoPullRequestProvider.ts:166-188`.
pub(super) async fn read_page<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
    page: usize,
) -> V1Result<(Vec<T>, bool)> {
    let separator = if path.contains('?') { '&' } else { '?' };
    let path = format!("{path}{separator}limit=50&page={page}");
    let response = http::request(pool, call, ForgeMethod::Get, &path, None).await?;
    let more_header = response.header("link").map(has_next_link);
    let rows: Option<Vec<T>> = response
        .json()
        .map_err(|_| Failure::new(FailureReason::Failed))?;
    let rows = rows.unwrap_or_default();
    let more = !rows.is_empty() && more_header.unwrap_or(true);
    Ok((rows, more))
}

/// `page`, `ForgejoPullRequestProvider.ts:190-201`.
pub(super) async fn page<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
    limit: usize,
) -> V1Result<(Vec<T>, bool)> {
    let first = read_page(pool, call, path, 1).await?;
    continue_pages(pool, call, path, limit, first).await
}

/// The rest of a list whose first page (`rows`, whether more follow) was already read. The v1
/// provider reads several lists at once, so every first page goes out before any second page;
/// callers read the first pages, then continue each list, to send requests in that order.
pub(super) async fn continue_pages<T: DeserializeOwned>(
    pool: &ClientPool,
    call: &Call,
    path: &str,
    limit: usize,
    (mut rows, mut more): (Vec<T>, bool),
) -> V1Result<(Vec<T>, bool)> {
    let mut index = 1;
    while rows.len() < limit {
        if !more {
            return Ok((rows, false));
        }
        index += 1;
        let (next, next_more) = read_page(pool, call, path, index).await?;
        rows.extend(next);
        more = next_more;
    }
    Ok((rows, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::Clock;
    use crate::forge::native::{
        ForgeHttpConfig,
        replay::{Exchange, ReplayServer},
    };
    use crate::secrets::SecretValue;
    use serde_json::{Value, json};

    #[tokio::test]
    async fn page_follows_link_and_decodes_null_end() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/items?limit=50&page=1", 200)
                    .expect_header("authorization", "token fixture-token")
                    .header("link", "<https://example.test/items?page=2>; rel=\"next\"")
                    .json(json!([{"id":1}])),
                Exchange::new("GET", "/api/v1/items?limit=50&page=2", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(Value::Null),
            ],
            "fixture-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: server.origin().into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let (items, truncated): (Vec<Value>, _) = page(&pool, &call, "items", 500).await.unwrap();
        assert_eq!(items, vec![json!({"id":1})]);
        assert!(!truncated);
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn malformed_json_is_a_provider_failure() {
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/user", 200)
                    .expect_header("authorization", "token fixture-token")
                    .body_text("{bad"),
            ],
            "fixture-token",
        )
        .await;
        let pool = ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin());
        let call = Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: server.origin().into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert_eq!(
            read::<Value>(&pool, &call, "user").await.err(),
            Some(super::super::super::v1_bridge::V1Error::Provider(
                Failure::new(FailureReason::Failed)
            ))
        );
        server.finish().unwrap();
    }
}
