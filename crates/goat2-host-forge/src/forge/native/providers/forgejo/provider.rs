//! Forgejo provider operations.
use super::super::v1_bridge::{
    Call, ClientPool, ContentsInput, DiffInput, Failure, FailureReason, Optional, ProviderKind,
    V1Provider, V1Result,
};
use super::{
    ForgejoProvider, api,
    branch::encode_component,
    capabilities, driver, http,
    json::{self, PullRequest, User},
};
use crate::forge::native::ForgeMethod;
use crate::forge::{ForgeError, PullRequestListRef, credentials::CredentialIdentity};
use crate::secrets::SecretValue;
use async_trait::async_trait;
use serde_json::Map;
use serde_json::{Value, json};

impl ForgejoProvider {
    pub(crate) fn new(pool: ClientPool) -> Self {
        Self { pool }
    }

    /// `repoPath`, `ForgejoPullRequestProvider.ts:76-77`.
    pub(super) fn repo_path(call: &Call) -> String {
        format!(
            "repos/{}",
            call.repository
                .split('/')
                .map(encode_component)
                .collect::<Vec<_>>()
                .join("/")
        )
    }

    /// `pullPath`, `ForgejoPullRequestProvider.ts:78-79`.
    pub(super) fn pull_path(call: &Call, number: u32) -> String {
        format!("{}/pulls/{number}", Self::repo_path(call))
    }

    /// `issuePath`, `ForgejoPullRequestProvider.ts:80-81`.
    pub(super) fn issue_path(call: &Call, number: u32) -> String {
        format!("{}/issues/{number}", Self::repo_path(call))
    }

    /// `getPull`, `ForgejoPullRequestProvider.ts:202-211`.
    pub(super) async fn get_pull(&self, call: &Call, number: u32) -> V1Result<PullRequest> {
        api::read(&self.pool, call, &Self::pull_path(call, number)).await
    }

    /// `getViewer`, `ForgejoPullRequestProvider.ts:214-219`.
    pub(super) async fn get_viewer(&self, call: &Call) -> V1Result<String> {
        let user: User = api::read(&self.pool, call, "user").await?;
        Ok(user.login)
    }

    /// `getChangeRequestSummary`, `ForgejoPullRequestProvider.ts:370`.
    pub(super) async fn get_summary(&self, call: &Call, number: u32) -> V1Result<Value> {
        Ok(json::change_request(&self.get_pull(call, number).await?))
    }

    /// `getDiff`, `ForgejoPullRequestProvider.ts:481-493`.
    pub(super) async fn get_diff(&self, call: &Call, input: &DiffInput) -> V1Result<Value> {
        let path = match &input.commit {
            Some(commit) if !commit.is_empty() => format!(
                "{}/git/commits/{}.diff",
                Self::repo_path(call),
                encode_component(commit)
            ),
            _ => format!("{}.diff", Self::pull_path(call, input.number)),
        };
        let response = http::request(&self.pool, call, ForgeMethod::Get, &path, None).await?;
        let patch = std::str::from_utf8(response.body())
            .map_err(|_| Failure::new(FailureReason::Failed))?;
        Ok(json!({"patch":patch,"truncated":false,"nextCursor":null}))
    }
}

