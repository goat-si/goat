//! [Ctx]: one admitted GitHub call (pinned credential, host, fence) and its REST and GraphQL
//! transport, ported from v1 `GitHubRest.ts`, `gitHubGraphQlClient.ts` and the request policy.
//!
//! Every request: checks the dispatch fence, takes one of eight slots, passes the quota reserve and
//! rate-limit pauses ([Policy::admit]), is sent once through [ForgeHttpClient] with the helper's
//! headers (`authorization: Bearer`, `x-github-api-version: 2022-11-28`), and is classified like
//! v1: rate limited, 401, 404, other failures, or OK. Failures are [GhError]; each operation maps
//! them to a host error exactly as its helper code did (see [GhError::reason], [fixed_failure]).

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::HeaderMap;
use serde_json::{Value, json};

use super::api::{ApiUrls, Pinned};
use super::policy::{
    Answer, AnswerTag, GraphqlErrorView, Policy, RequestKey, Resource, is_rate_limited,
    operation_label, rate_limit_kind, rest_route_template,
};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::native::{
    ForgeAuth, ForgeHttpClient, ForgeHttpConfig, ForgeHttpError, ForgeMethod, ForgeRequest,
    ForgeResponse,
};
use crate::forge::{DispatchFence, ForgeError};

/// v1 default answer cap.
pub(crate) const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
/// v1 default whole-request deadline.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const API_VERSION: &str = "2022-11-28";
const REST_ACCEPT: &str = "application/vnd.github+json";
const GRAPHQL_ACCEPT: &str = "application/graphql-response+json, application/json";
/// The alias v1 adds to every query document so GitHub names its cost.
const RATE_LIMIT_ALIAS: &str = "goatRateLimit";

/// The wall clock in ms since the epoch; tests freeze it.
pub(crate) type Clock = fn() -> u64;

pub(crate) fn system_clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The `gh --version` probe for `forge.providers`: stdout, or `None` when gh is missing or failed.
pub(crate) type GhVersionProbe = Arc<
    dyn Fn(Option<std::path::PathBuf>) -> futures_util::future::BoxFuture<'static, Option<String>>
        + Send
        + Sync,
>;

/// `gh config get http_unix_socket`: whether gh routes GitHub HTTP through a Unix socket.
pub(crate) type GhSocketProbe =
    Arc<dyn Fn() -> futures_util::future::BoxFuture<'static, bool> + Send + Sync>;

/// State shared by every call of one backend.
pub(crate) struct Shared {
    pub policy: Policy,
    pub config: ForgeHttpConfig,
    /// Tests: send every request to this origin instead of the host's API origin.
    pub origin_override: Option<String>,
    /// Tests: the source fingerprint the recorder's helper saw (`stable-fingerprint`); production
    /// uses the identity's own process-keyed fingerprint.
    pub source_fingerprint_override: Option<String>,
    /// Whole-call deadline: a detail read makes several requests of 30 s each at most.
    pub call_timeout: Duration,
    pub clock: Clock,
    pub gh_version: GhVersionProbe,
    pub prober: Arc<dyn super::super::v1_wire::statuses::Prober>,
    gh_socket: GhSocketProbe,
    /// The socket probe's answer, read once per backend like the helper read it once per generation.
    socket_configured: tokio::sync::OnceCell<bool>,
    clients: Mutex<HashMap<String, Arc<ForgeHttpClient>>>,
    /// Per host: its clock minus ours in ms, from the last answer's `Date`.
    clock_offsets: Mutex<HashMap<String, i64>>,
    /// Feature state that must outlive one call (caches), one value per type.
    extensions: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("origin_override", &self.origin_override)
            .finish_non_exhaustive()
    }
}

