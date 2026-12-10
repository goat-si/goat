//! Bridge from a ported v1 pull request provider to [NativeForgeBackend] (Forge-to-Rust Track B
//! Step 5: Forgejo/Gitea, GitCafe, Cursor Origin).
//!
//! In the helper, each of these providers is a pinned v1 `PullRequestProviderApi`
//! (`packages/v1/source-control-*/src/server/*PullRequestProvider.ts`) wrapped by a thin driver
//! (`apps/forge-helper/src/drivers/{forgejo,gitcafe,cursor-origin}.ts`) and by the helper's shared
//! glue: `drivers/pr-reads.ts` (timeline, diff, contents, checkout), `drivers/provider-writes.ts`
//! (writes), `drivers/mapping.ts` (summary/detail DTOs), `list-cursor.ts`, `diff-frame.ts` and the
//! request/answer validation in `server.ts`, `pr-writes.ts` and `validation.ts`.
//!
//! Here a provider port implements [V1Provider] (the Rust form of that v1 API, answering in the
//! same JSON shapes the TypeScript objects had), and the bridge does the helper's part once for all
//! three. Every upstream request goes through [Call::send], which checks the dispatch fence before
//! the request leaves and scopes it to the admitted credential.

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
pub(super) mod diff_paths;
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

/// What a provider method fails with: a v1 provider failure (mapped to the host's error by the
/// provider's own driver rules, [V1Provider::forge_error]) or an error the helper's driver or glue
/// raised directly (`bad_request`, `write_precondition`, `checkout_unsupported`, a fence refusal).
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

/// Optional v1 API members (`readonly x?: ...` in `PullRequestProviderApi`). The bridge asks
/// before calling one, exactly where the helper tested `api.x` for presence.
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
    /// `updateChangeRequest`.
    UpdateChangeRequest,
    /// `updateComment`.
    UpdateComment,
    /// `listLabelCandidates`.
    LabelCandidates,
    /// `setLabels`.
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
    /// Send one upstream request under this call's credential. The fence is checked first, so a
    /// rotated or revoked snapshot never sends another request (outer error); the inner result is
    /// the transport's answer for the provider to map with its own v1 rules.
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

/// [ForgeHttpClient]s by origin, built from the native context's HTTP settings. In tests every
/// origin can be sent to one loopback replay server instead (`transport`), so a provider whose
/// API origin is fixed (`https://api.cursor.com`, `https://git.cafe`) still replays fixtures.
pub(crate) struct ClientPool {
    config: ForgeHttpConfig,
    transport: Option<String>,
    clients: Mutex<HashMap<String, ForgeHttpClient>>,
}

impl ClientPool {
    pub(crate) fn new(config: ForgeHttpConfig) -> Self {
        Self {
            // One attempt per request: [Call::send] checks the dispatch fence before each request
            // it sends, and a retry inside the client would send again without that check. The
            // helper's v1 providers never retried a read either.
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

    /// The client for `origin` (`scheme://host[:port]`). Build request URLs with
    /// [ForgeHttpClient::url] on the returned client.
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

/// The Rust form of the v1 `PullRequestProviderApi` members the helper used for these providers.
/// Answers are the JSON the v1 TypeScript provider returned (camelCase keys, `null` where v1 has
/// `null`, absent keys where v1 left a property out), so the bridge maps them exactly as
/// `apps/forge-helper` did. Optional members default to `Unavailable` and are reported by
/// [V1Provider::supports].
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

    /// The driver's `status` (one `ForgeProviderStatus` JSON object). `call` is `None` without
    /// a credential of this provider.
    async fn status(&self, cwd: &str, call: Option<&Call>) -> V1Result<Value>;

    /// `getViewer`: the account login the token belongs to.
    async fn viewer(&self, call: &Call) -> V1Result<String>;

    /// `getChangeRequestSummary` (`ProviderChangeRequestSummary` JSON).
    async fn summary(&self, _call: &Call, _number: u32) -> V1Result<Value> {
        Err(ForgeError::Unavailable.into())
    }

    /// `getChangeRequest` (`ProviderChangeRequestDetail` JSON).
    async fn change_request(&self, call: &Call, number: u32) -> V1Result<Value>;

    /// `getChangeRequestActivity` (`ProviderChangeRequestActivity` JSON; threads may carry
    /// `nextCommentsCursor`).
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

    /// `runAction`: `Some` change request summary JSON as the host's reply left it, `None` (v1
    /// `void`) when the reply lacks it. `input` is the validated write input (`action`,
    /// `headSha`, `mergeMethod`, `updateMethod`, ...).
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

    /// `comment`.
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

    /// `replyToThread`.
    async fn reply_to_thread(
        &self,
        call: &Call,
        number: u32,
        thread_id: &str,
        body: &str,
    ) -> V1Result<()>;

    /// `setThreadResolution`.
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

    /// The driver's whole `listPullRequests` (forgejo.ts only): `pr.list` answered as the
    /// helper's `PullRequestListResult` JSON for `scope_id`. Default: no list (`unavailable`).
    async fn list(
        &self,
        _call: &Call,
        _request: &PullRequestListRef,
        _scope_id: &str,
    ) -> Result<Value, ForgeError> {
        Err(ForgeError::Unavailable)
    }
}
