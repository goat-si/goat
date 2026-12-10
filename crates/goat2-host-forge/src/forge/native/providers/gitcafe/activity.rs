//! GitCafe pull-request activity reads.

use super::{
    json::{Commit, GitCafeComment, Reaction, Review},
    mapping, read,
};
use crate::forge::native::providers::v1_bridge::{
    Call, ClientPool, FailureReason, V1Error, V1Result,
};
use serde_json::{Value, json};

/// `getViewerPermissions`, GitCafePullRequestProvider.ts:1020-1021.
pub(super) async fn permissions(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let pull = read::pull(pool, call, number).await?;
    mapping::to_viewer_permissions(&pull).map_err(|_| read::failed())
}

/// `getChangeRequestActivity`, GitCafePullRequestProvider.ts:983-1019.
pub(super) async fn activity(pool: &ClientPool, call: &Call, number: u32) -> V1Result<Value> {
    let pull = read::pull(pool, call, number).await?;
    let path = read::pull_path(call, number)?;
    let comments = read::pages::<GitCafeComment>(pool, call, &format!("{path}/comments")).await?;
    let reviews = read::pages::<Review>(pool, call, &format!("{path}/reviews")).await?;
    let head = pull["headOid"].as_str();
    let commits = if head.is_some() {
        match read::pages::<Commit>(pool, call, &format!("{path}/commits")).await {
            Err(V1Error::Provider(f)) if f.reason == FailureReason::NotFound => {
                json!({"items":[],"next":null})
            }
            other => other?,
        }
    } else {
        json!({"items":[],"next":null})
    };
    let reactions = match read::pages::<Reaction>(pool, call, &format!("{path}/reactions/")).await {
        Ok(value) => Some(value),
        Err(V1Error::Provider(_)) => None,
        Err(error) => return Err(error),
    };
    let commit_data = json!({"items":commits["items"],"next":commits["next"],"truncated":!commits["next"].is_null(),"headOid":head.unwrap_or("")});
    mapping::to_activity(
        &comments,
        &reviews,
        &commit_data,
        reactions.as_ref(),
        head,
        &call.host,
    )
    .map_err(|_| read::failed())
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
    async fn permissions_read_pull_and_map_its_capabilities() {
        use crate::forge::native::replay::ContractFixture;
        let fixture = ContractFixture::parse(include_str!(
            "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-merge.json"
        ))
        .unwrap();
        let server = ReplayServer::start(vec![fixture.exchanges[0].clone()], "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let call = Call {
            cwd: "/repo".into(),
            host: "git.cafe".into(),
            repository: "acme/web".into(),
            origin: "https://git.cafe".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let actual = permissions(&pool, &call, 7).await.unwrap();
        assert_eq!(
            actual,
            json!({"actions":["draft","close","merge"],"stackRebase":true,"comment":true,"resolve":true,"verdicts":["approve","request-changes","comment"],"requestReviewers":true,"labels":true,"editChangeRequest":true,"updateMethods":[]})
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn activity_reads_pages_and_handles_missing_head() {
        let pull = json!({"id":"p","number":3,"title":"title","state":"open","draft":false,"sourceBranch":"branch","targetBranch":"main","headOid":null,"author":{"kind":"local","actorId":"a","handle":"author","displayName":null,"avatarUrl":null},"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z","version":1,"description":null,"closedAt":null,"mergedAt":null,"sourceRepo":null,"capabilities":{"comment":true,"review":true,"merge":true,"edit":true,"moderate":false}});
        let empty = json!({"items":[],"next":null});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/a/b/pulls/3", 200).json(pull),
                Exchange::new("GET", "/api/repos/a/b/pulls/3/comments?limit=100", 200)
                    .json(empty.clone()),
                Exchange::new("GET", "/api/repos/a/b/pulls/3/reviews?limit=100", 200)
                    .json(empty.clone()),
                Exchange::new("GET", "/api/repos/a/b/pulls/3/reactions/?limit=100", 200)
                    .json(empty),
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
        let result = activity(&pool, &call, 3).await.unwrap();
        assert_eq!(result["comments"], json!([]));
        assert_eq!(result["commits"], json!([]));
        assert_eq!(result["reactions"], json!([]));
        server.finish().unwrap();
    }
}