#[async_trait]
impl V1Provider for ForgejoProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Forgejo
    }
    fn capabilities(&self) -> Value {
        capabilities::capabilities()
    }
    fn supports(&self, member: Optional) -> bool {
        matches!(
            member,
            Optional::Summary
                | Optional::DiffFileContents
                | Optional::UpdateChangeRequest
                | Optional::UpdateComment
                | Optional::LabelCandidates
                | Optional::SetLabels
        )
    }
    fn forge_error(&self, failure: Failure, list: bool) -> ForgeError {
        driver::forge_error(failure, list)
    }
    fn admit(
        &self,
        identity: &CredentialIdentity,
        token: &SecretValue,
        host: &str,
        repository: Option<&str>,
    ) -> Result<String, ForgeError> {
        driver::admit(identity, token, host, repository)
    }
    fn check_link(
        &self,
        origin: &str,
        repository: &str,
        number: u32,
        url: &str,
    ) -> Result<(), ForgeError> {
        driver::check_link(origin, repository, number, url)
    }
    async fn status(&self, _cwd: &str, call: Option<&Call>) -> V1Result<Value> {
        self.status_probe(call).await
    }
    async fn viewer(&self, call: &Call) -> V1Result<String> {
        self.get_viewer(call).await
    }
    async fn summary(&self, call: &Call, number: u32) -> V1Result<Value> {
        self.get_summary(call, number).await
    }
    async fn change_request(&self, call: &Call, number: u32) -> V1Result<Value> {
        self.detail_read(call, number).await
    }
    async fn activity(&self, call: &Call, number: u32) -> V1Result<Value> {
        self.activity_read(call, number).await
    }
    async fn viewer_permissions(
        &self,
        call: &Call,
        number: u32,
        _include_update_branch: bool,
    ) -> V1Result<Value> {
        self.permissions(call, number).await
    }
    async fn diff(&self, call: &Call, input: &DiffInput) -> V1Result<Value> {
        self.get_diff(call, input).await
    }
    async fn diff_file_contents(&self, call: &Call, input: &ContentsInput) -> V1Result<Value> {
        self.contents_read(call, input).await
    }
    async fn run_action(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<Option<Value>> {
        self.action(call, number, input).await
    }
    async fn update_change_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        self.update_pr(call, number, input).await
    }
    async fn comment(&self, call: &Call, number: u32, body: &str) -> V1Result<()> {
        self.add_comment(call, number, body).await
    }
    async fn update_comment(
        &self,
        call: &Call,
        _number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        self.edit_comment(call, input).await
    }
    async fn submit_review(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        self.review(call, number, input).await
    }
    async fn reply_to_thread(
        &self,
        _call: &Call,
        _number: u32,
        _thread_id: &str,
        _body: &str,
    ) -> V1Result<()> {
        Err(Failure::new(FailureReason::Failed).into())
    }
    async fn set_thread_resolution(
        &self,
        _call: &Call,
        _number: u32,
        _thread_id: &str,
        _resolved: bool,
    ) -> V1Result<()> {
        Err(Failure::new(FailureReason::Failed).into())
    }
    async fn set_reaction(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        self.reaction(call, number, input).await
    }
    async fn reviewer_candidates(
        &self,
        call: &Call,
        number: u32,
        _query: Option<&str>,
    ) -> V1Result<Value> {
        self.reviewers(call, number).await
    }
    async fn set_reviewer_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        self.reviewer_request(call, number, input).await
    }
    async fn label_candidates(&self, call: &Call, number: u32) -> V1Result<Value> {
        self.labels(call, number).await
    }
    async fn set_labels(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        self.set_labels_read(call, number, input).await
    }
    async fn list(
        &self,
        call: &Call,
        request: &PullRequestListRef,
        scope_id: &str,
    ) -> Result<Value, ForgeError> {
        self.list_reads(call, request, scope_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::{
        ForgeHttpConfig,
        providers::v1_bridge::Clock,
        replay::{Exchange, ReplayServer},
    };

    #[tokio::test]
    async fn reads_match_recorded_helper_contracts() {
        use crate::forge::native::{
            providers::v1_bridge::{V1Error, mapping},
            replay::{ContractFixture, run_contract},
        };
        for recorded in [
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-get-success.json"
            ),
            include_str!("../../../../../tests/fixtures/forge-contract/forgejo/pr-get-401.json"),
            include_str!("../../../../../tests/fixtures/forge-contract/forgejo/pr-get-404.json"),
            include_str!("../../../../../tests/fixtures/forge-contract/forgejo/pr-get-429.json"),
            include_str!("../../../../../tests/fixtures/forge-contract/forgejo/pr-get-500.json"),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-get-malformed.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-detail-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-timeline-empty.json"
            ),
        ] {
            let fixture = ContractFixture::parse(recorded).unwrap();
            let detail = fixture.rpc.method == "pr.detail";
            let timeline = fixture.rpc.method == "pr.timeline";
            run_contract(&fixture, "fixture-token", move |target| async move {
                let config = ForgeHttpConfig {
                    read_retries: 0,
                    ..ForgeHttpConfig::default()
                };
                let provider =
                    ForgejoProvider::new(ClientPool::new(config).with_transport(&target.origin));
                let call = Call {
                    cwd: "/repo".into(),
                    host: "forgejo.example".into(),
                    repository: "acme/web".into(),
                    origin: "https://forgejo.example".into(),
                    token: target.token,
                    identity: None,
                    fence: None,
                    clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
                };
                let result = if timeline {
                    provider.activity(&call, 7).await
                } else if detail {
                    provider.change_request(&call, 7).await
                } else {
                    provider.summary(&call, 7).await
                };
                let value = result.map_err(|error| match error {
                    V1Error::Provider(failure) => provider.forge_error(failure, false),
                    V1Error::Forge(error) => error,
                })?;
                if timeline {
                    return Ok(value);
                }
                driver::check_link(
                    &call.origin,
                    &call.repository,
                    7,
                    value["url"].as_str().unwrap_or(""),
                )?;
                if detail {
                    mapping::to_detail(&call.host, &call.repository, 7, &value, &call.now_iso())
                } else {
                    mapping::to_summary(&call.host, &call.repository, 7, &value, &call.now_iso())
                }
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn diff_matches_recorded_helper_contracts() {
        use crate::forge::native::{
            providers::v1_bridge::V1Error,
            replay::{ContractFixture, run_contract},
        };
        for recorded in [
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-diff-success.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-diff-commit.json"
            ),
            include_str!(
                "../../../../../tests/fixtures/forge-contract/forgejo/pr-diff-file-contents-success.json"
            ),
        ] {
            let mut fixture = ContractFixture::parse(recorded).unwrap();
            let commit_diff = fixture.name == "pr-diff-commit";
            // The helper resolves abbreviated commit IDs before invoking the provider. Replay
            // only the provider's final exchange here; the lead owns that bridge resolution.
            if commit_diff {
                fixture.exchanges.drain(..6);
            }
            let contents = fixture.rpc.method == "pr.diff_file_contents";
            run_contract(&fixture, "fixture-token", move |target| async move {
                let provider = ForgejoProvider::new(
                    ClientPool::new(ForgeHttpConfig::default()).with_transport(&target.origin),
                );
                let call = Call {
                    cwd: "/repo".into(),
                    host: "forgejo.example".into(),
                    repository: "acme/web".into(),
                    origin: "https://forgejo.example".into(),
                    token: target.token,
                    identity: None,
                    fence: None,
                    clock: Clock::fixed("2026-01-01T00:00:00.000Z"),
                };
                let commit = target
                    .params
                    .get("commit")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .map(|value| {
                        if commit_diff {
                            "0123456789abcdef0123456789abcdef01234567".to_owned()
                        } else {
                            value
                        }
                    });
                let convert = |error| match error {
                    V1Error::Provider(failure) => provider.forge_error(failure, false),
                    V1Error::Forge(error) => error,
                };
                let diff = provider
                    .diff(
                        &call,
                        &DiffInput {
                            number: 7,
                            commit: commit.clone(),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(convert)?;
                if contents {
                    provider
                        .diff_file_contents(
                            &call,
                            &ContentsInput {
                                number: 7,
                                commit,
                                change_type: target.params["changeType"].as_str().unwrap().into(),
                                old_path: target.params["oldPath"].as_str().unwrap().into(),
                                new_path: target.params["newPath"].as_str().unwrap().into(),
                            },
                        )
                        .await
                        .map_err(convert)
                } else {
                    Ok(diff)
                }
            })
            .await
            .unwrap();
        }
    }

    #[test]
    fn optional_members_match_forgejo_v1_surface() {
        let provider = ForgejoProvider::new(ClientPool::new(ForgeHttpConfig::default()));
        for member in [
            Optional::Summary,
            Optional::DiffFileContents,
            Optional::UpdateChangeRequest,
            Optional::UpdateComment,
            Optional::LabelCandidates,
            Optional::SetLabels,
        ] {
            assert!(provider.supports(member));
        }
        for member in [
            Optional::ReviewThreadComments,
            Optional::DiffFilePaths,
            Optional::RoutingIdentity,
        ] {
            assert!(!provider.supports(member));
        }
        assert_eq!(provider.kind(), ProviderKind::Forgejo);
        assert_eq!(provider.capabilities()["review"]["reply"], false);
    }

    #[tokio::test]
    async fn unsupported_review_thread_mutations_fail_without_a_request() {
        let provider = ForgejoProvider::new(ClientPool::new(ForgeHttpConfig::default()));
        let call = Call {
            cwd: "/".into(),
            host: "example.test".into(),
            repository: "o/r".into(),
            origin: "https://example.test".into(),
            token: SecretValue::new("fixture-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        let expected =
            super::super::super::v1_bridge::V1Error::Provider(Failure::new(FailureReason::Failed));
        assert_eq!(
            provider.reply_to_thread(&call, 7, "thread", "text").await,
            Err(expected)
        );
        assert_eq!(
            provider
                .set_thread_resolution(&call, 7, "thread", true)
                .await,
            Err(expected)
        );
    }

    #[tokio::test]
    async fn trait_viewer_summary_and_diff_use_recorded_requests() {
        let pull = json!({"number":7,"title":"work","body":null,"html_url":"https://example.test/o/r/pulls/7","user":null,"state":"open","merged":false,"head":{"ref":"topic","sha":"head","repo":null},"base":{"ref":"main","sha":"base","repo":null},"created_at":"date","updated_at":"date","closed_at":null,"merged_at":null,"labels":null});
        let server = ReplayServer::start(
            vec![
                Exchange::new("GET", "/api/v1/user", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(json!({"login":"alice"})),
                Exchange::new("GET", "/api/v1/repos/o/r/pulls/7", 200)
                    .expect_header("authorization", "token fixture-token")
                    .json(pull),
                Exchange::new("GET", "/api/v1/repos/o/r/pulls/7.diff", 200)
                    .expect_header("authorization", "token fixture-token")
                    .body_text("patch"),
            ],
            "fixture-token",
        )
        .await;
        let provider = ForgejoProvider::new(
            ClientPool::new(ForgeHttpConfig::default()).with_transport(server.origin()),
        );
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
        assert_eq!(provider.viewer(&call).await.unwrap(), "alice");
        assert_eq!(provider.summary(&call, 7).await.unwrap()["number"], 7);
        assert_eq!(
            provider
                .diff(
                    &call,
                    &DiffInput {
                        number: 7,
                        ..Default::default()
                    }
                )
                .await
                .unwrap()["patch"],
            "patch"
        );
        server.finish().unwrap();
    }
}
