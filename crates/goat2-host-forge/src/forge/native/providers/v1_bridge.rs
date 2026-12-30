//! Forgejo/Gitea, GitCafe and Cursor Origin adapt v1 `PullRequestProviderApi`
//! (`packages/v1/source-control-*/src/server/*PullRequestProvider.ts`) via [V1Provider]. The
//! bridge shares the read, write, DTO, cursor, framing and validation rules from
//! `apps/forge-helper/src/` across the three drivers. Every upstream request goes through
//! [Call::send] under the admitted credential and dispatch fence.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use serde_json::{Map, Value};

use super::super::{ForgeHttpClient, ForgeHttpConfig, ForgeHttpError, ForgeRequest, ForgeResponse};
use crate::forge::{
    DispatchFence, ForgeError, PullRequestListRef, credentials::CredentialIdentity,
};
use crate::secrets::SecretValue;

pub(super) mod admission;
pub(super) mod backend;
pub(super) mod checkout;
pub(super) mod contents;
#[cfg(test)]
pub(crate) mod contract;
pub(super) mod credential_guard;
pub(super) mod diff;
pub(super) mod diff_frame;
pub(super) mod hold;
pub(super) mod list_answer;
pub(super) mod list_cursor;
pub(super) mod list_scope;
pub(super) mod mapping;
pub(super) mod timeline;
pub(super) mod write_results;
pub(super) mod write_rules;
pub(super) mod write_scope;
pub(super) mod writes;

/// The v1 provider kinds this bridge serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProviderKind {
    Forgejo,
    Gitcafe,
    CursorOrigin,
}

impl ProviderKind {
    /// The v1 `SourceControlProviderKind` and credential provider slug.
    pub(crate) fn slug(self) -> &'static str {
        match self {
            Self::Forgejo => "forgejo",
            Self::Gitcafe => "gitcafe",
            Self::CursorOrigin => "cursor-origin",
        }
    }
}

/// v1 `PullRequestProviderError.reason` (`source-control-core/src/server/PullRequestProvider.ts:52-62`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureReason {
    MissingTool,
    Unauthenticated,
    Forbidden,
    RateLimited,
    NotFound,
    Failed,
}

/// A v1 provider failure: its reason and, for a rate limit, when to retry (epoch milliseconds).
/// Never carries provider text, URLs or tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub reason: FailureReason,
    pub retry_at: Option<u64>,
}

impl Failure {
    pub(crate) fn new(reason: FailureReason) -> Self {
        Self {
            reason,
            retry_at: None,
        }
    }
}

/// [V1Provider::forge_error] maps provider failures. Driver and bridge errors such as
/// `bad_request` or a fence refusal pass through directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum V1Error {
    Provider(Failure),
    Forge(ForgeError),
}

impl From<ForgeError> for V1Error {
    fn from(error: ForgeError) -> Self {
        Self::Forge(error)
    }
}

impl From<Failure> for V1Error {
    fn from(failure: Failure) -> Self {
        Self::Provider(failure)
    }
}

pub(crate) type V1Result<T> = Result<T, V1Error>;

/// Optional `PullRequestProviderApi` methods checked via [V1Provider::supports] before use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Optional {
    /// `getChangeRequestSummary`: without it `pr.get` is unavailable.
    Summary,
    /// `getReviewThreadComments`: without it the timeline keeps each thread as read.
    ReviewThreadComments,
    /// `getDiffFilePaths`: without it contents lookup parses paths out of `getDiff` patches.
    DiffFilePaths,
    /// `getDiffFileContents`.
    DiffFileContents,
    /// `getRoutingIdentity`.
    RoutingIdentity,
    UpdateChangeRequest,
    UpdateComment,
    /// `listLabelCandidates`.
    LabelCandidates,
    SetLabels,
}

/// v1 `getDiff` input (`PullRequestProvider.ts` `getDiff`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiffInput {
    pub number: u32,
    pub cursor: Option<String>,
    pub commit: Option<String>,
    pub path: Option<String>,
    /// `(baseSha, headSha)`.
    pub revision: Option<(Option<String>, String)>,
}

/// v1 `getDiffFileContents` input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContentsInput {
    pub number: u32,
    pub commit: Option<String>,
    /// `change`, `rename-pure`, `rename-changed`, `new` or `deleted`.
    pub change_type: String,
    pub old_path: String,
    pub new_path: String,
}

