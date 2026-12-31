//! Host-side HTTPS requests whose credential stays inside the host.

mod address;
mod scrub;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use goat2_contracts::{SecretPlaintext, ThreadId};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use url::Url;
use zeroize::Zeroizing;

use crate::vault::{ManagedSecretsVault, goes_without_card, items::is_listed_by_name};

pub use address::is_public_address;
pub use scrub::SecretScrubber;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_BYTES: usize = 256 * 1024;
const MIN_SECRET_BYTES: usize = 8;
const MAX_TIMEOUT: Duration = Duration::from_secs(60);
const MIN_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_USERNAME_BYTES: usize = 256;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecretBinding {
    /// The Vault entry, only from a read of its value.
    pub entry_id: String,
    pub domain: String,
    /// Exact host names, https on port 443 only.
    pub allowed_hosts: Vec<String>,
    pub methods: Option<Vec<String>>,
    pub path_prefix: Option<String>,
}

impl fmt::Debug for SecretBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretBinding")
            .field("domain", &self.domain)
            .field("allowed_hosts", &self.allowed_hosts)
            .field("methods", &self.methods)
            .field("path_prefix", &self.path_prefix)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SecretFetchRequest {
    pub secret: String,
    pub url: String,
    pub method: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub username: Option<String>,
    pub body: Option<String>,
    pub timeout: Duration,
    pub max_bytes: usize,
}

