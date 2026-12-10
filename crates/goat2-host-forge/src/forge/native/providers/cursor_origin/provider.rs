//! `OriginPullRequestProvider.ts:365`: v1 provider implementation and helper driver adapter.
use super::super::v1_bridge::{
    Call, ClientPool, DiffInput, Failure, FailureReason, Optional, ProviderKind, V1Provider,
    V1Result,
};
use super::{activity, detail, diff, driver, reads, writes};
use crate::forge::{ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;
use async_trait::async_trait;
use serde_json::{Map, Value, json};

pub(crate) struct CursorOriginProvider {
    pool: ClientPool,
    program: String,
}
impl CursorOriginProvider {
    pub(crate) fn new(pool: ClientPool) -> Self {
        Self {
            pool,
            program: "origin".into(),
        }
    }
    #[cfg(test)]
    fn with_program(mut self, program: &str) -> Self {
        self.program = program.into();
        self
    }
}
fn unsupported<T>() -> V1Result<T> {
    Err(Failure::new(FailureReason::Failed).into())
}
#[async_trait]
impl V1Provider for CursorOriginProvider {
    /// `OriginPullRequestProvider.ts:367`.
    fn kind(&self) -> ProviderKind {
        ProviderKind::CursorOrigin
    }
    /// `OriginPullRequestProvider.ts:47`.
    fn capabilities(&self) -> Value {
        json!({"diff":true,"comment":true,"actions":["merge","ready","draft","close","reopen"],"mergeMethods":["merge","squash"],"search":false,"reactions":false,"review":{"inlineComment":true,"reply":true,"resolve":true,"verdicts":["comment","approve","request-changes"]},"reviewers":{"request":false,"listCandidates":false},"edit":{"changeRequest":true,"comment":true}})
    }
    /// `OriginPullRequestProvider.ts:367-688`.
    fn supports(&self, member: Optional) -> bool {
        matches!(
            member,
            Optional::Summary | Optional::UpdateChangeRequest | Optional::UpdateComment
        )
    }
    /// `apps/forge-helper/src/drivers/cursor-origin.ts:29`.
    fn forge_error(&self, failure: Failure, _list: bool) -> ForgeError {
        driver::forge_error(failure)
    }
    /// `apps/forge-helper/src/drivers/cursor-origin.ts:13`.
    fn admit(
        &self,
        identity: &CredentialIdentity,
        token: &SecretValue,
        host: &str,
        _repository: Option<&str>,
    ) -> Result<String, ForgeError> {
        driver::admit(identity, token, host)
    }
    /// `apps/forge-helper/src/drivers/cursor-origin.ts:19`.
    fn check_link(
        &self,
        _origin: &str,
        repository: &str,
        number: u32,
        url: &str,
    ) -> Result<(), ForgeError> {
        driver::check_link(repository, number, url)
    }
    /// `apps/forge-helper/src/drivers/cursor-origin.ts:55`.
    async fn status(&self, cwd: &str, _call: Option<&Call>) -> V1Result<Value> {
        Ok(driver::status(&self.program, cwd).await)
    }
    /// `OriginPullRequestProvider.ts:370`.
    async fn viewer(&self, _call: &Call) -> V1Result<String> {
        Err(Failure::new(FailureReason::MissingTool).into())
    }
    /// `OriginPullRequestProvider.ts:377`.
    async fn summary(&self, call: &Call, number: u32) -> V1Result<Value> {
        reads::summary(&self.pool, call, number).await
    }
    /// `OriginPullRequestProvider.ts:407`.
    async fn change_request(&self, call: &Call, number: u32) -> V1Result<Value> {
        detail::detail(&self.pool, call, number).await
    }
    /// `OriginPullRequestProvider.ts:451`.
    async fn activity(&self, call: &Call, number: u32) -> V1Result<Value> {
        activity::activity(&self.pool, call, number).await
    }
    /// `OriginPullRequestProvider.ts:563`.
    async fn viewer_permissions(
        &self,
        _call: &Call,
        _number: u32,
        _include_update_branch: bool,
    ) -> V1Result<Value> {
        Ok(
            json!({"actions":["merge","ready","draft","close","reopen"],"comment":true,"resolve":true,"verdicts":["comment","approve","request-changes"],"requestReviewers":false}),
        )
    }
    /// `OriginPullRequestProvider.ts:566`.
    async fn diff(&self, call: &Call, input: &DiffInput) -> V1Result<Value> {
        diff::diff(&self.pool, call, input).await
    }
    /// `OriginPullRequestProvider.ts:594`.
    async fn run_action(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<Option<Value>> {
        writes::action(&self.pool, call, number, input).await
    }
    /// `OriginPullRequestProvider.ts:627`.
    async fn update_change_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        writes::update(&self.pool, call, number, input).await
    }
    /// `OriginPullRequestProvider.ts:633`.
    async fn comment(&self, call: &Call, number: u32, body: &str) -> V1Result<()> {
        writes::comment(&self.pool, call, number, body).await
    }
    /// `OriginPullRequestProvider.ts:638`.
    async fn update_comment(
        &self,
        call: &Call,
        _number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        writes::update_comment(&self.pool, call, input).await
    }
    /// `OriginPullRequestProvider.ts:647`.
    async fn submit_review(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()> {
        writes::review(&self.pool, call, number, input).await
    }
    /// `OriginPullRequestProvider.ts:673`.
    async fn reply_to_thread(
        &self,
        call: &Call,
        number: u32,
        thread: &str,
        body: &str,
    ) -> V1Result<()> {
        writes::reply(&self.pool, call, number, thread, body).await
    }
    /// `OriginPullRequestProvider.ts:679`.
    async fn set_thread_resolution(
        &self,
        call: &Call,
        _number: u32,
        thread: &str,
        resolved: bool,
    ) -> V1Result<()> {
        writes::resolution(&self.pool, call, thread, resolved).await
    }
    /// `OriginPullRequestProvider.ts:591`.
    async fn set_reaction(
        &self,
        _call: &Call,
        _number: u32,
        _input: &Map<String, Value>,
    ) -> V1Result<()> {
        unsupported()
    }
    /// `OriginPullRequestProvider.ts:584`.
    async fn reviewer_candidates(
        &self,
        _call: &Call,
        _number: u32,
        _query: Option<&str>,
    ) -> V1Result<Value> {
        unsupported()
    }
    /// `OriginPullRequestProvider.ts:586`.
    async fn set_reviewer_request(
        &self,
        _call: &Call,
        _number: u32,
        _input: &Map<String, Value>,
    ) -> V1Result<()> {
        unsupported()
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::v1_bridge::{Clock, V1Error};
    use super::*;
    use crate::forge::native::ForgeHttpConfig;
    #[tokio::test]
    async fn provider_declares_v1_members_and_viewer_refusal() {
        let provider = CursorOriginProvider::new(ClientPool::new(ForgeHttpConfig::default()))
            .with_program("true");
        assert_eq!(provider.kind(), ProviderKind::CursorOrigin);
        assert_eq!(
            provider.capabilities()["mergeMethods"],
            json!(["merge", "squash"])
        );
        for member in [
            Optional::Summary,
            Optional::UpdateChangeRequest,
            Optional::UpdateComment,
        ] {
            assert!(provider.supports(member));
        }
        for member in [
            Optional::ReviewThreadComments,
            Optional::DiffFilePaths,
            Optional::DiffFileContents,
            Optional::RoutingIdentity,
            Optional::LabelCandidates,
            Optional::SetLabels,
        ] {
            assert!(!provider.supports(member));
        }
        let call = Call {
            cwd: ".".into(),
            host: "origin.cursor.com".into(),
            repository: "a/b".into(),
            origin: "https://origin.cursor.com".into(),
            token: SecretValue::new("test-token"),
            identity: None,
            fence: None,
            clock: Clock::default(),
        };
        assert!(matches!(
            provider.viewer(&call).await,
            Err(V1Error::Provider(Failure {
                reason: FailureReason::MissingTool,
                ..
            }))
        ));
        assert_eq!(
            provider.status(".", None).await.unwrap()["status"],
            "available"
        );
        assert_eq!(
            provider.viewer_permissions(&call, 1, false).await.unwrap(),
            json!({"actions":["merge","ready","draft","close","reopen"],"comment":true,"resolve":true,"verdicts":["comment","approve","request-changes"],"requestReviewers":false})
        );
        let input = Map::new();
        assert!(matches!(
            provider.set_reaction(&call, 1, &input).await,
            Err(V1Error::Provider(Failure {
                reason: FailureReason::Failed,
                ..
            }))
        ));
        assert!(matches!(
            provider.set_reviewer_request(&call, 1, &input).await,
            Err(V1Error::Provider(Failure {
                reason: FailureReason::Failed,
                ..
            }))
        ));
        assert!(matches!(
            provider.reviewer_candidates(&call, 1, None).await,
            Err(V1Error::Provider(Failure {
                reason: FailureReason::Failed,
                ..
            }))
        ));
    }
}
