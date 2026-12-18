//! The HTTP answers the policy endpoints write, as Go's `net/http` writes them: `http.Error` (text, `nosniff`, a
//! trailing newline), `json.NewEncoder(w).Encode` (a trailing newline, nothing at all when marshalling fails), and a
//! request body read through `io.LimitReader(body, limit+1)`.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::{Bytes, BytesMut};
use http_body_util::{BodyExt as _, Empty, Full};
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::{Response, StatusCode};
use tokio::sync::mpsc;

use crate::service::Body;

/// The headers a handler set before it answered (Go's `w.Header()`).
#[derive(Debug, Default)]
pub struct Reply {
    headers: HeaderMap,
}

impl Reply {
    pub fn new() -> Self {
        Reply::default()
    }

    /// `w.Header().Set(name, value)`; a value that is not a valid header is dropped.
    pub fn set(&mut self, name: &'static str, value: &[u8]) {
        if let Ok(v) = HeaderValue::from_bytes(value) {
            self.headers.insert(HeaderName::from_static(name), v);
        }
    }

    /// The headers so far.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    fn respond(self, status: u16, body: Body) -> Response<Body> {
        let mut resp = Response::new(body);
        *resp.status_mut() =
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        *resp.headers_mut() = self.headers;
        resp
    }

    /// `http.Error(w, msg, status)`.
    pub fn error(mut self, status: u16, msg: &str) -> Response<Body> {
        self.headers.remove("content-length");
        self.set("content-type", b"text/plain; charset=utf-8");
        self.set("x-content-type-options", b"nosniff");
        self.respond(status, full(format!("{msg}\n").into_bytes()))
    }

    /// A status and body as written (`WriteHeader` then `Write`).
    pub fn bytes(self, status: u16, body: Vec<u8>) -> Response<Body> {
        self.respond(status, full(body))
    }

    /// The JSON answers: `Content-Type: application/json`, `Cache-Control: no-store`, then `Encode` of `body` (an
    /// empty body where Go's marshal fails).
    pub fn json(mut self, status: u16, body: Option<Vec<u8>>) -> Response<Body> {
        self.set("content-type", b"application/json");
        self.set("cache-control", b"no-store");
        self.respond(status, full(body.unwrap_or_default()))
    }

    /// A streamed answer whose chunks arrive on `rx`; the body ends when the sender goes.
    pub fn stream(self, status: u16, rx: mpsc::Receiver<Bytes>) -> Response<Body> {
        self.respond(status, ChannelBody { rx }.boxed())
    }
}

fn full(b: Vec<u8>) -> Body {
    if b.is_empty() {
        Empty::<Bytes>::new().boxed()
    } else {
        Full::new(Bytes::from(b)).boxed()
    }
}

/// A body fed by a channel (the revocation stream).
struct ChannelBody {
    rx: mpsc::Receiver<Bytes>,
}

impl HttpBody for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.rx.poll_recv(cx).map(|b| b.map(|b| Ok(Frame::data(b))))
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}

/// Why a capped body read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// More than the cap arrived (Go: `len(body) > max`, 413).
    TooLarge,
    /// The body failed before the cap (Go: `io.ReadAll` error, 400).
    Failed,
}

/// `io.ReadAll(io.LimitReader(body, max+1))` and the size check after it: stops reading once more than `max` bytes
/// came.
pub async fn read_capped<B>(mut body: B, max: usize) -> Result<Bytes, ReadError>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    let mut out = BytesMut::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| ReadError::Failed)?;
        if let Ok(data) = frame.into_data() {
            out.extend_from_slice(&data);
            if out.len() > max {
                return Err(ReadError::TooLarge);
            }
        }
    }
    Ok(out.freeze())
}

/// `r.Header.Get(name)`: the first value, or empty.
pub fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a [u8] {
    headers.get(name).map_or(&b""[..], HeaderValue::as_bytes)
}

/// Go's `url.ParseQuery` refuses a query of more than this many `&`-separated fields (`defaultMaxParams`, the
/// `urlmaxqueryparams` default for a Go 1.26 module), and `URL.Query` then answers an empty map.
pub const MAX_QUERY_FIELDS: usize = 10_000;

/// `r.URL.Query().Get(key)`: the first value of `key`, as bytes (Go keeps invalid UTF-8), or empty.
pub fn query_get(query: Option<&str>, key: &str) -> Vec<u8> {
    query_pairs(query)
        .into_iter()
        .find(|(k, _)| k == key.as_bytes())
        .map(|(_, v)| v)
        .unwrap_or_default()
}

/// `url.ParseQuery`'s pairs, in order, as bytes: none when the query has more than [`MAX_QUERY_FIELDS`] fields (empty
/// ones count); a field holding a `;`, or whose key or value does not unescape, is skipped.
pub fn query_pairs(query: Option<&str>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let q = query.unwrap_or("");
    if q.matches('&').count() + 1 > MAX_QUERY_FIELDS {
        return Vec::new();
    }
    let mut out = Vec::new();
    for part in q.split('&') {
        if part.is_empty() || part.contains(';') {
            continue;
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        if let (Some(k), Some(v)) = (unescape_query(k), unescape_query(v)) {
            out.push((k, v));
        }
    }
    out
}

/// `url.QueryUnescape`: `+` is a space, `%XX` a byte; a bad escape fails.
fn unescape_query(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = |c: u8| (c as char).to_digit(16);
                let hi = hex(*b.get(i + 1)?)?;
                let lo = hex(*b.get(i + 2)?)?;
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn body_bytes(r: Response<Body>) -> Vec<u8> {
        r.into_body().collect().await.unwrap().to_bytes().to_vec()
    }

    #[tokio::test]
    async fn error_answers_as_go_http_error() {
        let mut r = Reply::new();
        r.set("cache-control", b"no-store");
        r.set("content-length", b"99");
        let resp = r.error(404, "not found");
        assert_eq!(resp.status(), 404);
        let h = resp.headers();
        assert_eq!(h["content-type"], "text/plain; charset=utf-8");
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h["cache-control"], "no-store");
        assert!(h.get("content-length").is_none());
        assert_eq!(body_bytes(resp).await, b"not found\n");
    }

    #[tokio::test]
    async fn capped_reads_stop_past_the_cap() {
        let ok = read_capped(Full::new(Bytes::from_static(b"abcd")), 4).await;
        assert_eq!(ok.unwrap(), Bytes::from_static(b"abcd"));
        let big = read_capped(Full::new(Bytes::from_static(b"abcde")), 4).await;
        assert_eq!(big, Err(ReadError::TooLarge));
    }
}