impl fmt::Debug for SecretFetchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretFetchRequest")
            .field("secret", &"<redacted>")
            .field("url", &self.url)
            .field("method", &self.method)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("username", &self.username)
            .field("body", &self.body.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

impl Default for SecretFetchRequest {
    fn default() -> Self {
        Self {
            secret: String::new(),
            url: String::new(),
            method: None,
            headers: BTreeMap::new(),
            username: None,
            body: None,
            timeout: DEFAULT_TIMEOUT,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

pub trait SecretFetchVault: Send + Sync {
    /// Where the secret may go, by the list alone. Only [Self::read_secret_value] proves it.
    fn find_binding(&self, name: &str) -> Result<Option<SecretBinding>, SecretFetchError>;
    /// The value and where it was saved for, from one read.
    fn read_secret_value(
        &self,
        name: &str,
    ) -> Result<Option<(SecretBinding, SecretPlaintext)>, SecretFetchError>;
    /// Writes down that the value goes to the site of `url`. After an error it must not go.
    fn record_use(&self, saved: &SecretBinding, url: &Url) -> Result<(), SecretFetchError>;
}

#[async_trait]
pub trait HostResolver: Send + Sync {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, SecretFetchError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemHostResolver;

#[async_trait]
impl HostResolver for SystemHostResolver {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, SecretFetchError> {
        tokio::net::lookup_host((host, port))
            .await
            .map(|iter| iter.collect())
            .map_err(|_| SecretFetchError::DnsFailed)
    }
}

pub struct ManagedSecretsVaultAdapter<'a> {
    vault: &'a ManagedSecretsVault,
    thread: ThreadId,
    without_card: bool,
}

impl<'a> ManagedSecretsVaultAdapter<'a> {
    /// `thread` is where the agent asks, for the Vault's history. With `without_card` no person was asked, so each read
    /// gives the value only while its own record says "use without asking" or has no rule.
    pub fn new(vault: &'a ManagedSecretsVault, thread: ThreadId, without_card: bool) -> Self {
        Self {
            vault,
            thread,
            without_card,
        }
    }
}

impl fmt::Debug for ManagedSecretsVaultAdapter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ManagedSecretsVaultAdapter")
    }
}

impl SecretFetchVault for ManagedSecretsVaultAdapter<'_> {
    fn find_binding(&self, name: &str) -> Result<Option<SecretBinding>, SecretFetchError> {
        let entries = self
            .vault
            .list()
            .map_err(|_| SecretFetchError::VaultUnavailable)?;
        Ok(entries
            .into_iter()
            .find(|entry| entry.name == name && is_listed_by_name(entry))
            .map(|entry| SecretBinding {
                domain: entry.domain.unwrap_or_default(),
                allowed_hosts: entry.vault.map(|v| v.allowed_hosts).unwrap_or_default(),
                ..Default::default()
            }))
    }

    fn read_secret_value(
        &self,
        name: &str,
    ) -> Result<Option<(SecretBinding, SecretPlaintext)>, SecretFetchError> {
        let named = self.vault.read_named(name);
        Ok(named
            .map_err(|_| SecretFetchError::VaultUnavailable)?
            .filter(|named| !self.without_card || goes_without_card(named.rule().as_ref()))
            .map(|named| {
                let binding = SecretBinding {
                    entry_id: named.id,
                    domain: named.domain.unwrap_or_default(),
                    allowed_hosts: named.allowed_hosts,
                    ..Default::default()
                };
                (binding, named.value)
            }))
    }

    fn record_use(&self, saved: &SecretBinding, url: &Url) -> Result<(), SecretFetchError> {
        let origin = url.origin().ascii_serialization();
        let (id, thread) = (&saved.entry_id, Some(&self.thread));
        let written = (self.vault).record_use(id, thread, &origin, self.without_card);
        written.map_err(|error| match error {
            crate::vault::VaultError::NotFound | crate::vault::VaultError::Refused => {
                SecretFetchError::SecretUnavailable
            }
            _ => SecretFetchError::VaultUnavailable,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SecretFetchResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub final_url: String,
    pub body: String,
    pub truncated: bool,
}

impl fmt::Debug for SecretFetchResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretFetchResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("final_url", &self.final_url)
            .field("body", &self.body)
            .field("truncated", &self.truncated)
            .finish()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SecretFetchError {
    #[error("The request URL is invalid.")]
    InvalidUrl,
    #[error("The request is not allowed for this secret.")]
    HostNotAllowed,
    #[error("The request contains an unsupported placeholder.")]
    PlaceholderRefused,
    #[error("The request method is not allowed.")]
    MethodNotAllowed,
    #[error("The request header is not allowed.")]
    HeaderRefused,
    #[error("A credential placeholder is required.")]
    MissingPlaceholder,
    #[error("The secret is unavailable.")]
    SecretUnavailable,
    #[error("The secret is too short for safe scrubbing.")]
    SecretTooShort,
    #[error("The DNS lookup failed.")]
    DnsFailed,
    #[error("The resolved address is not public.")]
    PrivateAddress,
    #[error("The response redirected.")]
    RedirectRefused,
    #[error("The response encoding is not supported.")]
    EncodingRefused,
    #[error("The response status is not supported.")]
    UnsupportedResponse,
    #[error("The response body is invalid.")]
    InvalidBody,
    #[error("The request timed out.")]
    Timeout,
    #[error("The request failed.")]
    RequestFailed,
    #[error("The secrets vault is unavailable.")]
    VaultUnavailable,
}

impl fmt::Debug for SecretFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl SecretFetchError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_url",
            Self::HostNotAllowed => "host_not_allowed",
            Self::PlaceholderRefused => "placeholder_refused",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::HeaderRefused => "header_refused",
            Self::MissingPlaceholder => "missing_placeholder",
            Self::SecretUnavailable => "secret_unavailable",
            Self::SecretTooShort => "secret_too_short",
            Self::DnsFailed => "dns_failed",
            Self::PrivateAddress => "private_address",
            Self::RedirectRefused => "redirect_refused",
            Self::EncodingRefused => "encoding_refused",
            Self::UnsupportedResponse => "unsupported_response",
            Self::InvalidBody => "invalid_body",
            Self::Timeout => "timeout",
            Self::RequestFailed => "request_failed",
            Self::VaultUnavailable => "vault_unavailable",
        }
    }
}

/// Performs one bounded HTTPS request using a vault secret.
pub async fn fetch_secret<V: SecretFetchVault>(
    vault: &V,
    request: SecretFetchRequest,
) -> Result<SecretFetchResponse, SecretFetchError> {
    execute(
        vault,
        &SystemHostResolver,
        request,
        address::is_public_address,
        |client| client,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn fetch_with_policy<V, R, P, C>(
    vault: &V,
    resolver: &R,
    request: SecretFetchRequest,
    address_policy: P,
    configure: C,
) -> Result<SecretFetchResponse, SecretFetchError>
where
    V: SecretFetchVault,
    R: HostResolver,
    P: Fn(SocketAddr) -> bool + Copy,
    C: Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
{
    execute(vault, resolver, request, address_policy, configure).await
}

async fn execute<V, R, P, C>(
    vault: &V,
    resolver: &R,
    request: SecretFetchRequest,
    address_policy: P,
    configure: C,
) -> Result<SecretFetchResponse, SecretFetchError>
where
    V: SecretFetchVault,
    R: HostResolver,
    P: Fn(SocketAddr) -> bool + Copy,
    C: Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
{
    let timeout = validate_request(&request)?;
    let url = Url::parse(&request.url).map_err(|_| SecretFetchError::InvalidUrl)?;
    let binding = vault
        .find_binding(&request.secret)?
        .ok_or(SecretFetchError::HostNotAllowed)?;
    validate_binding(&url, &binding, method_name(request.method.as_deref()))?;
    let method = parse_method(request.method.as_deref())?;
    let header_templates = validate_header_templates(&request.headers)?;

    let operation = async {
        let hop = Hop {
            request: &request,
            method: &method,
            header_templates: &header_templates,
        };
        let mut url = url;
        let mut sent: Option<SecretBytes> = None;
        let mut redirects = 0;
        let (response, secret_bytes) = loop {
            // The person can replace the secret while the name resolves, and the list can be edited. The value only goes
            // where the record it came from allows, and one value covers every hop, because one is scrubbed.
            let ready = async {
                let addresses = public_addresses(resolver, &url, address_policy).await?;
                let (saved, secret) = vault
                    .read_secret_value(&request.secret)?
                    .ok_or(SecretFetchError::SecretUnavailable)?;
                validate_binding(&url, &saved, method.as_str())?;
                let secret = SecretBytes::new(secret.as_str().as_bytes());
                let same = |sent: &SecretBytes| sent.as_slice() == secret.as_slice();
                if !sent.as_ref().is_none_or(same) {
                    return Err(SecretFetchError::HostNotAllowed);
                }
                if secret.0.len() < MIN_SECRET_BYTES {
                    return Err(SecretFetchError::SecretTooShort);
                }
                vault.record_use(&saved, &url)?;
                Ok((addresses, saved, secret))
            };
            // After the first hop a site has the value. The error must not say that nothing was sent, because then the
            // same approval would allow the call again.
            let (addresses, saved, secret) = ready.await.map_err(|error| match redirects {
                0 => error,
                _ => SecretFetchError::RedirectRefused,
            })?;
            let response = hop.send(&url, &addresses, &secret, &configure).await?;
            if !response.status().is_redirection() {
                break (response, secret);
            }
            if redirects == MAX_REDIRECTS {
                return Err(SecretFetchError::RedirectRefused);
            }
            redirects += 1;
            url = hop.redirect_target(&response, &url, &saved)?;
            sent = Some(secret);
        };
        if matches!(response.status().as_u16(), 206 | 226) {
            return Err(SecretFetchError::UnsupportedResponse);
        }
        if response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .is_some_and(|value| value != "identity")
        {
            return Err(SecretFetchError::EncodingRefused);
        }
        let sends_basic = header_templates
            .iter()
            .any(|(_, template)| template.contains("{{basic}}"));
        let username = request.username.as_deref().filter(|_| sends_basic);
        let mut scrubber = SecretScrubber::new(secret_bytes.as_slice(), username);
        let name_scrubber = scrubber.for_header_names();
        let mut body = Zeroizing::new(Vec::new());
        let mut truncated = false;
        let mut remaining = request.max_bytes;
        let mut response = response;
        while let Some(chunk) = response.chunk().await.map_err(map_reqwest_error)? {
            truncated = chunk.len() > remaining;
            let kept = chunk.len().min(remaining);
            scrubber.push(&chunk[..kept], &mut body);
            remaining -= kept;
            if truncated {
                break;
            }
        }
        scrubber.finish(&mut body, truncated);
        if truncated
            && let Err(error) = std::str::from_utf8(&body)
            && error.error_len().is_none()
        {
            // The limit can fall inside a character. Drop that character and keep the rest.
            body.truncate(error.valid_up_to());
        }
        if body.contains(&0) {
            return Err(SecretFetchError::InvalidBody);
        }
        let body_text =
            String::from_utf8(body.to_vec()).map_err(|_| SecretFetchError::InvalidBody)?;
        let mut output_headers = BTreeMap::new();
        for (name, value) in response.headers() {
            if name == reqwest::header::SET_COOKIE || name == HeaderName::from_static("set-cookie2")
            {
                continue;
            }
            let scrubbed_name = name_scrubber.scrub_text(name.as_str());
            let scrubbed_value = scrubber.scrub_bytes(value.as_bytes());
            let scrubbed_value = String::from_utf8_lossy(&scrubbed_value);
            // A repeated header is one list, as HTTP defines it.
            output_headers
                .entry(scrubbed_name)
                .and_modify(|value: &mut String| {
                    value.push_str(", ");
                    value.push_str(&scrubbed_value);
                })
                .or_insert_with(|| scrubbed_value.clone().into_owned());
        }
        Ok(SecretFetchResponse {
            status: response.status().as_u16(),
            headers: output_headers,
            final_url: scrubber.scrub_text(response.url().as_str()),
            body: body_text,
            truncated,
        })
    };
    tokio::time::timeout(timeout, operation)
        .await
        .map_err(|_| SecretFetchError::Timeout)?
}

/// Every address of the host, once each of them passed `address_policy`.
async fn public_addresses<R: HostResolver>(
    resolver: &R,
    url: &Url,
    address_policy: impl Fn(SocketAddr) -> bool,
) -> Result<Vec<SocketAddr>, SecretFetchError> {
    let host = url.host_str().ok_or(SecretFetchError::InvalidUrl)?;
    let port = url
        .port_or_known_default()
        .ok_or(SecretFetchError::InvalidUrl)?;
    let addresses = resolver.resolve(host, port).await?;
    if addresses.is_empty() || addresses.iter().any(|addr| !address_policy(*addr)) {
        return Err(SecretFetchError::PrivateAddress);
    }
    Ok(addresses)
}

/// What stays the same for every hop of one request.
struct Hop<'a> {
    request: &'a SecretFetchRequest,
    method: &'a reqwest::Method,
    header_templates: &'a [(String, String)],
}

impl Hop<'_> {
    async fn send(
        &self,
        url: &Url,
        addresses: &[SocketAddr],
        secret: &SecretBytes,
        configure: impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<reqwest::Response, SecretFetchError> {
        let username = self.request.username.as_deref();
        let mut headers = HeaderMap::new();
        for (name, value) in render_headers(self.header_templates, secret, username)? {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| SecretFetchError::HeaderRefused)?;
            let mut value =
                HeaderValue::from_bytes(&value.0).map_err(|_| SecretFetchError::HeaderRefused)?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        headers.insert(
            HeaderName::from_static("accept-encoding"),
            HeaderValue::from_static("identity"),
        );
        let client_builder = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(url.host_str().unwrap_or_default(), addresses);
        // Tests add the certificate of their local server here. The real call changes nothing.
        let client = configure(client_builder)
            .build()
            .map_err(|_| SecretFetchError::RequestFailed)?;
        let mut builder = client
            .request(self.method.clone(), url.clone())
            .headers(headers);
        if let Some(body) = self.request.body.as_deref() {
            builder = builder.body(body.to_owned());
        }
        builder.send().await.map_err(map_reqwest_error)
    }

    /// Where a redirect leads, only for a secret with allowed hosts, a request that changes nothing, and a place that the
    /// secret may go to.
    fn redirect_target(
        &self,
        response: &reqwest::Response,
        from: &Url,
        saved: &SecretBinding,
    ) -> Result<Url, SecretFetchError> {
        let followed = !saved.allowed_hosts.is_empty()
            && self.request.body.is_none()
            && matches!(self.method.as_str(), "GET" | "HEAD")
            && matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308);
        let mut url = response
            .headers()
            .get(reqwest::header::LOCATION)
            .filter(|_| followed)
            .and_then(|location| from.join(location.to_str().ok()?).ok())
            .ok_or(SecretFetchError::RedirectRefused)?;
        url.set_fragment(None);
        validate_url(&url)
            .and_then(|()| validate_binding(&url, saved, self.method.as_str()))
            .map_err(|_| SecretFetchError::RedirectRefused)?;
        Ok(url)
    }
}

fn validate_request(request: &SecretFetchRequest) -> Result<Duration, SecretFetchError> {
    let has_placeholder = |text: &str| text.contains("{{");
    if has_placeholder(&request.url) || request.body.as_deref().is_some_and(has_placeholder) {
        return Err(SecretFetchError::PlaceholderRefused);
    }
    if request.timeout < MIN_TIMEOUT
        || request.timeout > MAX_TIMEOUT
        || request.max_bytes == 0
        || request.max_bytes > MAX_RESPONSE_BYTES
    {
        return Err(SecretFetchError::InvalidUrl);
    }
    if request
        .username
        .as_ref()
        .is_some_and(|name| name.len() > MAX_USERNAME_BYTES)
    {
        return Err(SecretFetchError::HeaderRefused);
    }
    validate_url(&Url::parse(&request.url).map_err(|_| SecretFetchError::InvalidUrl)?)?;
    Ok(request.timeout)
}

fn validate_url(url: &Url) -> Result<(), SecretFetchError> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
        || url
            .host()
            .is_some_and(|host| matches!(host, url::Host::Ipv4(_) | url::Host::Ipv6(_)))
    {
        return Err(SecretFetchError::InvalidUrl);
    }
    Ok(())
}

