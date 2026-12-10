//! The GitLab REST/GraphQL transport over [ForgeHttpClient], with the helper's error taxonomy.
//!
//! The helper ran reads through `glab api <path>` and mutations through a direct, non-redirecting
//! HTTPS request (`apps/forge-helper/src/drivers/gitlab-direct.ts`). Both end up here as plain HTTP:
//! `<origin>/api/v4/<path>` and `<origin>/api/graphql`, with `Authorization: Bearer <token>`.
//! Reads larger than [RAW_LIMIT] are re-read as aligned smaller pages when the path is a paged list
//! (`gitlab-paging.ts`, P3G-PAGING); anything else that large is [GlError::TooLarge].

use reqwest::header::HeaderMap;
use serde_json::Value;

use super::super::super::{ForgeAuth, ForgeHttpClient, ForgeHttpError, ForgeMethod, ForgeRequest};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::{DispatchFence, ForgeError};
use crate::secrets::SecretValue;

/// The helper's per-read cap (`gitlab.ts` RAW_LIMIT); also the client's body limit.
pub(crate) const RAW_LIMIT: usize = 8_000_000;
/// The byte budget of one re-paged list page (`gitlab-paging.ts` PAGED_TOTAL_LIMIT).
pub(crate) const PAGED_TOTAL_LIMIT: usize = 16 * 1024 * 1024;
/// GitLab's `per_page` maximum.
pub(crate) const MAX_PAGE_SIZE: usize = 100;

/// Why a GitLab request failed. Carries no provider text, URL or token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlError {
    /// A definite non-2xx answer (glab's `api` exit error).
    Http {
        status: u16,
    },
    RateLimited {
        retry_at: Option<u64>,
    },
    /// Connect or read failure, refused request, redirect.
    Transport,
    /// A mutation that may have been applied.
    UnknownOutcome,
    Timeout,
    /// The answer is over the read's byte cap (the helper's `payload_too_large` fault).
    TooLarge,
    /// The answer did not decode as the caller expected (v1 `GitLabMergeRequestReadError`).
    Decode,
    /// A fixed refusal decided by the port itself.
    Forge(ForgeError),
}

impl GlError {
    pub fn is_not_found(self) -> bool {
        matches!(self, Self::Http { status: 404 })
    }

    /// v1 `gitLabProviderFailure` + the helper's `call` mapping (`gitlab.ts`): a rate limit is
    /// `rate_limited`, anything else `transport`. glab prints an API failure as
    /// `glab: <message> (HTTP <status>)`, which v1 classifies as a plain command failure: a 401
    /// (no `glab auth login` hint) and a 404 are `transport`, never `unavailable` or
    /// `not_found` (recorded: `diff-http-401`, `labels-http-401`, `timeline-notes-401`).
    pub fn into_forge(self) -> ForgeError {
        match self {
            // A glab child that timed out was a command failure too; the operation's own budget
            // (mod.rs) is what answers `Timeout`, like the host's deadline on a helper call.
            Self::Http { .. }
            | Self::Transport
            | Self::UnknownOutcome
            | Self::Decode
            | Self::Timeout => ForgeError::Transport,
            Self::RateLimited { retry_at } => ForgeError::RateLimited { retry_at },
            Self::TooLarge => ForgeError::PayloadTooLarge,
            Self::Forge(error) => error,
        }
    }
}

impl From<ForgeError> for GlError {
    fn from(error: ForgeError) -> Self {
        Self::Forge(error)
    }
}

fn from_http(error: ForgeHttpError) -> GlError {
    match error {
        ForgeHttpError::RateLimited { retry_at } => GlError::RateLimited { retry_at },
        ForgeHttpError::QuotaPending | ForgeHttpError::QuotaUnverified => {
            GlError::RateLimited { retry_at: None }
        }
        ForgeHttpError::Unauthorized => GlError::Http { status: 401 },
        ForgeHttpError::Forbidden => GlError::Http { status: 403 },
        ForgeHttpError::NotFound => GlError::Http { status: 404 },
        ForgeHttpError::Status { status } => GlError::Http { status },
        ForgeHttpError::Timeout => GlError::Timeout,
        ForgeHttpError::BodyTooLarge => GlError::TooLarge,
        ForgeHttpError::UnknownOutcome => GlError::UnknownOutcome,
        ForgeHttpError::Decode => GlError::Decode,
        ForgeHttpError::Fenced(error) => GlError::Forge(error),
        ForgeHttpError::CrossOrigin
        | ForgeHttpError::InvalidRequest
        | ForgeHttpError::Redirected { .. }
        | ForgeHttpError::Transport => GlError::Transport,
    }
}

