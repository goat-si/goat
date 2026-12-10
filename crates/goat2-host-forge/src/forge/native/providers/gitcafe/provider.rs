//! GitCafe implementation of the shared v1 provider interface.

use super::{action, activity, admission, detail, diff, listed, viewer, write};
use crate::forge::native::providers::v1_bridge::{
    Call, ClientPool, ContentsInput, DiffInput, Failure, FailureReason, Optional, ProviderKind,
    V1Provider, V1Result,
};
use crate::forge::{ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;
use async_trait::async_trait;
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub(crate) struct GitCafeProvider {
    pool: ClientPool,
    request_id: Arc<dyn Fn() -> String + Send + Sync>,
}
impl GitCafeProvider {
    pub(crate) fn new(pool: ClientPool) -> Self {
        Self {
            pool,
            request_id: Arc::new(|| uuid::Uuid::new_v4().to_string()),
        }
    }
    #[cfg(test)]
    pub(crate) fn with_request_id(
        pool: ClientPool,
        request_id: Arc<dyn Fn() -> String + Send + Sync>,
    ) -> Self {
        Self { pool, request_id }
    }
}

#[async_trait]
impl V1Provider for GitCafeProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gitcafe
    }
    /// `capabilities`, GitCafePullRequestProvider.ts:27-50.
    fn capabilities(&self) -> Value {
        json!({"diff":true,"comment":true,"actions":["ready","draft","close","reopen","merge","update-branch"],"mergeMethods":["merge","squash","rebase"],"expectedHeadMergeMethods":["merge","squash","rebase"],"updateMethods":["rebase"],"search":true,"stacks":true,"stackActions":true,"reactions":true,"mentions":true,"labels":true,"review":{"inlineComment":false,"reply":true,"resolve":true,"verdicts":["approve","request-changes","comment"]},"reviewers":{"request":true,"listCandidates":true,"searchCandidates":false},"edit":{"changeRequest":true,"comment":true}})
    }
    fn supports(&self, member: Optional) -> bool {
        matches!(
            member,
            Optional::Summary
                | Optional::DiffFilePaths
                | Optional::DiffFileContents
                | Optional::UpdateChangeRequest
                | Optional::UpdateComment
                | Optional::LabelCandidates
                | Optional::SetLabels
        )
    }
    /// `safe`, apps/forge-helper/src/drivers/gitcafe.ts:19-22.
    fn forge_error(&self, failure: Failure, _list: bool) -> ForgeError {
        match failure.reason {
            FailureReason::NotFound => ForgeError::NotFound,
            FailureReason::MissingTool
            | FailureReason::Unauthenticated
            | FailureReason::Forbidden => ForgeError::Unavailable,
            FailureReason::RateLimited => ForgeError::RateLimited {
                retry_at: failure.retry_at,
            },
            _ => ForgeError::Transport,
        }
    }
    /// Port of apps/forge-helper/src/drivers/gitcafe.ts:11-17, hostFor.
    fn admit(
        &self,
        identity: &CredentialIdentity,
        token: &SecretValue,
        host: &str,
        _repository: Option<&str>,
    ) -> Result<String, ForgeError> {
        admission::admit(identity, token, host)
    }
    /// Port of apps/forge-helper/src/drivers/gitcafe.ts:41-50, writePullRequest.
    fn check_link(
        &self,
        origin: &str,
        repository: &str,
        number: u32,
        url: &str,
    ) -> Result<(), ForgeError> {
        admission::check_link(origin, repository, number, url)
    }
    /// Port of apps/forge-helper/src/drivers/gitcafe.ts:53-59, status.
    async fn status(&self, _cwd: &str, call: Option<&Call>) -> V1Result<Value> {
        viewer::status(&self.pool, call).await
    }
    /// Port of GitCafePullRequestProvider.ts:753-759.
    async fn viewer(&self, call: &Call) -> V1Result<String> {
        viewer::viewer(&self.pool, call).await
    }
    /// Port of GitCafePullRequestProvider.ts:871-892.
    async fn summary(&self, call: &Call, number: u32) -> V1Result<Value> {
        detail::summary(&self.pool, call, number).await
    }
    /// Port of GitCafePullRequestProvider.ts:893-978.
    async fn change_request(&self, call: &Call, number: u32) -> V1Result<Value> {
        detail::detail(&self.pool, call, number).await
    }
    /// Port of GitCafePullRequestProvider.ts:983-1019.
    async fn activity(&self, call: &Call, number: u32) -> V1Result<Value> {
        activity::activity(&self.pool, call, number).await
    }
    /// Port of GitCafePullRequestProvider.ts:1020-1021.
    async fn viewer_permissions(
        &self,
        call: &Call,
        number: u32,
        _include_update_branch: bool,
    ) -> V1Result<Value> {
        activity::permissions(&self.pool, call, number).await
    }
    /// Port of GitCafePullRequestProvider.ts:1022-1029.
    async fn diff(&self, call: &Call, input: &DiffInput) -> V1Result<Value> {
        diff::diff(&self.pool, call, input).await
    }
    /// Port of GitCafePullRequestProvider.ts:1030-1039.
    async fn diff_file_paths(
        &self,
        call: &Call,
        number: u32,
        cursor: Option<&str>,
        commit: Option<&str>,
    ) -> V1Result<Value> {
        diff::paths(
            &self.pool,
            call,
            &DiffInput {
                number,
                cursor: cursor.map(str::to_owned),
                commit: commit.map(str::to_owned),
                ..DiffInput::default()
            },
        )
        .await
    }
    /// Port of GitCafePullRequestProvider.ts:1040-1086.
    async fn diff_file_contents(&self, call: &Call, input: &ContentsInput) -> V1Result<Value> {
        diff::contents(&self.pool, call, input).await
    }
    /// Port of GitCafePullRequestProvider.ts:1087-1106.
    async fn run_action(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<Option<Value>> {
        action::run(&self.pool, call, number, input, &*self.request_id).await
    }
    /// Port of GitCafePullRequestProvider.ts:1110-1129.
    async fn update_change_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        write::update_change_request(&self.pool, call, number, input).await
    }
    /// Port of GitCafePullRequestProvider.ts:1130-1141.
    async fn comment(&self, call: &Call, number: u32, body: &str) -> V1Result<()> {
        write::comment(&self.pool, call, number, body).await
    }
    /// Port of GitCafePullRequestProvider.ts:1142-1153.
    async fn update_comment(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        let comment = input
            .get("commentId")
            .and_then(Value::as_str)
            .ok_or_else(super::read::failed)?;
        let body = input
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(super::read::failed)?;
        write::update_comment(&self.pool, call, number, comment, body).await
    }
    /// Port of GitCafePullRequestProvider.ts:1154-1177.
    async fn submit_review(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        write::submit_review(&self.pool, call, number, input, &*self.request_id).await
    }
    /// Port of GitCafePullRequestProvider.ts:1276-1290.
    async fn reply_to_thread(
        &self,
        call: &Call,
        number: u32,
        thread: &str,
        body: &str,
    ) -> V1Result<()> {
        write::reply(&self.pool, call, number, thread, body).await
    }
    /// Port of GitCafePullRequestProvider.ts:1319-1341.
    async fn set_thread_resolution(
        &self,
        call: &Call,
        number: u32,
        thread: &str,
        resolved: bool,
    ) -> V1Result<()> {
        write::resolve(&self.pool, call, number, thread, resolved).await
    }
    /// Port of GitCafePullRequestProvider.ts:1291-1318.
    async fn set_reaction(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        write::reaction(&self.pool, call, number, input).await
    }
    /// Port of GitCafePullRequestProvider.ts:1178-1206.
    async fn reviewer_candidates(
        &self,
        call: &Call,
        number: u32,
        _query: Option<&str>,
    ) -> V1Result<Value> {
        listed::reviewers(&self.pool, call, number).await
    }
    /// Port of GitCafePullRequestProvider.ts:1207-1214.
    async fn set_reviewer_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        listed::set_reviewers(&self.pool, call, number, input).await
    }
    /// Port of GitCafePullRequestProvider.ts:1215-1237.
    async fn label_candidates(&self, call: &Call, number: u32) -> V1Result<Value> {
        listed::labels(&self.pool, call, number).await
    }
    /// Port of GitCafePullRequestProvider.ts:1262-1275.
    async fn set_labels(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        listed::set_labels(&self.pool, call, number, input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::ForgeHttpConfig;
    use crate::forge::native::providers::v1_bridge::Clock;
    use crate::forge::native::replay::{ContractFixture, Exchange, ReplayServer};

    #[test]
    fn default_request_ids_are_random_lowercase_uuid_v4() {
        let provider = GitCafeProvider::new(ClientPool::new(ForgeHttpConfig::default()));
        let first = (provider.request_id)();
        let second = (provider.request_id)();
        let parsed = uuid::Uuid::parse_str(&first).unwrap();
        assert_eq!(parsed.get_version_num(), 4);
        assert_eq!(parsed.hyphenated().to_string(), first);
        assert_ne!(first, second);
    }

    async fn recorded_action_or_failure(text: &str) {
        use crate::forge::native::providers::v1_bridge::V1Error;
        use crate::forge::native::replay::forge_error_code;
        let fixture = ContractFixture::parse(text).unwrap();
        let server = ReplayServer::start(fixture.exchanges, "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let provider = GitCafeProvider::with_request_id(
            pool,
            Arc::new(|| "40404040-4040-4040-8040-404040404040".into()),
        );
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
        let p = fixture.rpc.params.as_object().unwrap();
        if fixture.name.starts_with("pr-run-action-") {
            provider.run_action(&call, 7, p).await.unwrap();
            assert_eq!(fixture.rpc.result, Some(json!({})));
        } else {
            let error = if fixture.name == "pr-comment-500" {
                provider
                    .comment(&call, 7, p["body"].as_str().unwrap())
                    .await
                    .unwrap_err()
            } else {
                provider.summary(&call, 7).await.unwrap_err()
            };
            let error = match error {
                V1Error::Provider(f) => provider.forge_error(f, false),
                V1Error::Forge(e) => e,
            };
            assert_eq!(Some(forge_error_code(&error)), fixture.rpc.error.as_deref());
        }
        server.finish().unwrap();
    }
    macro_rules! action_fixture_test {
        ($name:ident, $fixture:literal) => {
            #[tokio::test]
            async fn $name() {
                recorded_action_or_failure(include_str!($fixture)).await;
            }
        };
    }
    action_fixture_test!(
        recorded_close,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-close.json"
    );
    action_fixture_test!(
        recorded_draft,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-draft.json"
    );
    action_fixture_test!(
        recorded_ready,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-ready.json"
    );
    action_fixture_test!(
        recorded_reopen,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-reopen.json"
    );
    action_fixture_test!(
        recorded_restack,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-update-branch.json"
    );
    action_fixture_test!(
        recorded_unauthorized,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-get-401.json"
    );
    action_fixture_test!(
        recorded_not_found,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-get-404.json"
    );
    action_fixture_test!(
        recorded_rate_limit,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-get-429.json"
    );
    action_fixture_test!(
        recorded_server_error,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-get-500.json"
    );
    action_fixture_test!(
        recorded_malformed,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-get-malformed.json"
    );
    action_fixture_test!(
        recorded_write_failure,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-comment-500.json"
    );

    async fn recorded_read(text: &str) {
        let fixture = ContractFixture::parse(text).unwrap();
        let server = ReplayServer::start(fixture.exchanges, "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let provider = GitCafeProvider::new(pool);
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
        let actual = match fixture.name.as_str() {
            "pr-get-success" => {
                let result = provider.summary(&call, 7).await.unwrap();
                crate::forge::native::providers::v1_bridge::mapping::to_summary(
                    &call.host,
                    &call.repository,
                    7,
                    &result,
                    "2026-01-01T00:00:00.000Z",
                )
                .unwrap()
            }
            "pr-detail-success" => {
                let result = provider.change_request(&call, 7).await.unwrap();
                crate::forge::native::providers::v1_bridge::mapping::to_detail(
                    &call.host,
                    &call.repository,
                    7,
                    &result,
                    "2026-01-01T00:00:00.000Z",
                )
                .unwrap()
            }
            "pr-diff-empty" => provider
                .diff(
                    &call,
                    &DiffInput {
                        number: 7,
                        ..DiffInput::default()
                    },
                )
                .await
                .unwrap(),
            "pr-diff-file-contents-success" => {
                provider
                    .diff_file_paths(&call, 7, None, None)
                    .await
                    .unwrap();
                provider
                    .diff_file_contents(
                        &call,
                        &ContentsInput {
                            number: 7,
                            commit: None,
                            change_type: "change".into(),
                            old_path: "a.txt".into(),
                            new_path: "a.txt".into(),
                        },
                    )
                    .await
                    .unwrap()
            }
            "pr-label-candidates-empty" => provider.label_candidates(&call, 7).await.unwrap(),
            "pr-reviewer-candidates-empty" => {
                provider.reviewer_candidates(&call, 7, None).await.unwrap()
            }
            "pr-timeline-empty" => provider.activity(&call, 7).await.unwrap(),
            _ => unreachable!(),
        };
        server.finish().unwrap();
        assert_eq!(Some(actual), fixture.rpc.result, "{}", fixture.name);
    }

    macro_rules! read_fixture_test {
        ($name:ident, $fixture:literal) => {
            #[tokio::test]
            async fn $name() {
                recorded_read(include_str!($fixture)).await;
            }
        };
    }
    read_fixture_test!(
        recorded_summary,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-get-success.json"
    );
    read_fixture_test!(
        recorded_detail,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-detail-success.json"
    );
    read_fixture_test!(
        recorded_diff,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-diff-empty.json"
    );
    read_fixture_test!(
        recorded_diff_file_contents,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-diff-file-contents-success.json"
    );
    read_fixture_test!(
        recorded_label_candidates,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-label-candidates-empty.json"
    );
    read_fixture_test!(
        recorded_reviewer_candidates,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-reviewer-candidates-empty.json"
    );
    read_fixture_test!(
        recorded_timeline,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-timeline-empty.json"
    );

    async fn recorded_write(text: &str) {
        let fixture = ContractFixture::parse(text).unwrap();
        let server = ReplayServer::start(fixture.exchanges, "test-token").await;
        let pool = ClientPool::new(ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..ForgeHttpConfig::default()
        })
        .with_transport(server.origin());
        let provider = GitCafeProvider::new(pool);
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
        let p = fixture.rpc.params.as_object().unwrap();
        let s = |key: &str| p[key].as_str().unwrap();
        match fixture.name.as_str() {
            "pr-comment-success" => provider.comment(&call, 7, s("body")).await,
            "pr-reply-thread-success" => {
                provider
                    .reply_to_thread(&call, 7, s("threadId"), s("body"))
                    .await
            }
            "pr-update-comment-success" => provider.update_comment(&call, 7, p).await,
            "pr-update-success" => provider.update_change_request(&call, 7, p).await,
            "pr-request-reviewers-success" => provider.set_reviewer_request(&call, 7, p).await,
            "pr-set-labels-success" => provider.set_labels(&call, 7, p).await,
            "pr-set-reaction-success" => provider.set_reaction(&call, 7, p).await,
            "pr-set-thread-resolution-success" => {
                provider
                    .set_thread_resolution(&call, 7, s("threadId"), true)
                    .await
            }
            _ => unreachable!(),
        }
        .unwrap();
        assert_eq!(fixture.rpc.result, Some(json!({})));
        server.finish().unwrap();
    }

    macro_rules! write_fixture_test {
        ($name:ident, $fixture:literal) => {
            #[tokio::test]
            async fn $name() {
                recorded_write(include_str!($fixture)).await;
            }
        };
    }
    write_fixture_test!(
        recorded_comment,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-comment-success.json"
    );
    write_fixture_test!(
        recorded_reply,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-reply-thread-success.json"
    );
    write_fixture_test!(
        recorded_update_comment,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-update-comment-success.json"
    );
    write_fixture_test!(
        recorded_update_pull,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-update-success.json"
    );
    write_fixture_test!(
        recorded_reviewers,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-request-reviewers-success.json"
    );
    write_fixture_test!(
        recorded_labels,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-set-labels-success.json"
    );
    write_fixture_test!(
        recorded_reaction,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-set-reaction-success.json"
    );
    write_fixture_test!(
        recorded_resolution,
        "../../../../../tests/fixtures/forge-contract/gitcafe/pr-set-thread-resolution-success.json"
    );

    #[tokio::test]
    async fn stack_restack_uses_injected_request_id() {
        let fixture = ContractFixture::parse(include_str!(
            "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-merge.json"
        ))
        .unwrap();
        let pull = fixture.exchanges[0].response.json.clone().unwrap();
        let head = pull["headOid"].as_str().unwrap();
        let stack = json!({"stack":{"id":"stack_1","number":8,"revision":2,"landingBase":"main","members":[{"pullRequestNumber":7,"title":"Change","state":"open","draft":false,"sourceBranch":"feature","headOid":head,"position":1}]}});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/repos/acme/web/pulls/7/stack", 200).json(stack),
                Exchange::new("GET", "/api/repos/acme/web/pulls/7", 200).json(pull.clone()),
                Exchange::new("POST", "/api/repos/acme/web/pulls/stacks/8/restack", 200)
                    .expect_json(json!({"expectedRevision":2,"requestId":"fixed"}))
                    .json(json!({"id":"op_1","state":"accepted"})),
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
        let provider = GitCafeProvider::with_request_id(pool, Arc::new(|| "fixed".into()));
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
        let input = json!({"action":"update-branch","stackNumber":8,"expectedStackHeads":[{"number":7,"headSha":head}]});
        assert_eq!(
            provider
                .run_action(&call, 7, input.as_object().unwrap())
                .await
                .unwrap(),
            None
        );
        server.finish().unwrap();
    }

    #[tokio::test]
    async fn recorded_merge_and_review_use_injected_request_id() {
        for (text, merge) in [
            (
                include_str!(
                    "../../../../../tests/fixtures/forge-contract/gitcafe/pr-run-action-merge.json"
                ),
                true,
            ),
            (
                include_str!(
                    "../../../../../tests/fixtures/forge-contract/gitcafe/pr-submit-review-success.json"
                ),
                false,
            ),
        ] {
            let fixture = ContractFixture::parse(text).unwrap();
            let server = ReplayServer::start(fixture.exchanges, "test-token").await;
            let pool = ClientPool::new(ForgeHttpConfig {
                read_retries: 0,
                system_proxy: false,
                ..ForgeHttpConfig::default()
            })
            .with_transport(server.origin());
            let provider = GitCafeProvider::with_request_id(
                pool,
                Arc::new(|| "40404040-4040-4040-8040-404040404040".into()),
            );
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
            let input = fixture.rpc.params.as_object().unwrap();
            if merge {
                assert_eq!(provider.run_action(&call, 7, input).await.unwrap(), None);
            } else {
                provider.submit_review(&call, 7, input).await.unwrap();
            }
            server.finish().unwrap();
        }
    }

    #[test]
    fn capabilities_optional_members_and_failure_mapping_match_driver() {
        let provider = GitCafeProvider::new(ClientPool::new(ForgeHttpConfig::default()));
        assert_eq!(provider.kind(), ProviderKind::Gitcafe);
        assert_eq!(
            provider.capabilities()["actions"],
            json!([
                "ready",
                "draft",
                "close",
                "reopen",
                "merge",
                "update-branch"
            ])
        );
        for member in [
            Optional::Summary,
            Optional::DiffFilePaths,
            Optional::DiffFileContents,
            Optional::UpdateChangeRequest,
            Optional::UpdateComment,
            Optional::LabelCandidates,
            Optional::SetLabels,
        ] {
            assert!(provider.supports(member));
        }
        for member in [Optional::ReviewThreadComments, Optional::RoutingIdentity] {
            assert!(!provider.supports(member));
        }
        assert_eq!(
            provider.forge_error(Failure::new(FailureReason::NotFound), false),
            ForgeError::NotFound
        );
        assert_eq!(
            provider.forge_error(Failure::new(FailureReason::Unauthenticated), false),
            ForgeError::Unavailable
        );
        assert_eq!(
            provider.forge_error(
                Failure {
                    reason: FailureReason::RateLimited,
                    retry_at: Some(42)
                },
                false
            ),
            ForgeError::RateLimited { retry_at: Some(42) }
        );
    }
}
