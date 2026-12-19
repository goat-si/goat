//! The login client's HTTP exchange: Go's `http.Client{Timeout: 30 s, CheckRedirect: ErrUseLastResponse}` and
//! `c.do` (`pen/internal/login/client.go:30-40, 249-278`) over hyper 1 (HTTP/1.1, one connection per request), with TLS
//! for `https` (rustls, webpki roots, TLS 1.2 and 1.3) and plain TCP for `http`. A redirect is never followed: its 3xx
//! answer is the answer. The body is read up to 1 MiB (`io.LimitReader(res.Body, 1<<20)`) and the rest dropped.
//!
//! Not Go's: no proxy from `HTTPS_PROXY` / `HTTP_PROXY` (Go's `DefaultTransport` reads them), webpki roots instead of
//! the system's, and transport error texts carry the OS error text (`Post "<url>": <error>` keeps Go's frame).
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper::header::{CONTENT_TYPE, HOST, HeaderValue, USER_AGENT};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use super::ctx::{Ctx, CtxError};
use super::errors::ClientError;

/// `io.LimitReader(res.Body, 1<<20)`.
pub const BODY_LIMIT: usize = 1 << 20;

/// One answer: the status and the (limited) body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// Go's `url.Error.Op` for a method: `Post`, `Get`, `Delete`.
fn op_of(method: &str) -> String {
    let mut out = String::with_capacity(method.len());
    for (i, c) in method.chars().enumerate() {
        if i == 0 {
            out.push(c);
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// One request.
pub(crate) struct Exchange<'a> {
    pub method: &'a str,
    pub url: &'a str,
    /// Extra headers (`Authorization`, the push revoker's `X-Pen-*`).
    pub headers: Vec<(&'static str, String)>,
    /// A JSON body (sent with `Content-Type: application/json`), or none.
    pub json: Option<Vec<u8>>,
    /// `http.Client.Timeout`.
    pub timeout: Duration,
    /// How much of the body to read.
    pub limit: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Headers,
    Body,
}

fn transport(method: &str, url: &str, err: impl std::fmt::Display) -> ClientError {
    ClientError::Transport {
        op: op_of(method),
        url: url.to_owned(),
        err: err.to_string(),
    }
}

/// Sends `x` and reads its answer, bounded by `ctx` and the client timeout.
pub(crate) async fn round_trip(
    ctx: &Ctx,
    tls: &Arc<rustls::ClientConfig>,
    x: Exchange<'_>,
) -> Result<Answer, ClientError> {
    let u = url::Url::parse(x.url).map_err(|e| ClientError::Transport {
        op: "parse".into(),
        url: x.url.to_owned(),
        err: e.to_string(),
    })?;
    if let Some(e) = ctx.err() {
        return Err(transport(x.method, x.url, e));
    }
    super::check_not_production(&u);
    let https = match u.scheme() {
        "https" => true,
        "http" => false,
        s => {
            return Err(transport(
                x.method,
                x.url,
                format!(
                    "unsupported protocol scheme {}",
                    goat2_pen_proto::control::go_quote(s.as_bytes())
                ),
            ));
        }
    };
    let phase = std::sync::Mutex::new(Phase::Headers);
    let run = exchange(&u, https, tls, &x, &phase);
    tokio::select! {
        r = run => r.map_err(|e| transport(x.method, x.url, e)),
        e = ctx.done() => Err(transport(x.method, x.url, e)),
        () = tokio::time::sleep(x.timeout) => {
            let while_ = match *phase.lock().unwrap_or_else(|e| e.into_inner()) {
                Phase::Headers => "(Client.Timeout exceeded while awaiting headers)",
                Phase::Body => "(Client.Timeout or context cancellation while reading body)",
            };
            Err(transport(x.method, x.url, format!("{} {while_}", CtxError::DeadlineExceeded)))
        }
    }
}

async fn connect(
    u: &url::Url,
    https: bool,
    tls: &Arc<rustls::ClientConfig>,
) -> Result<Box<dyn Io>, String> {
    let port = u
        .port_or_known_default()
        .unwrap_or(if https { 443 } else { 80 });
    let (tcp, name) = match u.host() {
        Some(url::Host::Domain(d)) => (
            TcpStream::connect((d, port)).await,
            rustls::pki_types::ServerName::try_from(d.to_owned()).map_err(|e| e.to_string())?,
        ),
        Some(url::Host::Ipv4(ip)) => (
            TcpStream::connect((ip, port)).await,
            rustls::pki_types::ServerName::IpAddress(std::net::IpAddr::V4(ip).into()),
        ),
        Some(url::Host::Ipv6(ip)) => (
            TcpStream::connect((ip, port)).await,
            rustls::pki_types::ServerName::IpAddress(std::net::IpAddr::V6(ip).into()),
        ),
        None => return Err("no Host in request URL".into()),
    };
    let tcp = tcp.map_err(|e| format!("dial tcp: {e}"))?;
    let _ = tcp.set_nodelay(true);
    if !https {
        return Ok(Box::new(tcp));
    }
    let tls = tokio_rustls::TlsConnector::from(Arc::clone(tls))
        .connect(name, tcp)
        .await
        .map_err(|e| format!("tls: {e}"))?;
    Ok(Box::new(tls))
}

async fn exchange(
    u: &url::Url,
    https: bool,
    tls: &Arc<rustls::ClientConfig>,
    x: &Exchange<'_>,
    phase: &std::sync::Mutex<Phase>,
) -> Result<Answer, String> {
    let io = connect(u, https, tls).await?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| e.to_string())?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let host = match u.port() {
        Some(p) => format!("{}:{p}", u.host_str().unwrap_or_default()),
        None => u.host_str().unwrap_or_default().to_owned(),
    };
    let target = &u[url::Position::BeforePath..url::Position::AfterQuery];
    let mut req = Request::builder()
        .method(x.method)
        .uri(if target.is_empty() { "/" } else { target })
        .header(HOST, host)
        .header(USER_AGENT, "Go-http-client/1.1");
    if x.json.is_some() {
        req = req.header(CONTENT_TYPE, "application/json");
    }
    for (k, v) in &x.headers {
        req = req.header(*k, HeaderValue::from_str(v).map_err(|e| e.to_string())?);
    }
    let body = Full::new(Bytes::from(x.json.clone().unwrap_or_default()));
    let req = req.body(body).map_err(|e| e.to_string())?;
    let res = sender.send_request(req).await.map_err(|e| e.to_string())?;
    *phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Body;
    let status = res.status().as_u16();
    let mut body = res.into_body();
    let mut out = Vec::new();
    while out.len() < x.limit {
        match body.frame().await {
            None => break,
            Some(Err(e)) => return Err(e.to_string()),
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    let take = data.len().min(x.limit - out.len());
                    out.extend_from_slice(&data[..take]);
                }
            }
        }
    }
    Ok(Answer { status, body: out })
}

#[cfg(test)]
mod tests {
    #[test]
    fn ops_are_go_method_names() {
        assert_eq!(super::op_of("POST"), "Post");
        assert_eq!(super::op_of("DELETE"), "Delete");
        assert_eq!(super::op_of("GET"), "Get");
    }
}