/// One answer: status 2xx, its headers and body.
pub(crate) struct Answer {
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(&self) -> Result<Value, GlError> {
        serde_json::from_slice(&self.body).map_err(|_| GlError::Decode)
    }
    pub fn text(&self) -> Result<&str, GlError> {
        std::str::from_utf8(&self.body).map_err(|_| GlError::Decode)
    }
}

/// The admitted credential bound to its origin. Every request goes to this origin only.
#[derive(Clone)]
pub(crate) struct GitLabApi {
    http: ForgeHttpClient,
    token: SecretValue,
    identity: CredentialIdentity,
    fence: Option<DispatchFence>,
    binding: Option<std::sync::Arc<super::checkout::Binding>>,
    /// Mutating requests of this call handed to the transport and not refused by its fence.
    wrote: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl std::fmt::Debug for GitLabApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitLabApi")
            .field("origin", &self.http.origin())
            .finish_non_exhaustive()
    }
}

impl GitLabApi {
    pub fn new(http: ForgeHttpClient, token: SecretValue, identity: CredentialIdentity) -> Self {
        Self {
            http,
            token,
            identity,
            fence: None,
            binding: None,
            wrote: Default::default(),
        }
    }

    /// Check `fence` immediately before every request: a credential replaced or revoked since
    /// admission sends nothing more (the helper fenced each frame write the same way).
    pub fn with_fence(mut self, fence: DispatchFence) -> Self {
        self.fence = Some(fence);
        self
    }