fn validate_binding(
    url: &Url,
    binding: &SecretBinding,
    method: &str,
) -> Result<(), SecretFetchError> {
    if let Some(prefix) = &binding.path_prefix {
        validate_path_prefix(url.path(), prefix)?;
    }
    if let Some(methods) = &binding.methods
        && !methods
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(method))
    {
        return Err(SecretFetchError::MethodNotAllowed);
    }
    let host = url.host_str().unwrap_or_default();
    let default_port = url.scheme() == "https" && url.port().is_none();
    if default_port && binding.allowed_hosts.iter().any(|allowed| allowed == host) {
        return Ok(());
    }
    if binding.domain.trim().is_empty() {
        return Err(SecretFetchError::HostNotAllowed);
    }
    if let Some(origin) = binding.domain.strip_prefix("https://") {
        let bound = Url::parse(&format!("https://{origin}"))
            .map_err(|_| SecretFetchError::HostNotAllowed)?;
        if bound.path() != "/"
            || bound.query().is_some()
            || bound.fragment().is_some()
            || !bound.username().is_empty()
            || bound.password().is_some()
            || url.origin() != bound.origin()
        {
            return Err(SecretFetchError::HostNotAllowed);
        }
    } else {
        let domain = binding.domain.strip_suffix('.').unwrap_or(&binding.domain);
        if url
            .host_str()
            .is_none_or(|host| !host.eq_ignore_ascii_case(domain))
            || url.port_or_known_default() != Some(443)
        {
            return Err(SecretFetchError::HostNotAllowed);
        }
    }
    Ok(())
}

