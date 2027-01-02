use std::sync::{Arc, Mutex};

use reqwest::header::{self, HeaderValue};

use super::conditional::{CachedRead, ConditionalCache};
use super::fence::{self, fenced};
use super::quota::QuotaGuard;
use super::response::{ForgeResponse, now_ms};
use super::types::{
    ForgeAuth, ForgeHttpConfig, ForgeHttpError, ForgeMethod, ForgeRequest, MAX_READ_RETRIES,
};

/// URL and all plain headers select the representation. Credential scope is keyed separately.
fn conditional_key(request: &ForgeRequest) -> String {
    let mut headers: Vec<(&str, &[u8])> = request
        .headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_bytes()))
        .collect();
    headers.sort();
    let mut key = request.url.as_str().to_owned();
    for (name, value) in headers {
        key.push('\n');
        key.push_str(name);
        key.push(':');
        key.push_str(&String::from_utf8_lossy(value));
    }
    key
}

/// Invalidate again on every mutation exit, globally for unscoped writes.
struct InvalidateOnDrop<'a> {
    etags: &'a Mutex<ConditionalCache>,
    scope: Option<&'a str>,
}

impl InvalidateOnDrop<'_> {
    fn invalidate(&self) {
        let mut cache = self
            .etags
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.scope {
            Some(scope) => cache.invalidate_scope(scope),
            None => cache.invalidate_all(),
        }
    }
}

impl Drop for InvalidateOnDrop<'_> {
    fn drop(&mut self) {
        self.invalidate();
    }
}

/// Clones share an origin (`scheme://host[:port]`), pool, ETag cache and quota guard.
#[derive(Clone)]
pub struct ForgeHttpClient {
    origin: String,
    client: reqwest::Client,
    /// Fenced writes need a fresh connector check, so never use the idle pool (rule 6).
    unpooled: reqwest::Client,
    /// HTTP/1.1 clients selected whenever the persistent H2->H1 fallback table latches this origin.
    h1_client: reqwest::Client,
    h1_unpooled: reqwest::Client,
    config: Arc<ForgeHttpConfig>,
    etags: Arc<Mutex<ConditionalCache>>,
    quota: Option<Arc<QuotaGuard>>,
}

impl std::fmt::Debug for ForgeHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeHttpClient")
            .field("origin", &self.origin)
            .field("quota", &self.quota.as_ref().map(|guard| guard.headers()))
            .finish_non_exhaustive()
    }
}

impl ForgeHttpClient {
    /// `origin` must be an `http`/`https` origin with no user, path, query or fragment.
    pub fn new(origin: &str, config: ForgeHttpConfig) -> Result<Self, ForgeHttpError> {
        Self::build(origin, config, |builder| builder)
    }