impl Shared {
    pub fn new(
        config: ForgeHttpConfig,
        origin_override: Option<String>,
        clock: Clock,
        gh_version: GhVersionProbe,
        gh_socket: GhSocketProbe,
    ) -> Self {
        Self {
            policy: Policy::default(),
            config,
            origin_override,
            source_fingerprint_override: None,
            call_timeout: Duration::from_secs(120),
            clock,
            gh_version,
            prober: Arc::new(super::super::v1_wire::statuses::SystemProber),
            gh_socket,
            socket_configured: tokio::sync::OnceCell::new(),
            clients: Mutex::new(HashMap::new()),
            clock_offsets: Mutex::new(HashMap::new()),
            extensions: Mutex::new(HashMap::new()),
        }
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Remember the host's time from an answer that just arrived. `Date` has whole seconds and was
    /// written before the answer travelled, so the host never looks ahead of its real time.
    fn note_clock(&self, host: &str, headers: &HeaderMap) {
        let offset = super::policy::header(headers, "date")
            .and_then(|date| chrono::DateTime::parse_from_rfc2822(date).ok())
            .zip(i64::try_from(self.now()).ok())
            .map(|(date, now)| date.timestamp_millis().saturating_sub(now));
        if let Some(offset) = offset {
            self.clock_offsets
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(host.to_owned(), offset);
        }
    }

    /// The host's clock minus ours in ms, once an answer named its time.
    pub fn clock_offset(&self, host: &str) -> Option<i64> {
        self.clock_offsets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(host)
            .copied()
    }

    /// The helper sent GitHub HTTP through gh's `http_unix_socket` when one is configured. The shared
    /// [ForgeHttpClient] has no socket transport, so such a machine is refused rather than sent
    /// around the socket (and whatever proxy it fronts).
    async fn socket_configured(&self) -> bool {
        *self
            .socket_configured
            .get_or_init(|| (self.gh_socket)())
            .await
    }

    /// The process-wide value of `T` for this backend, created on first use.
    pub fn extension<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut map = self
            .extensions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = map
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()) as Arc<dyn Any + Send + Sync>);
        match Arc::clone(entry).downcast::<T>() {
            Ok(value) => value,
            Err(_) => {
                let value = Arc::new(T::default());
                *entry = value.clone();
                value
            }
        }
    }

    /// The API URLs for a host, on the test origin when one is set.
    pub fn urls(&self, host: &str) -> ApiUrls {
        let urls = ApiUrls::for_host(host);
        match &self.origin_override {
            Some(origin) => urls.with_origin(origin),
            None => urls,
        }
    }

    /// One client per origin and API (REST, GraphQL). GraphQL queries are POSTs, which the
    /// client treats as mutations that drop its ETag cache, so they never share REST's client.
    fn client(&self, api: Api, origin: &str) -> Result<Arc<ForgeHttpClient>, GhError> {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = format!("{api:?}:{origin}");
        if let Some(client) = clients.get(&key) {
            return Ok(client.clone());
        }
        // Each request carries its own deadline (30 s by default, longer for whole patches). The
        // helper never retried a GitHub request (v1 GitHubRest/GraphQL send once), so neither do
        // we: one attempt per request, reads included.
        let config = ForgeHttpConfig {
            timeout: self.config.timeout.max(Duration::from_secs(300)),
            read_retries: 0,
            ..self.config.clone()
        };
        let client = Arc::new(ForgeHttpClient::new(origin, config).map_err(|_| GhError::Request)?);
        if clients.len() >= 64 {
            clients.clear();
        }
        clients.insert(key, client.clone());
        Ok(client)
    }
}

#[derive(Clone, Copy, Debug)]
enum Api {
    Rest,
    Graphql,
}