/// One admitted provider call: the request's repository and the credential snapshot it runs under.
/// `identity` and `fence` are absent only for the Forgejo token account probe
/// ([NativeForgeBackend::token_account]), which runs with a bare token before it is stored.
#[derive(Clone)]
pub(crate) struct Call {
    /// The requested host as the driver admitted it (GitCafe normalizes it).
    pub host: String,
    /// `owner/repo`; empty for a provider status probe.
    pub repository: String,
    /// The credential's origin (`scheme://host[:port]`).
    pub origin: String,
    pub token: SecretValue,
    pub identity: Option<CredentialIdentity>,
    pub fence: Option<DispatchFence>,
    pub clock: Clock,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Call")
            .field("host", &self.host)
            .field("repository", &self.repository)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Call {
    /// A revoked or rotated credential fails the fence before dispatch (outer error). The
    /// provider maps the inner transport result using its v1 rules.
    pub(crate) async fn send(
        &self,
        client: &ForgeHttpClient,
        request: ForgeRequest,
    ) -> Result<Result<ForgeResponse, ForgeHttpError>, ForgeError> {
        if let Some(fence) = &self.fence {
            fence.run(|| ())?;
        }
        let mut request = match &self.identity {
            Some(identity) => request.credential(identity),
            None => request,
        };
        if let Some(fence) = &self.fence {
            request = request.fence(fence.clone());
        }
        match client.send(request).await {
            // Refused before it was written: the fence's own error, like the check above.
            Err(ForgeHttpError::Fenced(error)) => Err(error),
            answer => Ok(answer),
        }
    }

    /// `new Date().toISOString()` for this call (`2026-01-01T00:00:00.000Z` form).
    pub(crate) fn now_iso(&self) -> String {
        (self.clock.0)()
    }
}

/// The wall clock the helper read with `new Date().toISOString()`; tests pin it.
#[derive(Clone)]
pub(crate) struct Clock(pub Arc<dyn Fn() -> String + Send + Sync>);

impl Default for Clock {
    fn default() -> Self {
        Self(Arc::new(|| {
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        }))
    }
}

impl Clock {
    #[cfg(test)]
    pub(crate) fn fixed(value: &str) -> Self {
        let value = value.to_owned();
        Self(Arc::new(move || value.clone()))
    }
}

/// Most distinct upstream origins one provider keeps clients for (one per Forgejo server).
const MAX_CLIENTS: usize = 64;

/// Per-origin clients share native HTTP settings. Replay can redirect fixed origins to loopback.
pub(crate) struct ClientPool {
    config: ForgeHttpConfig,
    transport: Option<String>,
    clients: Mutex<HashMap<String, ForgeHttpClient>>,
}

impl ClientPool {
    pub(crate) fn new(config: ForgeHttpConfig) -> Self {
        Self {
            // Internal retries would bypass Call::send's fence check. Like v1, send once.
            config: ForgeHttpConfig {
                read_retries: 0,
                ..config
            },
            transport: None,
            clients: Mutex::new(HashMap::new()),
        }
    }

    /// Tests: send every request to `origin` (a loopback replay server).
    #[cfg(test)]
    pub(crate) fn with_transport(mut self, origin: &str) -> Self {
        self.transport = Some(origin.to_owned());
        self
    }

    /// Build URLs for `scheme://host[:port]` with the returned client's [ForgeHttpClient::url].
    pub(crate) fn client(&self, origin: &str) -> Result<ForgeHttpClient, ForgeError> {
        let target = self.transport.as_deref().unwrap_or(origin);
        let mut clients = self.clients.lock().map_err(|_| ForgeError::Transport)?;
        if let Some(client) = clients.get(target) {
            return Ok(client.clone());
        }
        let client = ForgeHttpClient::new(target, self.config.clone())
            .map_err(|_| ForgeError::Unavailable)?;
        if clients.len() >= MAX_CLIENTS {
            clients.clear();
        }
        clients.insert(target.to_owned(), client.clone());
        Ok(client)
    }
}

/// Preserve v1 JSON exactly, including camelCase keys, explicit nulls and omitted fields.
/// [V1Provider::supports] reports optional methods, which default to `Unavailable`.
#[async_trait]
pub(crate) trait V1Provider: Send + Sync + 'static {
    fn kind(&self) -> ProviderKind;

    /// v1 `capabilities` (`PullRequestCapabilities` JSON), as the provider declares it.
    fn capabilities(&self) -> Value;

    fn supports(&self, member: Optional) -> bool;

    /// The driver's own failure mapping (forgejo.ts `execute`, gitcafe.ts and cursor-origin.ts
    /// `safe`). `list` is true for the list reads where Forgejo keeps 401/403 distinct.
    fn forge_error(&self, failure: Failure, list: bool) -> ForgeError;

    /// The driver's admission check of credential and request (forgejo.ts `admitted`, gitcafe.ts
    /// `hostFor`, cursor-origin.ts `validate`). Answers the host the call runs against.
    /// `repository` is `None` for the provider status probe.
    fn admit(
        &self,
        identity: &CredentialIdentity,
        token: &SecretValue,
        host: &str,
        repository: Option<&str>,
    ) -> Result<String, ForgeError>;