    /// Tests: resolve names with `resolver` (e.g. one that waits) instead of the system resolver.
    #[cfg(test)]
    pub(crate) fn with_resolver<R: reqwest::dns::Resolve + 'static>(
        origin: &str,
        config: ForgeHttpConfig,
        resolver: Arc<R>,
    ) -> Result<Self, ForgeHttpError> {
        Self::build(origin, config, move |builder| {
            builder.dns_resolver(resolver.clone())
        })
    }

    fn build(
        origin: &str,
        config: ForgeHttpConfig,
        customize: impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<Self, ForgeHttpError> {
        let parsed = url::Url::parse(origin).map_err(|_| ForgeHttpError::InvalidRequest)?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none_or(str::is_empty)
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.path() != "/"
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(ForgeHttpError::InvalidRequest);
        }
        let client = |pooled: bool, force_h1: bool| {
            let mut builder = goat2_host_kit::outbound::hardened_client_builder_for(&parsed, None)
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .referer(false)
                .connect_timeout(config.connect_timeout)
                .timeout(config.timeout)
                .user_agent(config.user_agent.clone())
                .connector_layer(fence::FenceLayer);
            if !pooled {
                builder = builder.pool_max_idle_per_host(0);
            }
            if force_h1 {
                builder = builder.http1_only();
            }
            if !config.system_proxy {
                builder = builder.no_proxy();
            }
            customize(builder)
                .build()
                .map_err(|_| ForgeHttpError::Transport)
        };
        Ok(Self {
            origin: parsed.origin().ascii_serialization(),
            client: client(true, false)?,
            unpooled: client(false, false)?,
            h1_client: client(true, true)?,
            h1_unpooled: client(false, true)?,
            etags: Arc::new(Mutex::new(ConditionalCache::new(
                config.conditional_entries,
                config.conditional_bytes,
            ))),
            config: Arc::new(config),
            quota: None,
        })
    }

    /// Admit every attempt through `guard`. Requests then need a credential scope.
    pub fn with_quota(mut self, guard: Arc<QuotaGuard>) -> Self {
        self.quota = Some(guard);
        self
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn quota(&self) -> Option<&Arc<QuotaGuard>> {
        self.quota.as_ref()
    }

    /// A URL on this origin from an absolute path (with optional query). `//host` is refused.
    pub fn url(&self, path_and_query: &str) -> Result<url::Url, ForgeHttpError> {
        if !path_and_query.starts_with('/')
            || path_and_query.starts_with("//")
            || path_and_query.contains(['#', '\\'])
            || path_and_query.chars().any(char::is_control)
        {
            return Err(ForgeHttpError::InvalidRequest);
        }
        let url = url::Url::parse(&format!("{}{path_and_query}", self.origin))
            .map_err(|_| ForgeHttpError::InvalidRequest)?;
        self.check_url(&url)?;
        Ok(url)
    }

    fn check_url(&self, url: &url::Url) -> Result<(), ForgeHttpError> {
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return Err(ForgeHttpError::InvalidRequest);
        }
        if url.origin().ascii_serialization() != self.origin {
            return Err(ForgeHttpError::CrossOrigin);
        }
        Ok(())
    }

    /// Send under the rules in the module docs.
    pub async fn send(&self, request: ForgeRequest) -> Result<ForgeResponse, ForgeHttpError> {
        if request.invalid
            || (request.conditional
                && (request.method != ForgeMethod::Get || request.scope.is_none()))
            || (self.quota.is_some() && request.scope.is_none())
        {
            return Err(ForgeHttpError::InvalidRequest);
        }
        self.check_url(&request.url)?;
        let auth = request
            .auth
            .as_ref()
            .map(ForgeAuth::header_value)
            .transpose()?;
        let mutation = !request.method.is_read();
        let fence = request.fence.clone().or_else(fence::ambient);
        let use_unpooled = fence.is_some() && mutation;
        // A mutation makes every cached read of its credential suspect, before and after it runs.
        let _invalidate = mutation.then(|| {
            let guard = InvalidateOnDrop {
                etags: &self.etags,
                scope: request.scope.as_deref(),
            };
            guard.invalidate();
            guard
        });
        let cache_key = conditional_key(&request);
        let mut max_attempts = if mutation {
            1
        } else {
            1 + self.config.read_retries.min(MAX_READ_RETRIES)
        };
        let mut unconditional = false;
        let mut attempt = 0;
        while attempt < max_attempts {
            attempt += 1;
            let last = attempt == max_attempts;
            let permit = match (&self.quota, &request.scope) {
                (Some(guard), Some(scope)) => {
                    Some(guard.admit(scope, request.priority, now_ms())?)
                }
                _ => None,
            };
            let (cached, generation) = match (&request.scope, request.conditional) {
                (Some(scope), true) => {
                    let cache = self.etag_cache();
                    let cached = (!unconditional)
                        .then(|| cache.get(scope, &cache_key))
                        .flatten();
                    (cached, cache.generation(scope))
                }
                _ => (None, 0),
            };
            let prefer_h1 =
                goat2_host_kit::outbound::shared_h2_fallback_store().prefers_http1(&request.url);
            let transport = match (use_unpooled, prefer_h1) {
                (true, true) => &self.h1_unpooled,
                (true, false) => &self.unpooled,
                (false, true) => &self.h1_client,
                (false, false) => &self.client,
            };
            let mut builder = transport.request(request.method.as_reqwest(), request.url.clone());
            if let Some(value) = &auth
                && let Some(auth) = &request.auth
            {
                builder = builder.header(auth.name.clone(), value.clone());
            }
            for (name, value) in &request.headers {
                builder = builder.header(name.clone(), value.clone());
            }
            if let Some(cached) = &cached
                && let Ok(etag) = HeaderValue::from_str(&cached.etag)
            {
                builder = builder.header(header::IF_NONE_MATCH, etag);
            }
            if let Some((body, content_type)) = &request.body {
                builder = builder
                    .header(header::CONTENT_TYPE, *content_type)
                    .body(body.clone());
            }
            // Never await between check and send. New connections check again after setup.
            let sent = match &fence {
                Some(fence) => {
                    fence.run(|| ()).map_err(ForgeHttpError::Fenced)?;
                    fenced(fence.clone(), builder.send()).await
                }
                None => builder.send().await,
            };
            let response = match sent {
                Ok(response) => response,
                Err(error) => {
                    drop(permit);
                    let _ =
                        goat2_host_kit::outbound::observe_reqwest_error(&request.url, &error, None);
                    // The connector dropped the new connection unused: nothing was written.
                    if let Some(kind) = fence::refused(&error) {
                        return Err(ForgeHttpError::Fenced(kind));
                    }
                    if !mutation
                        && let Some(fence) = &fence
                        && let Err(kind) = fence.run(|| ())
                    {
                        return Err(ForgeHttpError::Fenced(kind));
                    }
                    if mutation {
                        // Only a failed connect proves nothing was sent.
                        return Err(if error.is_connect() && !error.is_timeout() {
                            ForgeHttpError::Transport
                        } else {
                            ForgeHttpError::UnknownOutcome
                        });
                    }
                    if last {
                        return Err(if error.is_timeout() {
                            ForgeHttpError::Timeout
                        } else {
                            ForgeHttpError::Transport
                        });
                    }
                    self.backoff(attempt).await;
                    continue;
                }
            };
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            if let Some(permit) = permit {
                permit.observe(&headers, now_ms());
            }
            if mutation && !(200..300).contains(&status) && !(400..500).contains(&status) {
                // A redirect, a 5xx or anything else after the write left: it may have been applied.
                return Err(ForgeHttpError::UnknownOutcome);
            }
            if (300..400).contains(&status) && status != 304 && !request.manual_redirects {
                return Err(ForgeHttpError::Redirected { status });
            }
            let body = if request.method == ForgeMethod::Head {
                Ok(Vec::new())
            } else {
                read_body(response, self.config.max_body_bytes).await
            };
            let body = match body {
                Ok(body) => body,
                // The write was answered but the answer is unreadable: its outcome is unknown.
                Err(_) if mutation => return Err(ForgeHttpError::UnknownOutcome),
                Err(ForgeHttpError::BodyTooLarge) => return Err(ForgeHttpError::BodyTooLarge),
                Err(error) if last => return Err(error),
                Err(_) => {
                    self.backoff(attempt).await;
                    continue;
                }
            };
            // Pooled reads may skip the connector check. Discard stale replies before caching.
            if !mutation
                && let Some(fence) = &fence
                && let Err(kind) = fence.run(|| ())
            {
                return Err(ForgeHttpError::Fenced(kind));
            }
            if !mutation && matches!(status, 500 | 502 | 503 | 504) && !last {
                self.backoff(attempt).await;
                continue;
            }
            if status == 304 {
                let Some(cached) = cached else {
                    // A 304 to a request that carried no ETag is not a valid answer.
                    return Err(ForgeHttpError::Status { status });
                };
                let current = request
                    .scope
                    .as_ref()
                    .is_some_and(|scope| self.etag_cache().generation(scope) == generation);
                if !current {
                    // A write invalidated the ETag. Retry once beyond budget without it.
                    if !unconditional {
                        unconditional = true;
                        max_attempts += 1;
                        continue;
                    }
                    return Err(ForgeHttpError::Status { status });
                }
                return Ok(ForgeResponse {
                    status: cached.status,
                    headers,
                    body: cached.body,
                    from_cache: true,
                    attempts: attempt,
                });
            }
            if request.conditional
                && let Some(scope) = &request.scope
            {
                let etag = headers
                    .get(header::ETAG)
                    .and_then(|value| value.to_str().ok());
                let mut cache = self.etag_cache();
                match etag {
                    Some(etag) if status == 200 => cache.put_if_current(
                        scope,
                        &cache_key,
                        generation,
                        CachedRead {
                            etag: etag.to_owned(),
                            status,
                            body: body.clone(),
                        },
                    ),
                    _ => cache.remove(scope, &cache_key),
                }
            }
            return Ok(ForgeResponse {
                status,
                headers,
                body,
                from_cache: false,
                attempts: attempt,
            });
        }
        Err(ForgeHttpError::Transport)
    }

    /// Cached ETag entries (tests and diagnostics).
    pub fn conditional_entries(&self) -> usize {
        self.etag_cache().len()
    }

    fn etag_cache(&self) -> std::sync::MutexGuard<'_, ConditionalCache> {
        self.etags
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn backoff(&self, attempt: u8) {
        let wait = self.config.retry_backoff.saturating_mul(u32::from(attempt));
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

async fn read_body(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, ForgeHttpError> {
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(ForgeHttpError::BodyTooLarge);
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > max {
                    return Err(ForgeHttpError::BodyTooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(body),
            Err(error) if error.is_timeout() => return Err(ForgeHttpError::Timeout),
            Err(_) => return Err(ForgeHttpError::Transport),
        }
    }
}