fn validate_path_prefix(path: &str, prefix: &str) -> Result<(), SecretFetchError> {
    let lower = path.to_ascii_lowercase();
    let base = prefix.strip_suffix('/').unwrap_or(prefix);
    if lower.contains("%2f")
        || lower.contains("%5c")
        || path.split('/').any(|part| part == "." || part == "..")
        || !prefix.starts_with('/')
        || !path
            .strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    {
        return Err(SecretFetchError::HostNotAllowed);
    }
    Ok(())
}

fn parse_method(method: Option<&str>) -> Result<reqwest::Method, SecretFetchError> {
    let method = method_name(method).to_owned();
    if !matches!(
        method.as_str(),
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE"
    ) {
        return Err(SecretFetchError::MethodNotAllowed);
    }
    reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| SecretFetchError::MethodNotAllowed)
}

fn method_name(method: Option<&str>) -> &str {
    method.unwrap_or("GET")
}

fn validate_header_templates(
    headers: &BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, SecretFetchError> {
    let mut has_placeholder = false;
    let mut result = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if name.contains("{{")
            || lower.starts_with("proxy-")
            || matches!(
                lower.as_str(),
                "host"
                    | "connection"
                    | "content-length"
                    | "transfer-encoding"
                    | "upgrade"
                    | "te"
                    | "trailer"
                    | "expect"
            )
        {
            return Err(SecretFetchError::HeaderRefused);
        }
        if matches!(
            lower.as_str(),
            "range"
                | "if-range"
                | "accept-charset"
                | "accept-encoding"
                | "cookie"
                | "x-http-method"
                | "x-http-method-override"
                | "x-method-override"
        ) {
            continue;
        }
        if value.contains("{{secret}}") || value.contains("{{basic}}") {
            has_placeholder = true;
        }
        if value.contains("{{") && !value.contains("{{secret}}") && !value.contains("{{basic}}") {
            return Err(SecretFetchError::PlaceholderRefused);
        }
        result.push((name.clone(), value.clone()));
    }
    if !has_placeholder {
        return Err(SecretFetchError::MissingPlaceholder);
    }
    Ok(result)
}