    /// The driver's check that a returned pull request `url` names the requested pull request
    /// (forgejo.ts/gitcafe.ts `checkLink`, cursor-origin.ts `verifyUrl`). `Transport` on mismatch.
    fn check_link(
        &self,
        origin: &str,
        repository: &str,
        number: u32,
        url: &str,
    ) -> Result<(), ForgeError>;

    /// `ForgeProviderStatus` with `call` absent when this provider has no credential.
    async fn status(&self, cwd: &str, call: Option<&Call>) -> V1Result<Value>;

    /// `getViewer`: the account login the token belongs to.
    async fn viewer(&self, call: &Call) -> V1Result<String>;

    /// `getChangeRequestSummary` (`ProviderChangeRequestSummary` JSON).
    async fn summary(&self, _call: &Call, _number: u32) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `getChangeRequest` (`ProviderChangeRequestDetail` JSON).
    async fn change_request(&self, call: &Call, number: u32) -> V1Result<Value>;

    /// `ProviderChangeRequestActivity` threads may carry `nextCommentsCursor`.
    async fn activity(&self, call: &Call, number: u32) -> V1Result<Value>;

    /// `getReviewThreadComments` (`PullRequestThreadCommentsResult` JSON).
    async fn review_thread_comments(
        &self,
        _call: &Call,
        _number: u32,
        _thread_id: &str,
        _cursor: &str,
    ) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `getViewerPermissions` (`PullRequestViewerPermissions` JSON).
    async fn viewer_permissions(
        &self,
        call: &Call,
        number: u32,
        include_update_branch: bool,
    ) -> V1Result<Value>;

    /// `getRoutingIdentity` (`{accountId, viewer}`).
    async fn routing_identity(&self, _call: &Call) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `getDiff` (`ProviderDiffSlice` JSON).
    async fn diff(&self, call: &Call, input: &DiffInput) -> V1Result<Value>;

    /// `getDiffFilePaths` (`ProviderDiffFilePaths` JSON).
    async fn diff_file_paths(
        &self,
        _call: &Call,
        _number: u32,
        _cursor: Option<&str>,
        _commit: Option<&str>,
    ) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `getDiffFileContents` (`ProviderDiffFileContents` JSON).
    async fn diff_file_contents(&self, _call: &Call, _input: &ContentsInput) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `runAction` takes validated write input and returns the host's summary JSON, or `None`
    /// for a reply without a summary (v1 `void`).
    async fn run_action(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<Option<Value>>;

    /// `updateChangeRequest` (`title`, `body`, `maintainerCanModify`, `baseRefName`).
    async fn update_change_request(
        &self,
        _call: &Call,
        _number: u32,
        _input: &Map<String, Value>,
    ) -> V1Result<()> {
        Err(ForgeError::Unavailable.into())
    }

    async fn comment(&self, call: &Call, number: u32, body: &str) -> V1Result<()>;

    /// `updateComment` (`commentId`, `kind`, `body`).
    async fn update_comment(
        &self,
        _call: &Call,
        _number: u32,
        _input: &Map<String, Value>,
    ) -> V1Result<()> {
        Err(ForgeError::Unavailable.into())
    }

    /// `submitReview` (`expectedHeadSha`, `verdict`, `body`, `comments`, `revision`).
    async fn submit_review(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()>;

    async fn reply_to_thread(
        &self,
        call: &Call,
        number: u32,
        thread_id: &str,
        body: &str,
    ) -> V1Result<()>;

    async fn set_thread_resolution(
        &self,
        call: &Call,
        number: u32,
        thread_id: &str,
        resolved: bool,
    ) -> V1Result<()>;

    /// `setReaction` (`subjectId`, `content`, `reacted`).
    async fn set_reaction(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()>;

    /// `listReviewerCandidates` (`PullRequestReviewerCandidateList` JSON).
    async fn reviewer_candidates(
        &self,
        call: &Call,
        number: u32,
        query: Option<&str>,
    ) -> V1Result<Value>;

    /// `setReviewerRequest` (`reviewers`, `requested`).
    async fn set_reviewer_request(
        &self,
        call: &Call,
        number: u32,
        input: &Map<String, Value>,
    ) -> V1Result<()>;

    /// `listLabelCandidates` (`PullRequestLabelCandidateList` JSON).
    async fn label_candidates(&self, _call: &Call, _number: u32) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `setLabels` (`labels`, `applied`).
    async fn set_labels(
        &self,
        _call: &Call,
        _number: u32,
        _input: &Map<String, Value>,
    ) -> V1Result<()> {
        Err(ForgeError::Unavailable.into())
    }

    /// Only Forgejo implements `pr.list`, returning `PullRequestListResult` for `scope_id`.
    async fn list(
        &self,
        _call: &Call,
        _request: &PullRequestListRef,
        _scope_id: &str,
    ) -> Result<Value, ForgeError> {
        Err(ForgeError::Unavailable)
    }
}
