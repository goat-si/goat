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
    pub clock: Clock,
    pub gh_version: GhVersionProbe,
    gh_socket: GhSocketProbe,
    /// The socket probe's answer, read once per backend like the helper read it once per generation.
    socket_configured: tokio::sync::OnceCell<bool>,
    clients: Mutex<HashMap<String, Arc<ForgeHttpClient>>>,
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
            clock,
            gh_version,
            gh_socket,
            socket_configured: tokio::sync::OnceCell::new(),
            clients: Mutex::new(HashMap::new()),
            extensions: Mutex::new(HashMap::new()),
        }
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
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
    /// Served from the ETag cache after a 304.
    pub not_modified: bool,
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
            Ok(Ok(response)) => Ok((response, leases)),
            Ok(Err(error)) => {
                self.shared.policy.unanswered(key, self.now());
                Err(match error {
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

    /// Requests the helper started together (`Promise.all` over provider calls that each make
    /// their own first request): admit all of them now, before any is sent, so a rate limit on
    /// one never holds the others. Hand each ticket to its call with [Ctx::with_ticket] and run the
    /// calls in the helper's recorded order; a held ticket fails its call's first request with the
    /// helper's `held` refusal without sending it.
    pub fn admit_together(&self, admissions: &[Admission]) -> Vec<Ticket> {
        admissions
            .iter()
            .map(|admission| {
                let key = RequestKey {
                    host: self.host.clone(),
                    scope: self.scope().to_owned(),
                    operation: operation_label(admission.operation),
                    resource: admission.resource,
                    allow_reserve: admission.allow_reserve || self.interactive,
                    route: None,
                };
                Ticket(self.admit(&key))
            })
            .collect()
    }

    /// The same call context whose first request uses `ticket` (later requests admit normally).
    pub fn with_ticket(&self, ticket: Ticket) -> Ctx {
        Ctx {
            host: self.host.clone(),
            urls: self.urls.clone(),
            identity: self.identity.clone(),
            pinned: Pinned {
                host: self.pinned.host.clone(),
                token: self.pinned.token.clone(),
                fingerprint: self.pinned.fingerprint.clone(),
            },
            shared: self.shared.clone(),
            fence: self.fence.clone(),
            ticket: std::sync::Mutex::new(Some(ticket)),
            interactive: self.interactive,
        }
    }

    /// The same call context run as v1 runs `Effect.provideService(Interactive, true)`: every
    /// request it makes, follow-up pages included, may spend the 10% quota reserve.
    pub fn interactive(&self) -> Ctx {
        Ctx {
            host: self.host.clone(),
            urls: self.urls.clone(),
            identity: self.identity.clone(),
            pinned: Pinned {
                host: self.pinned.host.clone(),
                token: self.pinned.token.clone(),
                fingerprint: self.pinned.fingerprint.clone(),
            },
            shared: self.shared.clone(),
            fence: self.fence.clone(),
            ticket: std::sync::Mutex::new(None),
            interactive: true,
        }
    }

    /// `fetchLogLocation`: GET an API route with the pinned token and the redirect answered, not
    /// followed: `(status, Location of a 302)`. Like the helper's direct `fetch` it bypasses the
    /// request policy (no admission, no spend) and has its own 15 s deadline.
    pub async fn log_location(&self, route: &str) -> Result<(u16, Option<String>), GhError> {
        if self.shared.socket_configured().await {
            return Err(GhError::SocketUnsupported);
        }
        let path = self.urls.rest_path(route);
        let request = self
            .request(Api::Rest, ForgeMethod::Get, &path)?
            .header("accept", REST_ACCEPT)
            .redirect_answer();
        self.check_fence()?;
        let client = self.shared.client(Api::Rest, &self.urls.origin)?;
        let response = tokio::time::timeout(Duration::from_secs(15), client.send(request))
            .await
            .map_err(|_| GhError::Request)?
            .map_err(|_| GhError::Request)?;
        let location = (response.status() == 302)
            .then(|| response.header("location").map(str::to_owned))
            .flatten();
        Ok((response.status(), location))
    }

    /// The helper's `storage` fetch: one unauthenticated GET of a signed storage URL, never
    /// redirected, 15 s deadline, answer cut at `max_bytes` (`truncated` set). Only http(s) URLs
    /// without credentials are accepted; the caller decides which hosts are allowed.
    pub async fn storage_get(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> Result<(u16, Vec<u8>, bool), GhError> {
        let parsed = url::Url::parse(url).map_err(|_| GhError::Request)?;
        if !matches!(parsed.scheme(), "https" | "http")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(GhError::Request);
        }
        let origin = parsed.origin().ascii_serialization();
        // The client stops reading one byte past the caller's limit (it streams the body against
        // max_body_bytes), so an oversized answer is reported as truncated, like the helper's
        // reader that cancels at the limit, never read whole first.
        let config = ForgeHttpConfig {
            timeout: Duration::from_secs(15),
            read_retries: 0,
            max_body_bytes: max_bytes,
            ..self.shared.config.clone()
        };
        let client = ForgeHttpClient::new(&origin, config).map_err(|_| GhError::Request)?;
        let response = match client.send(ForgeRequest::get(parsed)).await {
            Ok(response) => response,
            // Only a successful answer streams far enough to pass the limit in practice; the
            // helper also checks `ok` before reading, so an over-limit body is a 200 here.
            Err(ForgeHttpError::BodyTooLarge) => return Ok((200, Vec::new(), true)),
            Err(_) => return Err(GhError::Request),
        };
        let status = response.status();
        let mut body = response.into_body();
        let truncated = body.len() > max_bytes;
        body.truncate(max_bytes);
        Ok((status, body, truncated))
    }

    /// Pass the reserve and pauses for one request now (a refusal counts as held spend).
    fn admit(&self, key: &RequestKey) -> Result<super::policy::Leases, GhError> {
        self.shared
            .policy
            .admit(key, self.now())
            .map_err(|paused| GhError::RateLimited {
                retry_at: Some(paused.retry_at),
                held: true,
            })
    }

    fn request(&self, api: Api, method: ForgeMethod, path: &str) -> Result<ForgeRequest, GhError> {
        let client = self.shared.client(api, &self.urls.origin)?;
        let url = client.url(path).map_err(|_| GhError::Request)?;
        Ok(ForgeRequest::new(method, url)
            .auth(ForgeAuth::bearer(&self.pinned.token))
            .header("x-github-api-version", API_VERSION)
            .credential(&self.identity))
    }

    /// One REST request (v1 `GitHubRest.rest`).
    pub async fn rest(&self, input: Rest) -> Result<RestReply, GhError> {
        let path = self.urls.rest_path(&input.route);
        let pathname = path.split('?').next().unwrap_or_default().to_owned();
        let method_name = method_name(input.method);
        let key = RequestKey {
            host: self.host.clone(),
            scope: self.scope().to_owned(),
            operation: operation_label(input.operation),
            resource: Resource::for_rest_path(&pathname),
            allow_reserve: input.allow_reserve || self.interactive,
            route: Some(rest_route_template(method_name, &pathname)),
        };
        let mut request = self
            .request(Api::Rest, input.method, &path)?
            .header("accept", input.accept.unwrap_or(REST_ACCEPT));
        if let Some(body) = &input.body {
            request = request.json(body);
        }
        if input.conditional {
            request = request.conditional();
        }
        let mutation = !input.method.is_read();
        let (response, leases) = self
            .send(Api::Rest, &key, request, input.timeout, mutation, None)
            .await?;
        let status = response.status();
        let headers = response.headers().clone();
        let not_modified = response.from_cache();
        let mut body = response.into_body();
        let truncated = body.len() > input.max_bytes;
        body.truncate(input.max_bytes);
        let text = String::from_utf8_lossy(&body);
        let tag = if is_rate_limited(status, &headers, None, &text) {
            AnswerTag::RateLimited(rate_limit_kind(&headers, &text, None))
        } else if status == 401 {
            AnswerTag::Unauthorized
        } else if status == 404 {
            AnswerTag::NotFound
        } else if (200..300).contains(&status) {
            AnswerTag::Ok
        } else {
            AnswerTag::Failed
        };
        let messages = if tag == AnswerTag::Failed {
            rest_error_messages(&text)
        } else {
            Vec::new()
        };
        let policy_status = if not_modified { 304 } else { status };
        self.shared
            .policy
            .settle(
                &key,
                leases,
                Answer {
                    tag,
                    status: policy_status,
                    headers: &headers,
                    graphql_cost: None,
                },
                self.now(),
            )
            .map_err(|paused| GhError::RateLimited {
                retry_at: Some(paused.retry_at),
                held: false,
            })?;
        match tag {
            AnswerTag::Ok => Ok(RestReply {
                status,
                headers,
                body,
                truncated,
                not_modified,
            }),
            AnswerTag::Unauthorized => Err(GhError::Unauthorized),
            AnswerTag::NotFound => Err(GhError::NotFound {
                messages: Vec::new(),
            }),
            AnswerTag::RateLimited(_) => Err(GhError::RateLimited {
                retry_at: None,
                held: false,
            }),
            AnswerTag::Failed => Err(GhError::Failed {
                status,
                messages,
                types: Vec::new(),
                paths: Vec::new(),
            }),
        }
    }

    /// One GraphQL operation (v1 `GitHubGraphQlAuth` + `call`): the answer's `data` without
    /// `goatRateLimit`. Any GraphQL error fails: NOT_FOUND on a lookup only is [GhError::NotFound].
    pub async fn graphql(&self, input: Graphql) -> Result<Value, GhError> {
        let key = self.graphql_key(&input);
        self.graphql_admitted(input, key, None).await
    }

    /// GraphQL operations the helper started together (`Promise.all`): every one passes admission
    /// before any is sent, as the helper admitted them before any answer arrived, so a rate limit
    /// on the first never holds the others. They are then sent one after another in the given
    /// order, which keeps the upstream order deterministic. Answers come back in the same order.
    pub async fn graphql_all(&self, inputs: Vec<Graphql>) -> Vec<Result<Value, GhError>> {
        let mut ticket = self
            .ticket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let admitted: Vec<_> = inputs
            .into_iter()
            .map(|input| {
                let key = self.graphql_key(&input);
                let leases = ticket
                    .take()
                    .map_or_else(|| self.admit(&key), |Ticket(result)| result);
                (input, key, leases)
            })
            .collect();
        let mut answers = Vec::with_capacity(admitted.len());
        for (input, key, leases) in admitted {
            answers.push(match leases {
                Ok(leases) => self.graphql_admitted(input, key, Some(leases)).await,
                Err(error) => Err(error),
            });
        }
        answers
    }

    fn graphql_key(&self, input: &Graphql) -> RequestKey {
        RequestKey {
            host: self.host.clone(),
            scope: self.scope().to_owned(),
            operation: operation_label(input.operation),
            resource: Resource::Graphql,
            allow_reserve: input.allow_reserve || self.interactive,
            route: None,
        }
    }

    async fn graphql_admitted(
        &self,
        input: Graphql,
        key: RequestKey,
        admitted: Option<super::policy::Leases>,
    ) -> Result<Value, GhError> {
        let mut payload = json!({"query": input.document, "variables": input.variables});
        if let Some(name) = input.operation_name {
            payload["operationName"] = json!(name);
        }
        let request = self
            .request(Api::Graphql, ForgeMethod::Post, self.urls.graphql_path)?
            .header("accept", GRAPHQL_ACCEPT)
            .json(&payload);
        let mutation = !input.document.trim_start().starts_with("query")
            && !input.document.trim_start().starts_with('{');
        let (response, leases) = self
            .send(
                Api::Graphql,
                &key,
                request,
                DEFAULT_TIMEOUT,
                mutation,
                admitted,
            )
            .await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body();
        let truncated = body.len() > input.max_bytes;
        let parsed: Option<Value> = if truncated {
            None
        } else {
            serde_json::from_slice(&body).ok()
        };
        let text = String::from_utf8_lossy(&body);
        let errors: Vec<Value> = parsed
            .as_ref()
            .and_then(|v| v.get("errors"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let has_errors = parsed
            .as_ref()
            .is_some_and(|v| v.get("errors").is_some_and(|e| !e.is_null()));
        let views: Vec<GraphqlErrorView<'_>> = errors
            .iter()
            .map(|e| GraphqlErrorView {
                kind: e.get("type").and_then(Value::as_str),
                message: e.get("message").and_then(Value::as_str),
            })
            .collect();
        let error_views = has_errors.then_some(views.as_slice());
        let ok_status = (200..300).contains(&status);
        let tag = if is_rate_limited(
            status,
            &headers,
            error_views,
            if ok_status { "" } else { &text },
        ) {
            AnswerTag::RateLimited(rate_limit_kind(
                &headers,
                if ok_status { "" } else { &text },
                error_views,
            ))
        } else if !ok_status && status == 401 {
            AnswerTag::Unauthorized
        } else if !ok_status && status == 404 {
            AnswerTag::NotFound
        } else if !ok_status {
            AnswerTag::Failed
        } else {
            AnswerTag::Ok
        };
        let mut data = parsed
            .as_ref()
            .and_then(|v| v.get("data"))
            .cloned()
            .unwrap_or(Value::Null);
        let mut cost = None;
        if let Some(object) = data.as_object_mut()
            && let Some(rate) = object.remove(RATE_LIMIT_ALIAS)
        {
            cost = rate
                .get("cost")
                .and_then(Value::as_u64)
                .filter(|c| *c <= 9_007_199_254_740_991);
        }
        self.shared
            .policy
            .settle(
                &key,
                leases,
                Answer {
                    tag,
                    status,
                    headers: &headers,
                    graphql_cost: cost,
                },
                self.now(),
            )
            .map_err(|paused| GhError::RateLimited {
                retry_at: Some(paused.retry_at),
                held: false,
            })?;
        match tag {
            AnswerTag::RateLimited(_) => {
                return Err(GhError::RateLimited {
                    retry_at: None,
                    held: false,
                });
            }
            AnswerTag::Unauthorized => return Err(GhError::Unauthorized),
            AnswerTag::NotFound => {
                return Err(GhError::NotFound {
                    messages: Vec::new(),
                });
            }
            AnswerTag::Failed => {
                return Err(GhError::Failed {
                    status,
                    messages: Vec::new(),
                    types: Vec::new(),
                    paths: Vec::new(),
                });
            }
            AnswerTag::Ok => {}
        }
        if truncated || parsed.is_none() {
            return Err(GhError::Failed {
                status,
                messages: Vec::new(),
                types: Vec::new(),
                paths: Vec::new(),
            });
        }
        if has_errors
            && input.tolerate_missing_pull_ref
            && !errors.is_empty()
            && errors.iter().all(|error| {
                error.get("type").and_then(Value::as_str) == Some("NOT_FOUND")
                    && error.get("path")
                        == Some(&json!(["repository", "pullRequest", "baseRef", "compare"]))
            })
        {
            return Ok(data);
        }
        if has_errors {
            let messages = errors
                .iter()
                .map(|e| {
                    let message = e.get("message").and_then(Value::as_str).unwrap_or_default();
                    match e.get("path").and_then(Value::as_array) {
                        Some(path) if !path.is_empty() => format!(
                            "{message} (at {})",
                            path.iter()
                                .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_owned))
                                .collect::<Vec<_>>()
                                .join(".")
                        ),
                        _ => message.to_owned(),
                    }
                })
                .collect();
            if errors.iter().all(not_found_on_lookup) {
                return Err(GhError::NotFound { messages });
            }
            return Err(GhError::Failed {
                status,
                messages,
                types: errors
                    .iter()
                    .map(|e| e.get("type").and_then(Value::as_str).map(str::to_owned))
                    .collect(),
                paths: errors
                    .iter()
                    .map(|e| e.get("path").and_then(Value::as_array).cloned())
                    .collect(),
            });
        }
        Ok(data)
    }
}

/// v1 `isNotFoundOnly` for one error: NOT_FOUND on a root field (and its list items),
/// `repository.pullRequest` or `repository.issueOrPullRequest`.
fn not_found_on_lookup(error: &Value) -> bool {
    if error.get("type").and_then(Value::as_str) != Some("NOT_FOUND") {
        return false;
    }
    let Some(path) = error.get("path").and_then(Value::as_array) else {
        return true;
    };
    path.iter().skip(1).all(Value::is_number)
        || (path.len() == 2
            && path[0].as_str() == Some("repository")
            && matches!(path[1].as_str(), Some("pullRequest" | "issueOrPullRequest")))
}

/// v1 `restErrorMessages`: `message` and each error's message (or `field code`).
fn rest_error_messages(body: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let mut messages = Vec::new();
    if let Some(message) = value.get("message").and_then(Value::as_str) {
        messages.push(message.to_owned());
    }
    for error in value
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(text) = error.as_str() {
            messages.push(text.to_owned());
        } else if let Some(message) = error.get("message").and_then(Value::as_str) {
            messages.push(message.to_owned());
        } else if let (Some(field), Some(code)) = (
            error.get("field").and_then(Value::as_str),
            error.get("code").and_then(Value::as_str),
        ) {
            messages.push(format!("{field} {code}"));
        }
    }
    messages
}

fn method_name(method: ForgeMethod) -> &'static str {
    match method {
        ForgeMethod::Get => "GET",
        ForgeMethod::Head => "HEAD",
        ForgeMethod::Post => "POST",
        ForgeMethod::Put => "PUT",
        ForgeMethod::Patch => "PATCH",
        ForgeMethod::Delete => "DELETE",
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
