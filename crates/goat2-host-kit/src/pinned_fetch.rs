//! A fresh, direct connection for each GET hop. The URL retains its original
//! host for certificate validation, SNI and Host. No ambient proxies or DNS fallback.
use crate::channel_ssrf::{CHANNEL_ATTACHMENT_MAX_REDIRECTS, is_forbidden_ip};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use tokio::time::Instant;
use url::{Host, Url};

/// How long one hop of [pinned_fetch] may take.
const HOP_TIMEOUT: Duration = Duration::from_secs(30);
/// What no caller of [pinned_fetch_https_allowed] sets: a credential, and the names of the host and of GOAT.
const REFUSED_HEADERS: [HeaderName; 5] = [
    header::AUTHORIZATION,
    header::PROXY_AUTHORIZATION,
    header::COOKIE,
    header::HOST,
    header::USER_AGENT,
];

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("invalid fetch URL")]
    InvalidUrl,
    #[error("invalid fetch header")]
    InvalidHeader,
    #[error("host is not on the list of this fetch")]
    HostNotAllowed,
    #[error("address forbidden by policy")]
    ForbiddenAddress,
    #[error("host lookup failed")]
    Resolution,
    #[error("redirect refused")]
    Redirect,
    #[error("HTTP request failed")]
    Transport,
}

pub(super) fn checked(
    ips: Vec<IpAddr>,
    port: u16,
    exceptions: &[IpAddr],
) -> Result<Vec<SocketAddr>, FetchError> {
    if ips.is_empty() {
        return Err(FetchError::Resolution);
    }
    ips.into_iter()
        .map(|ip| {
            let private = match ip {
                IpAddr::V4(v) => v.is_private(),
                IpAddr::V6(v) => v.is_unique_local(),
            };
            if is_forbidden_ip(ip) && !(private && exceptions.contains(&ip)) {
                return Err(FetchError::ForbiddenAddress);
            }
            Ok(SocketAddr::new(ip, port))
        })
        .collect()
}

/// What one address answered: where it sends the reader, or the answer itself.
pub enum Hop<T> {
    Redirect(String),
    Done(T),
}

/// Whether `url` is an HTTPS address of exactly one of `hosts`, by its name and on port 443, without a user or a
/// password.
pub fn https_allowed(url: &Url, hosts: &[&str]) -> Result<(), FetchError> {
    match url.host() {
        Some(Host::Domain(host))
            if url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && url.username().is_empty()
                && url.password().is_none()
                && hosts.contains(&host) =>
        {
            Ok(())
        }
        _ => Err(FetchError::HostNotAllowed),
    }
}

/// Fetches `start` and what it redirects to. `admit` sees every URL before its host is looked up.
pub(super) async fn follow<T, R, S>(
    start: &str,
    exceptions: &[IpAddr],
    admit: impl Fn(&Url) -> Result<(), FetchError>,
    resolve: impl Fn(String) -> R,
    send: impl Fn(Url, Vec<SocketAddr>) -> S,
) -> Result<T, FetchError>
where
    R: Future<Output = Result<Vec<IpAddr>, FetchError>>,
    S: Future<Output = Result<Hop<T>, FetchError>>,
{
    let mut url = Url::parse(start).map_err(|_| FetchError::InvalidUrl)?;
    for count in 0..=CHANNEL_ATTACHMENT_MAX_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(FetchError::InvalidUrl);
        }
        admit(&url)?;
        let port = url
            .port_or_known_default()
            .filter(|p| *p != 0)
            .ok_or(FetchError::InvalidUrl)?;
        let ips = match url.host().ok_or(FetchError::InvalidUrl)? {
            Host::Ipv4(ip) => vec![ip.into()],
            Host::Ipv6(ip) => vec![ip.into()],
            Host::Domain(name) => resolve(name.to_owned()).await?,
        };
        let addresses = checked(ips, port, exceptions)?;
        match send(url.clone(), addresses).await? {
            Hop::Done(response) => return Ok(response),
            Hop::Redirect(location) => {
                if count == CHANNEL_ATTACHMENT_MAX_REDIRECTS {
                    return Err(FetchError::Redirect);
                }
                let next = url.join(&location).map_err(|_| FetchError::Redirect)?;
                if url.scheme() == "https" && next.scheme() != "https" {
                    return Err(FetchError::Redirect);
                }
                url = next;
            }
        }
    }
    Err(FetchError::Redirect)
}

struct NoLookup;
impl reqwest::dns::Resolve for NoLookup {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err(std::io::Error::other("unbound host").into()) })
    }
}