/// Why a GitHub request failed, as v1 tags it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GhError {
    /// `GitHubApiRateLimitError` (GitHub refused) or, with `held`, `SourceControlRateLimitPausedError`
    /// (the reserve or a pause refused it before sending).
    RateLimited { retry_at: Option<u64>, held: bool },
    /// `GitHubApiAuthenticationError`: HTTP 401.
    Unauthorized,
    /// `GitHubApiNotFoundError`: HTTP 404, or GraphQL NOT_FOUND on a lookup only.
    NotFound { messages: Vec<String> },
    /// `GitHubApiResponseError`: any other refusal, GraphQL errors, or an answer over the cap.
    Failed {
        status: u16,
        messages: Vec<String>,
        types: Vec<Option<String>>,
        /// Each GraphQL error's `path` (empty for REST and transport failures).
        paths: Vec<Option<Vec<Value>>>,
    },
    /// `GitHubApiRequestError`: never answered (connect failure, timeout, cut connection).
    Request,
    /// A mutation that left and was not answered readably: it may have been applied.
    UnknownOutcome,
    /// GitHub answered, but not in the shape the operation reads (a v1 decode or read error).
    Invalid,
    /// The credential snapshot changed before a request was sent.
    Fence(ForgeError),
    /// gh routes GitHub HTTP through a Unix socket, which the native transport cannot use.
    SocketUnsupported,
}

/// A v1 provider failure reason (`gitHubProviderFailure`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Unauthenticated,
    RateLimited(Option<u64>),
    Forbidden,
    NotFound,
    Failed,
}

impl GhError {
    /// The reason v1 `GitHubPullRequestProvider` gives this error (`gitHubProviderFailure`).
    pub fn reason(&self) -> Reason {
        match self {
            Self::Unauthorized => Reason::Unauthenticated,
            Self::RateLimited { retry_at, .. } => Reason::RateLimited(*retry_at),
            Self::Failed { status, types, .. } => {
                let forbidden_types = types.iter().any(|t| t.as_deref() == Some("FORBIDDEN"))
                    && types
                        .iter()
                        .all(|t| matches!(t.as_deref(), Some("FORBIDDEN" | "NOT_FOUND")));
                if *status == 403 || forbidden_types {
                    Reason::Forbidden
                } else {
                    Reason::Failed
                }
            }
            Self::NotFound { .. } => Reason::NotFound,
            Self::Request
            | Self::UnknownOutcome
            | Self::Invalid
            | Self::Fence(_)
            | Self::SocketUnsupported => Reason::Failed,
        }
    }

    /// The error every operation passes through unchanged: the fence's own error when the
    /// credential changed under the call, and `Unavailable` when gh's socket cannot be honored.
    pub fn fence(&self) -> Option<ForgeError> {
        match self {
            Self::Fence(error) => Some(*error),
            Self::SocketUnsupported => Some(ForgeError::Unavailable),
            _ => None,
        }
    }

    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited { .. })
    }
}

/// `fixedFailure` applied to a v1 provider call: not-found, unauthenticated/forbidden ->
/// unavailable, rate-limited, else transport. A fence error passes through.
pub(crate) fn fixed_failure(error: &GhError) -> ForgeError {
    if let Some(fence) = error.fence() {
        return fence;
    }
    match error.reason() {
        Reason::NotFound => ForgeError::NotFound,
        Reason::Unauthenticated | Reason::Forbidden => ForgeError::Unavailable,
        Reason::RateLimited(retry_at) => ForgeError::RateLimited { retry_at },
        Reason::Failed => ForgeError::Transport,
    }
}

/// The reason as its own error: sign-in problems are not "unavailable" here, because callers fall
/// back to another read for that one.
pub(crate) fn reason_failure(error: &GhError) -> ForgeError {
    if let Some(fence) = error.fence() {
        return fence;
    }
    match error.reason() {
        Reason::NotFound => ForgeError::NotFound,
        Reason::Unauthenticated => ForgeError::Unauthenticated,
        Reason::Forbidden => ForgeError::Forbidden,
        Reason::RateLimited(retry_at) => ForgeError::RateLimited { retry_at },
        Reason::Failed => ForgeError::Transport,
    }
}