struct SecretBytes(Zeroizing<Vec<u8>>);
impl SecretBytes {
    fn new(value: &[u8]) -> Self {
        Self(Zeroizing::new(value.to_vec()))
    }
    fn as_slice(&self) -> &[u8] {
        &self.0
    }
}
impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes(<redacted>)")
    }
}

fn render_headers(
    templates: &[(String, String)],
    secret: &SecretBytes,
    username: Option<&str>,
) -> Result<Vec<(String, SecretBytes)>, SecretFetchError> {
    let basic = username.map(|user| {
        let mut value = Zeroizing::new(Vec::with_capacity(user.len() + 1 + secret.0.len()));
        value.extend_from_slice(user.as_bytes());
        value.push(b':');
        value.extend_from_slice(&secret.0);
        SecretBytes(Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .encode(&*value)
                .into_bytes(),
        ))
    });
    let mut output = Vec::with_capacity(templates.len());
    for (name, template) in templates {
        if template.contains("{{basic}}") && basic.is_none() {
            return Err(SecretFetchError::PlaceholderRefused);
        }
        // Reserved up front: a buffer that grows leaves a copy of the secret in the memory it gives back.
        let longest = basic
            .as_ref()
            .map_or(0, |value| value.0.len())
            .max(secret.0.len());
        let holes = template.matches("{{").count();
        let mut bytes = Zeroizing::new(Vec::with_capacity(template.len() + holes * longest));
        let mut rest = template.as_bytes();
        while let Some(pos) = rest.windows(2).position(|window| window == b"{{") {
            bytes.extend_from_slice(&rest[..pos]);
            rest = &rest[pos..];
            if rest.starts_with(b"{{secret}}") {
                bytes.extend_from_slice(&secret.0);
                rest = &rest[10..];
            } else if rest.starts_with(b"{{basic}}") {
                bytes.extend_from_slice(
                    &basic
                        .as_ref()
                        .ok_or(SecretFetchError::PlaceholderRefused)?
                        .0,
                );
                rest = &rest[9..];
            } else {
                return Err(SecretFetchError::PlaceholderRefused);
            }
        }
        bytes.extend_from_slice(rest);
        output.push((name.clone(), SecretBytes(bytes)));
    }
    Ok(output)
}

fn map_reqwest_error(error: reqwest::Error) -> SecretFetchError {
    if error.is_timeout() {
        SecretFetchError::Timeout
    } else {
        SecretFetchError::RequestFailed
    }
}
