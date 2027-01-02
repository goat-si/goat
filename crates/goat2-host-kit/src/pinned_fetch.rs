//! A fresh, direct connection for each GET hop. The URL retains its original
//! host for certificate validation, SNI and Host. No ambient proxies or DNS fallback.
use crate::channel_ssrf::{CHANNEL_ATTACHMENT_MAX_REDIRECTS, is_forbidden_ip};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use url::{Host, Url};

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("invalid fetch URL")]
    InvalidUrl,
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

pub(super) enum Hop<T> {
    Redirect(String),
    Done(T),
}

pub(super) async fn follow<T, R, S>(
    start: &str,
    exceptions: &[IpAddr],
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
) -> Result<Hop<reqwest::Response>, FetchError> {
    let host = url.host_str().ok_or(FetchError::InvalidUrl)?;
    let client = crate::outbound::hardened_client_builder_for(&url, None)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(NoLookup))
        .resolve_to_addrs(host, &addresses)
        .timeout(Duration::from_secs(30))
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

/// Fetch an HTTP(S) URL. Only explicitly listed RFC1918 and unique-local
/// addresses can be excepted. Callers own body limits and response handling.
pub async fn pinned_fetch(
    url: &str,
    private_ips: &[IpAddr],
) -> Result<reqwest::Response, FetchError> {
    follow(
        url,
        private_ips,
        |name| async move {
            let fqdn = format!("{}.", name.trim_end_matches('.'));
            let lookup = tokio::net::lookup_host((fqdn.as_str(), 0));
            let answers = tokio::time::timeout(Duration::from_secs(10), lookup)
                .await
                .map_err(|_| FetchError::Resolution)?
                .map_err(|_| FetchError::Resolution)?;
            Ok(answers.map(|address| address.ip()).collect())
        },
        request,
    )
    .await
}

#[tokio::test]
async fn pinned_transport_uses_supplied_socket_and_logical_authority() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let url = Url::parse(&format!("http://example.invalid:{}/file", address.port())).unwrap();
    let serving = async {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut client);
        let mut head = String::new();
        while reader.read_line(&mut head).await.unwrap() > 2 {}
        assert!(
            head.to_lowercase()
                .contains(&format!("\r\nhost: example.invalid:{}\r\n", address.port()))
        );
        client
            .write_all(b"HTTP/1.1 307 Redirect\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    };
    let ((), result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serving, request(url, vec![address]))
    })
    .await
    .unwrap();
    assert!(matches!(result,Ok(Hop::Redirect(s)) if s=="/next"));
}