/// `fixedFailure` applied to a raw REST/GraphQL error, which carries no v1 `reason`: transport.
pub(crate) fn raw_failure(error: &GhError) -> ForgeError {
    error.fence().unwrap_or(ForgeError::Transport)
}

/// `workflowRestFailure` (and the helper's other tag-based maps): 404 -> not_found, rate limits
/// -> rate_limited, 401 -> `unauthorized`, everything else transport.
pub(crate) fn tagged_failure(error: &GhError, unauthorized: ForgeError) -> ForgeError {
    if let Some(fence) = error.fence() {
        return fence;
    }
    match error {
        GhError::NotFound { .. } => ForgeError::NotFound,
        GhError::RateLimited { retry_at, .. } => ForgeError::RateLimited {
            retry_at: *retry_at,
        },
        GhError::Unauthorized => unauthorized,
        _ => ForgeError::Transport,
    }
}

/// One REST request, relative to the API root (v1 `GitHubRestInput`).
#[derive(Clone, Debug)]
pub(crate) struct Rest {
    pub operation: &'static str,
    pub method: ForgeMethod,
    /// Path and query relative to the API root, e.g. `repos/a/b/pulls/1?per_page=100`.
    pub route: String,
    pub body: Option<Value>,
    pub accept: Option<&'static str>,
    /// Revalidate through the client's ETag cache; a 304 is served from it and costs no quota.
    pub conditional: bool,
    pub max_bytes: usize,
    pub timeout: Duration,
    pub allow_reserve: bool,
}

impl Rest {
    pub fn get(operation: &'static str, route: impl Into<String>) -> Self {
        Self::new(operation, ForgeMethod::Get, route)
    }
    pub fn new(operation: &'static str, method: ForgeMethod, route: impl Into<String>) -> Self {
        Self {
            operation,
            method,
            route: route.into(),
            body: None,
            accept: None,
            conditional: false,
            max_bytes: DEFAULT_MAX_BYTES,
            timeout: DEFAULT_TIMEOUT,
            allow_reserve: false,
        }
    }
    pub fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }
    pub fn accept(mut self, accept: &'static str) -> Self {
        self.accept = Some(accept);
        self
    }
    pub fn conditional(mut self) -> Self {
        self.conditional = true;
        self
    }
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// A REST answer (v1 `GitHubRestResponse`): 2xx, or the cached answer to a 304.
#[derive(Clone)]
pub(crate) struct RestReply {
    pub status: u16,
    pub headers: HeaderMap,
    /// At most the request's `max_bytes`.
    pub body: Vec<u8>,
    /// The answer was longer than `max_bytes` and was cut.
    pub truncated: bool,
}

impl std::fmt::Debug for RestReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestReply")
            .field("status", &self.status)
            .field("bytes", &self.body.len())
            .field("truncated", &self.truncated)
            .finish()
    }
}

impl RestReply {
    /// The body is not valid UTF-8 (a binary raw file).
    pub fn invalid_utf8(&self) -> bool {
        std::str::from_utf8(&self.body).is_err()
    }
    /// The body as text, with invalid sequences replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    /// The body as JSON when it is whole, valid UTF-8 and parses.
    pub fn json(&self) -> Option<Value> {
        if self.truncated {
            return None;
        }
        serde_json::from_slice(&self.body).ok()
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        super::policy::header(&self.headers, name)
    }
}

/// One GraphQL operation: the document exactly as the helper sent it (with `goatRateLimit` when
/// it is a query), its operation name and variables.
#[derive(Clone, Debug)]
pub(crate) struct Graphql {
    pub operation: &'static str,
    pub document: std::borrow::Cow<'static, str>,
    pub operation_name: Option<&'static str>,
    pub variables: Value,
    pub max_bytes: usize,
    pub allow_reserve: bool,
    /// The core PR read tolerates GitHub's missing comparison ref when the rest is valid.
    pub tolerate_missing_pull_ref: bool,
}

