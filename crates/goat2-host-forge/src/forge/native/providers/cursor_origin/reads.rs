//! Cursor Origin pull request reads.

use super::super::v1_bridge::{Call, ClientPool, V1Result};
use super::{model, paths, transport};
use crate::forge::native::ForgeMethod;
use serde_json::{Value, json};

/// `OriginPullRequestProvider.ts:123`: fetch and decode a pull request.
pub(super) async fn pull(pool: &ClientPool, call: &Call, number: u32) -> V1Result<model::Pull> {
    transport::api(
        pool,
        call,
        ForgeMethod::Get,
        &paths::pull(&call.repository, number, ""),
        None,
    )
    .await
}

/// `OriginPullRequestProvider.ts:365`: summary needs only one upstream read.
pub(super) async fn summary(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let pull = pull(pool, call, number).await?;
    let detail = model::change_request(&pull);
    let mut summary = serde_json::Map::new();
    for key in [
        "number",
        "title",
        "url",
        "headBranch",
        "baseBranch",
        "state",
        "isDraft",
        "closedAt",
        "mergedAt",
        "updatedAt",
        "author",
        "additions",
        "deletions",
    ] {
        if let Some(value) = detail.get(key) {
            summary.insert(key.to_owned(), value.clone());
        }
    }
    summary.insert(
        "changedFiles".into(),
        pull.changed_files
            .as_ref()
            .map(model::Int64::value)
            .unwrap_or_else(|| json!(0)),
    );
    Ok(Value::Object(summary))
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
    async fn summary_decodes_recorded_pull() {
        let server = ReplayServer::start(vec![Exchange::new("GET", "/v1/origin/repos/acme/web/pulls/7", 200)
            .expect_header("authorization", "Bearer test-token")
            .json(json!({"number":7,"title":"Change","state":"open","body":"Body","webUrl":"https://cursor.com/codebase/acme/web/pull/7","head":{"ref":"feature","sha":"head"},"base":{"ref":"main","sha":"base"},"author":{"user":{"handle":"alice"}},"updatedAt":"2026-01-01T00:00:00Z"}))], "test-token").await;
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
        let value = summary(&pool, &call, 7).await.unwrap();
        assert_eq!(
            value,
            json!({"number":7,"title":"Change","url":"https://cursor.com/codebase/acme/web/pull/7","headBranch":"feature","baseBranch":"main","state":"open","isDraft":false,"closedAt":null,"mergedAt":null,"updatedAt":"2026-01-01T00:00:00Z","author":{"login":"alice","name":null,"avatarUrl":null},"additions":0,"deletions":0,"changedFiles":0})
        );
        server.finish().unwrap();
    }
}