    /// Whether a mutating request of this call may have been written: one was handed to the
    /// transport and its fence did not refuse it. A failure before that is not an unknown outcome.
    pub(crate) fn wrote(&self) -> bool {
        self.wrote.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// Re-prove the checkout binding before every request, as the helper re-read the folder's
    /// remotes before each glab child (`gitlab.ts` `binding.run`).
    pub(crate) fn with_binding(mut self, binding: super::checkout::Binding) -> Self {
        self.binding = Some(std::sync::Arc::new(binding));
        self
    }

    pub fn origin(&self) -> &str {
        self.http.origin()
    }

    /// The admitted credential (diff resume cursors are scoped to it, as in `diff-frame.ts`).
    pub(crate) fn identity(&self) -> &CredentialIdentity {
        &self.identity
    }

    /// The token, only to check that an answer does not echo it.
    pub(crate) fn token(&self) -> &SecretValue {
        &self.token
    }

    /// `GET /api/v4/<path>` capped at [RAW_LIMIT]; an oversized paged list is re-read in parts.
    pub async fn get(&self, path: &str) -> Result<Answer, GlError> {
        match self.get_capped(path, RAW_LIMIT).await {
            Err(GlError::TooLarge) => match PagedPath::parse(path) {
                Some(paged) => self.split_page(&paged).await,
                None => Err(GlError::TooLarge),
            },
            other => other,
        }
    }

    /// `GET /api/v4/<path>` whose body must stay within `cap` bytes (never re-paged).
    pub async fn get_capped(&self, path: &str, cap: usize) -> Result<Answer, GlError> {
        let answer = self
            .send(ForgeMethod::Get, &rest_path(path)?, None, false)
            .await?;
        if answer.body.len() > cap {
            return Err(GlError::TooLarge);
        }
        Ok(answer)
    }

    /// `get` decoded as JSON.
    pub async fn get_json(&self, path: &str) -> Result<Value, GlError> {
        self.get(path).await?.json()
    }

    /// `POST /api/graphql` with `{query, variables}`. GitLab answers GraphQL errors with 200; the
    /// caller's decoder judges `data`/`errors` as v1 did.
    pub async fn graphql(&self, query: &str, variables: Value) -> Result<Answer, GlError> {
        let body = serde_json::json!({"query": query, "variables": variables});
        let answer = self
            .send(
                ForgeMethod::Post,
                "/api/graphql",
                Some(&body),
                graphql_writes(query),
            )
            .await;
        // A GraphQL read is sent once like a mutation; an unknown outcome of a read is a failure.
        answer.map_err(|error| match error {
            GlError::UnknownOutcome => GlError::Transport,
            other => other,
        })
    }

    /// A REST mutation (`POST`, `PUT`, `DELETE`) sent at most once.
    pub async fn mutate(
        &self,
        method: ForgeMethod,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, GlError> {
        if method.is_read() {
            return Err(GlError::Transport);
        }
        // gitlab.ts `validCommand` refused any mutation path containing `..`, even inside a name.
        if path.split('?').next().unwrap_or("").contains("..") {
            return Err(GlError::Transport);
        }
        self.send(method, &rest_path(path)?, body, true).await
    }

    /// `writes`: the request may change state (a REST mutation or a GraphQL mutation); only such
    /// a request counts toward [GitLabApi::wrote].
    async fn send(
        &self,
        method: ForgeMethod,
        path_and_query: &str,
        body: Option<&Value>,
        writes: bool,
    ) -> Result<Answer, GlError> {
        let url = self.http.url(path_and_query).map_err(from_http)?;
        let mut request = ForgeRequest::new(method, url)
            .auth(ForgeAuth::bearer(&self.token))
            .credential(&self.identity)
            .interactive();
        if let Some(body) = body {
            request = request.json(body);
        }
        // The fence also rides on the request, so the client checks it again once connected,
        // even from the spawned revert-branch cleanup that runs outside the dispatch's task.
        if let Some(fence) = &self.fence {
            request = request.fence(fence.clone());
        }
        if let Some(binding) = &self.binding {
            binding.check().await.map_err(GlError::Forge)?;
        }
        // The request is fully built; nothing awaits between the fence check and the send.
        if let Some(fence) = &self.fence {
            fence.run(|| ()).map_err(GlError::Forge)?;
        }
        if writes {
            self.wrote.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let response = match self.http.send(request).await {
            Ok(response) => response,
            Err(ForgeHttpError::Fenced(error)) => {
                // The connector refused it: it was never written.
                if writes {
                    self.wrote.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                }
                return Err(GlError::Forge(error));
            }
            Err(error) => return Err(from_http(error)),
        };
        let status = response.status();
        if (200..300).contains(&status) {
            let headers = response.headers().clone();
            return Ok(Answer {
                headers,
                body: response.into_body(),
            });
        }
        // glab's stderr carried GitLab's message; the helper classified rate limits by its text
        // (apps/forge-helper/src/host/process.ts) whatever the status.
        let limited = rate_limit_text(response.body());
        let error = response
            .error_for_status()
            .err()
            .map_or(GlError::Http { status }, from_http);
        Err(match error {
            GlError::Http { .. } if limited => GlError::RateLimited { retry_at: None },
            other => other,
        })
    }

    async fn split_page(&self, paged: &PagedPath) -> Result<Answer, GlError> {
        let mut state = SplitState {
            items: Vec::new(),
            bytes: 0,
            headers: HeaderMap::new(),
        };
        match self
            .split(paged, paged.per_page, paged.page, &mut state)
            .await?
        {
            Range::TooLarge => Err(GlError::TooLarge),
            Range::Invalid => Err(GlError::Transport),
            Range::Full | Range::Short => Ok(Answer {
                headers: state.headers,
                body: serde_json::to_vec(&Value::Array(state.items))
                    .map_err(|_| GlError::Transport)?,
            }),
        }
    }

    /// Reads `[(page-1)*size, page*size)` as `factor` aligned sub-pages, in order.
    fn split<'a>(
        &'a self,
        paged: &'a PagedPath,
        size: usize,
        page: usize,
        state: &'a mut SplitState,
    ) -> futures_util::future::BoxFuture<'a, Result<Range, GlError>> {
        Box::pin(async move {
            if size == 1 {
                return Ok(Range::TooLarge);
            }
            let factor = smallest_factor(size);
            let sub = size / factor;
            for index in 0..factor {
                let sub_page = (page - 1) * factor + 1 + index;
                let outcome = match self.get_capped(&paged.at(sub, sub_page), RAW_LIMIT).await {
                    Err(GlError::TooLarge) => self.split(paged, sub, sub_page, state).await?,
                    Err(error) => return Err(error),
                    Ok(answer) => state.take(answer, sub)?,
                };
                if outcome != Range::Full {
                    return Ok(outcome);
                }
            }
            Ok(Range::Full)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Range {
    Full,
    Short,
    TooLarge,
    Invalid,
}

struct SplitState {
    items: Vec<Value>,
    bytes: usize,
    headers: HeaderMap,
}

impl SplitState {
    fn take(&mut self, answer: Answer, size: usize) -> Result<Range, GlError> {
        self.bytes += answer.body.len();
        if self.bytes > PAGED_TOTAL_LIMIT {
            return Ok(Range::TooLarge);
        }
        // A sub-page that is not UTF-8 cannot be joined faithfully.
        if std::str::from_utf8(&answer.body).is_err() {
            return Err(GlError::Transport);
        }
        let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&answer.body) else {
            return Ok(Range::Invalid);
        };
        if items.len() > size {
            return Ok(Range::Invalid);
        }
        let short = items.len() < size;
        self.items.extend(items);
        self.headers = answer.headers;
        Ok(if short { Range::Short } else { Range::Full })
    }
}

fn smallest_factor(value: usize) -> usize {
    let mut factor = 2;
    while factor * factor <= value {
        if value.is_multiple_of(factor) {
            return factor;
        }
        factor += 1;
    }
    value
}

/// A list path with exactly one `per_page` (2..=100) and one positive `page`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PagedPath {
    path: String,
    parts: Vec<String>,
    per_page: usize,
    page: usize,
}

impl PagedPath {
    pub fn parse(raw: &str) -> Option<Self> {
        let (path, query) = raw.split_once('?')?;
        if path == "graphql" {
            return None;
        }
        let parts: Vec<String> = query.split('&').map(str::to_owned).collect();
        let sizes: Vec<&String> = parts
            .iter()
            .filter(|p| p.starts_with("per_page="))
            .collect();
        let pages: Vec<&String> = parts.iter().filter(|p| p.starts_with("page=")).collect();
        let ([size], [page]) = (sizes.as_slice(), pages.as_slice()) else {
            return None;
        };
        let per_page = positive(&size["per_page=".len()..])?;
        let page = positive(&page["page=".len()..])?;
        if !(2..=MAX_PAGE_SIZE).contains(&per_page) {
            return None;
        }
        Some(Self {
            path: path.to_owned(),
            parts,
            per_page,
            page,
        })
    }

    pub fn at(&self, per_page: usize, page: usize) -> String {
        let query: Vec<String> = self
            .parts
            .iter()
            .map(|part| {
                if part.starts_with("per_page=") {
                    format!("per_page={per_page}")
                } else if part.starts_with("page=") {
                    format!("page={page}")
                } else {
                    part.clone()
                }
            })
            .collect();
        format!("{}?{}", self.path, query.join("&"))
    }
}

fn positive(value: &str) -> Option<usize> {
    let valid = !value.is_empty()
        && value.len() <= 9
        && !value.starts_with('0')
        && value.bytes().all(|b| b.is_ascii_digit());
    valid.then(|| value.parse().ok()).flatten()
}

/// `/api/v4/<path>` for a relative API path; an absolute or scheme-bearing path is refused.
/// Whether a GraphQL document may change state. Only a document that opens with the `query`
/// keyword is a read; anything else (a `mutation`, or a shape this cannot tell) counts as a write.
fn graphql_writes(query: &str) -> bool {
    query
        .trim_start()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        != Some("query")
}

fn rest_path(path: &str) -> Result<String, GlError> {
    let route = path.split('?').next().unwrap_or("");
    if path.is_empty()
        || path.starts_with('/')
        || path.contains("://")
        || route
            .split('/')
            .any(|segment| matches!(segment, "" | "." | ".."))
    {
        return Err(GlError::Transport);
    }
    Ok(format!("/api/v4/{path}"))
}

/// `process.ts` `classify`: GitLab's message names a rate limit.
fn rate_limit_text(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(body).to_lowercase();
    [
        "api rate limit",
        "rate limit exceeded",
        "secondary rate limit",
        "too many requests",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
}

/// `encodeURIComponent`: everything but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` percent-encoded (UTF-8).
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// v1 `projectPath`: the trimmed repository path as one URL component.
pub(crate) fn project_path(repository: &str) -> String {
    encode_component(repository.trim())
}

/// v1 `gitLabQuery.query`: `URLSearchParams` serialization (`application/x-www-form-urlencoded`).
pub(crate) fn query(params: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params.iter().copied())
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_encoded_like_the_helper() {
        assert_eq!(project_path(" group/sub/repo "), "group%2Fsub%2Frepo");
        assert_eq!(encode_component("a b+c~(d)"), "a%20b%2Bc~(d)");
        assert_eq!(
            query(&[("per_page", "100"), ("search", "a b&c")]),
            "per_page=100&search=a+b%26c"
        );
        assert!(rest_path("/projects").is_err());
        assert!(rest_path("https://evil").is_err());
        assert!(rest_path("projects/../user").is_err());
        assert!(rest_path("projects//x").is_err());
        assert!(rest_path("projects/group%2Ffoo..bar").is_ok());
        assert!(rate_limit_text(
            br#"{"message":"403 Forbidden - API rate limit exceeded"}"#
        ));
        assert!(!rate_limit_text(br#"{"message":"403 Forbidden"}"#));
        assert_eq!(rest_path("user").unwrap(), "/api/v4/user");
    }

    #[test]
    fn only_plain_paged_lists_are_re_paged() {
        let paged =
            PagedPath::parse("projects/a%2Fb/merge_requests/7/diffs?per_page=30&page=2").unwrap();
        assert_eq!(
            paged.at(15, 3),
            "projects/a%2Fb/merge_requests/7/diffs?per_page=15&page=3"
        );
        assert!(PagedPath::parse("graphql?per_page=30&page=1").is_none());
        assert!(PagedPath::parse("projects/x?per_page=1&page=1").is_none());
        assert!(PagedPath::parse("projects/x?per_page=30").is_none());
        assert!(PagedPath::parse("projects/x?per_page=30&page=1&page=2").is_none());
        assert_eq!(smallest_factor(30), 2);
        assert_eq!(smallest_factor(15), 3);
        assert_eq!(smallest_factor(7), 7);
    }

    #[test]
    fn errors_follow_the_helper_taxonomy() {
        assert_eq!(
            GlError::Http { status: 404 }.into_forge(),
            ForgeError::Transport
        );
        assert_eq!(
            GlError::Http { status: 401 }.into_forge(),
            ForgeError::Transport
        );
        assert_eq!(GlError::TooLarge.into_forge(), ForgeError::PayloadTooLarge);
        assert_eq!(
            GlError::RateLimited { retry_at: Some(5) }.into_forge(),
            ForgeError::RateLimited { retry_at: Some(5) }
        );
    }

    /// Step 6A review: only a request that may change state counts as written, so a refused
    /// mutation after a GraphQL read still answers the fence's error.
    #[tokio::test]
    async fn only_writes_count_as_written() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut buf, mut pending) = (vec![0u8; 65536], Vec::new());
                    loop {
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        pending.extend_from_slice(&buf[..n]);
                        while let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head =
                                String::from_utf8_lossy(&pending[..end]).to_ascii_lowercase();
                            let length = head
                                .lines()
                                .find_map(|line| line.strip_prefix("content-length:"))
                                .and_then(|value| value.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if pending.len() < end + 4 + length {
                                break;
                            }
                            pending.drain(..end + 4 + length);
                            let answer = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
                            if socket.write_all(answer).await.is_err() {
                                return;
                            }
                        }
                    }
                });
            }
        });
        let api = || {
            let http = crate::forge::native::ForgeHttpClient::new(
                &origin,
                crate::forge::native::ForgeHttpConfig {
                    system_proxy: false,
                    ..Default::default()
                },
            )
            .unwrap();
            let identity = crate::forge::credentials::CredentialSnapshot::external(
                crate::forge::credentials::CredentialMetadata {
                    provider: "gitlab".into(),
                    origin: origin.clone(),
                    account: Some("octo".into()),
                    secret_kind: None,
                },
                SecretValue::new("t"),
            )
            .unwrap()
            .identity()
            .clone();
            GitLabApi::new(http, SecretValue::new("t"), identity)
        };
        let reads = api();
        reads.get("user").await.unwrap();
        reads
            .graphql(
                "query($a: ID!) { project(fullPath: $a) { id } }",
                serde_json::json!({}),
            )
            .await
            .unwrap();
        assert!(!reads.wrote(), "a GraphQL query is a read");
        let graphql = api();
        graphql
            .graphql(
                "mutation($a: ID!) { x(input: {}) { errors } }",
                serde_json::json!({}),
            )
            .await
            .unwrap();
        assert!(graphql.wrote());
        let rest = api();
        rest.mutate(ForgeMethod::Put, "projects/1", None)
            .await
            .unwrap();
        assert!(rest.wrote());
        assert!(
            graphql_writes("{ project { id } }"),
            "unclear shapes count as writes"
        );
        assert!(!graphql_writes("  query Q { x }"));
        assert!(graphql_writes("queryX { x }"));
    }
}