impl Graphql {
    pub fn new(
        operation: &'static str,
        document: &'static str,
        operation_name: &'static str,
        variables: Value,
    ) -> Self {
        Self {
            operation,
            document: document.into(),
            operation_name: Some(operation_name),
            variables,
            max_bytes: DEFAULT_MAX_BYTES,
            allow_reserve: false,
            tolerate_missing_pull_ref: false,
        }
    }
}

/// One admitted GitHub call.
pub(crate) struct Ctx {
    pub host: String,
    pub urls: ApiUrls,
    pub identity: CredentialIdentity,
    pinned: Pinned,
    pub shared: Arc<Shared>,
    fence: Option<DispatchFence>,
    /// A slot admitted together with sibling requests ([Ctx::admit_together]); the first request
    /// made through this context uses it instead of passing admission again.
    ticket: std::sync::Mutex<Option<Ticket>>,
    /// v1 `SourceControlRateLimit.Interactive`: every request of this call may use the reserve.
    interactive: bool,
    /// What this call already got GitHub to accept, readable after its future is dropped.
    receipts: Arc<Receipts>,
}

/// Mutations a call already got accepted (shared by every context derived from it), so a
/// whole-call deadline can answer like the helper: result_unknown with `acceptedRuns`.
#[derive(Debug, Default)]
pub(crate) struct Receipts {
    accepted_runs: std::sync::atomic::AtomicU8,
}