async fn request(
    url: Url,
    addresses: Vec<SocketAddr>,
    headers: HeaderMap,
    timeout: Duration,
) -> Result<Hop<reqwest::Response>, FetchError> {
    let host = url.host_str().ok_or(FetchError::InvalidUrl)?;
    let client = crate::outbound::hardened_client_builder_for(&url, None)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(NoLookup))
        .resolve_to_addrs(host, &addresses)
        .default_headers(headers)
        .timeout(timeout)
        .build()
        .map_err(|_| FetchError::Transport)?;
    let response = client.get(url.clone()).send().await.map_err(|err| {
        let _ = crate::outbound::observe_reqwest_error(&url, &err, None);
        FetchError::Transport
    })?;
    if !response.status().is_redirection() {
        return Ok(Hop::Done(response));
    }
    let mut locations = response.headers().get_all(reqwest::header::LOCATION).iter();
    let location = locations
        .next()
        .filter(|_| locations.next().is_none())
        .and_then(|l| l.to_str().ok())
        .filter(|l| !l.trim().is_empty())
        .ok_or(FetchError::Redirect)?;
    Ok(Hop::Redirect(location.to_owned()))
}

async fn lookup(name: String) -> Result<Vec<IpAddr>, FetchError> {
    let fqdn = format!("{}.", name.trim_end_matches('.'));
    let lookup = tokio::net::lookup_host((fqdn.as_str(), 0));
    let answers = tokio::time::timeout(Duration::from_secs(10), lookup)
        .await
        .map_err(|_| FetchError::Resolution)?
        .map_err(|_| FetchError::Resolution)?;
    Ok(answers.map(|address| address.ip()).collect())
}

/// Fetch an HTTP(S) URL. Only explicitly listed RFC1918 and unique-local
/// addresses can be excepted. Callers own body limits and response handling.
pub async fn pinned_fetch(
    url: &str,
    private_ips: &[IpAddr],
) -> Result<reqwest::Response, FetchError> {
    let send = |url, addresses| request(url, addresses, HeaderMap::new(), HOP_TIMEOUT);
    follow(url, private_ips, |_| Ok(()), lookup, send).await
}

/// The headers of a public fetch: who asks, and what the caller adds. A credential is a mistake of the caller.
pub(super) fn public_headers(headers: &[(&str, &str)]) -> Result<HeaderMap, FetchError> {
    let agent = format!("goat2/{}", crate::build_info::version());
    let agent = HeaderValue::from_str(&agent).map_err(|_| FetchError::InvalidHeader)?;
    let mut sent = HeaderMap::from_iter([(header::USER_AGENT, agent)]);
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes()).ok();
        let name = name.filter(|name| !REFUSED_HEADERS.contains(name));
        let value = HeaderValue::from_str(value).ok();
        let (Some(name), Some(value)) = (name, value) else {
            return Err(FetchError::InvalidHeader);
        };
        sent.insert(name, value);
    }
    Ok(sent)
}

/// Fetch a public HTTPS file whose every hop, the first and each redirect, is on one of `allowed_hosts` by its exact
/// name and on port 443. No hop carries a credential. `timeout` is for all hops and the body together. Callers own
/// body limits and response handling.
pub async fn pinned_fetch_https_allowed(
    url: &str,
    allowed_hosts: &[&str],
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<reqwest::Response, FetchError> {
    public_fetch(url, allowed_hosts, headers, timeout, |hop| hop).await
}

/// Like [pinned_fetch_https_allowed], but it goes nowhere else: a redirect is the answer.
pub async fn pinned_hop_https_allowed(
    url: &str,
    allowed_hosts: &[&str],
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<Hop<reqwest::Response>, FetchError> {
    public_fetch(url, allowed_hosts, headers, timeout, Hop::Done).await
}

async fn public_fetch<T>(
    url: &str,
    allowed_hosts: &[&str],
    headers: &[(&str, &str)],
    timeout: Duration,
    ends: fn(Hop<reqwest::Response>) -> Hop<T>,
) -> Result<T, FetchError> {
    let headers = public_headers(headers)?;
    let deadline = Instant::now() + timeout;
    let admit = |url: &Url| https_allowed(url, allowed_hosts);
    let send = |url, addresses| {
        let left = deadline.saturating_duration_since(Instant::now());
        let sent = request(url, addresses, headers.clone(), left);
        async move { sent.await.map(ends) }
    };
    let fetched = follow(url, &[], admit, lookup, send);
    let fetched = tokio::time::timeout_at(deadline, fetched).await;
    fetched.map_err(|_| FetchError::Transport)?
}

#[tokio::test]
async fn pinned_transport_uses_supplied_socket_and_logical_authority() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let url = Url::parse(&format!("http://example.invalid:{}/file", address.port())).unwrap();
    let headers = public_headers(&[("Accept", "text/x")]).unwrap();
    let serving = async {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut client);
        let mut head = String::new();
        while reader.read_line(&mut head).await.unwrap() > 2 {}
        let head = head.to_lowercase();
        assert!(head.contains(&format!("\r\nhost: example.invalid:{}\r\n", address.port())));
        assert!(head.contains("\r\nuser-agent: goat2/") && head.contains("\r\naccept: text/x\r\n"));
        client
            .write_all(b"HTTP/1.1 307 Redirect\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    };
    let ((), result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serving, request(url, vec![address], headers, HOP_TIMEOUT))
    })
    .await
    .unwrap();
    assert!(matches!(result,Ok(Hop::Redirect(s)) if s=="/next"));
}