impl Receipts {
    pub fn accepted_runs(&self) -> u8 {
        self.accepted_runs.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// One request's admission, taken with its siblings before any of them was sent.
#[derive(Debug)]
pub(crate) struct Ticket(Result<super::policy::Leases, GhError>);

/// What [Ctx::admit_together] admits: the quota the request spends and its operation label.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Admission {
    pub resource: Resource,
    pub operation: &'static str,
    pub allow_reserve: bool,
}

impl Admission {
    pub fn rest(operation: &'static str) -> Self {
        Self {
            resource: Resource::Core,
            operation,
            allow_reserve: false,
        }
    }
    pub fn graphql(operation: &'static str) -> Self {
        Self {
            resource: Resource::Graphql,
            operation,
            allow_reserve: false,
        }
    }
}

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl Ctx {
    pub fn new(
        shared: Arc<Shared>,
        identity: CredentialIdentity,
        pinned: Pinned,
        fence: Option<DispatchFence>,
    ) -> Self {
        let urls = shared.urls(&pinned.host);
        Self {
            host: pinned.host.clone(),
            urls,
            identity,
            pinned,
            shared,
            fence,
            ticket: std::sync::Mutex::new(None),
            interactive: false,
            receipts: Arc::new(Receipts::default()),
        }
    }

    /// The value-free credential snapshot the helper received for this call (`credential` without
    /// `value`): provider, origin, account, sourceFingerprint and, when present, credentialId,
    /// generation and secretKind. Helper cursors hash these fields (e.g. `diff-frame.ts` scope).
    pub fn credential_snapshot(&self) -> Value {
        let fingerprint = self
            .shared
            .source_fingerprint_override
            .clone()
            .unwrap_or_else(|| self.identity.source_fingerprint());
        let mut snapshot = json!({
            "provider": self.identity.provider(),
            "origin": self.identity.origin(),
            "account": self.identity.account(),
            "sourceFingerprint": fingerprint,
        });
        if let Some((id, generation)) = self.identity.configured() {
            snapshot["credentialId"] = json!(id.as_str());
            snapshot["generation"] = json!(generation);
        }
        if let Some(kind) = self.identity.secret_kind() {
            snapshot["secretKind"] = serde_json::to_value(kind).unwrap_or(Value::Null);
        }
        snapshot
    }

    /// One workflow run re-run accepted by GitHub (rerun-all-checks).
    pub fn record_accepted_run(&self) {
        let runs = &self.receipts.accepted_runs;
        let _ = runs.fetch_update(
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
            |n| n.checked_add(1),
        );
    }

    /// The receipts of this call, kept by the caller across a deadline.
    pub fn receipts(&self) -> Arc<Receipts> {
        self.receipts.clone()
    }

    /// The pinned credential's scope (rate limits, quota, spend, caches).
    pub fn scope(&self) -> &str {
        &self.pinned.fingerprint
    }

    pub fn now(&self) -> u64 {
        self.shared.now()
    }

    /// The token, for the few calls that must send it outside [Ctx::rest] (check-log location).
    pub fn token(&self) -> &crate::secrets::SecretValue {
        &self.pinned.token
    }

    /// `new Date().toISOString()` at the backend clock.
    pub fn now_iso(&self) -> String {
        iso_millis(self.now())
    }

    fn check_fence(&self) -> Result<(), GhError> {
        match &self.fence {
            Some(fence) => fence.run(|| ()).map_err(GhError::Fence),
            None => Ok(()),
        }
    }

    /// The write fence, for credentialed work that leaves outside [Ctx::rest] and [Ctx::graphql]
    /// (the stack cascade's git children): each such attempt runs under [DispatchFence::run].
    pub(super) fn dispatch_fence(&self) -> Option<&DispatchFence> {
        self.fence.as_ref()
    }

    /// Tests: this context under `fence`.
    #[cfg(test)]
    pub(crate) fn with_fence(mut self, fence: DispatchFence) -> Self {
        self.fence = Some(fence);
        self
    }

    async fn send(
        &self,
        api: Api,
        key: &RequestKey,
        request: ForgeRequest,
        timeout: Duration,
        mutation: bool,
        admitted: Option<super::policy::Leases>,
    ) -> Result<(ForgeResponse, super::policy::Leases), GhError> {
        if self.shared.socket_configured().await {
            return Err(GhError::SocketUnsupported);
        }
        let _slot = self
            .shared
            .policy
            .slots
            .acquire()
            .await
            .map_err(|_| GhError::Request)?;
        let ticket = self
            .ticket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let leases = match (admitted, ticket) {
            (Some(leases), _) => leases,
            (None, Some(Ticket(admitted))) => admitted?,
            (None, None) => self.admit(key)?,
        };
        self.check_fence()?;
        let client = self.shared.client(api, &self.urls.origin)?;
        let sent = tokio::time::timeout(timeout, client.send(request)).await;
        match sent {
            Ok(Ok(response)) => {
                if !response.from_cache() {
                    self.shared.note_clock(&self.host, response.headers());
                }
                Ok((response, leases))
            }
            Ok(Err(error)) => {
                self.shared.policy.unanswered(key, self.now());
                Err(match error {
                    ForgeHttpError::Fenced(error) => GhError::Fence(error),
                    ForgeHttpError::UnknownOutcome if mutation => GhError::UnknownOutcome,
                    ForgeHttpError::Transport if mutation => GhError::Request,
                    ForgeHttpError::BodyTooLarge => GhError::Failed {
                        status: 200,
                        messages: Vec::new(),
                        types: Vec::new(),
                        paths: Vec::new(),
                    },
                    ForgeHttpError::Redirected { status } => GhError::Failed {
                        status,
                        messages: Vec::new(),
                        types: Vec::new(),
                        paths: Vec::new(),
                    },
                    _ => GhError::Request,
                })
            }
            Err(_) => {
                self.shared.policy.unanswered(key, self.now());
                Err(if mutation {
                    GhError::UnknownOutcome
                } else {
                    GhError::Request
                })
            }
        }
    }
}

/// `Date.prototype.toISOString` for ms since the epoch.
pub(crate) fn iso_millis(ms: u64) -> String {
    let secs = i64::try_from(ms / 1000).unwrap_or(i64::MAX);
    let nanos = u32::try_from((ms % 1000) * 1_000_000).unwrap_or(0);
    chrono::DateTime::from_timestamp(secs, nanos)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

#[path = "transport_calls.rs"]
mod calls;
