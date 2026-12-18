//! The HTTP side of the relay as Go's `net/http` and coder/websocket answer it: `http.Error` responses, `/healthz`,
//! the decoded path (`URL.Path`) and query (`URL.Query`), the request's Host, and the WebSocket handshake checks and
//! 101 answer of coder/websocket's `Accept` (`accept.go:106-151`, `verifyClientRequest`), byte for byte.

use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::header::{HeaderMap, HeaderValue};
use hyper::{Request, Response, StatusCode, Version};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;

use crate::contract::HEALTHZ_BODY;
use crate::service::Body;

/// A response with `headers` set in order and `body`.
pub fn response(
    status: StatusCode,
    headers: &[(&'static str, &str)],
    body: impl Into<Bytes>,
) -> Response<Body> {
    let mut res = Response::new(Full::new(body.into()).boxed());
    *res.status_mut() = status;
    for (name, value) in headers {
        if let Ok(v) = HeaderValue::from_str(value) {
            res.headers_mut().insert(*name, v);
        }
    }
    res
}

/// Go's `http.Error`: `msg` and a newline as plain text, with `nosniff`, after any `headers` the handler set.
pub fn http_error(
    status: StatusCode,
    msg: &str,
    headers: &[(&'static str, &str)],
) -> Response<Body> {
    let mut all: Vec<(&'static str, &str)> = headers.to_vec();
    all.push(("content-type", "text/plain; charset=utf-8"));
    all.push(("x-content-type-options", "nosniff"));
    response(status, &all, format!("{msg}\n"))
}

/// `404 not found`.
pub fn not_found() -> Response<Body> {
    http_error(StatusCode::NOT_FOUND, "not found", &[])
}

/// `/healthz` on either listener (`relayserver.go:425-428,496-499`).
pub fn healthz() -> Response<Body> {
    response(
        StatusCode::OK,
        &[
            ("content-type", "application/json"),
            ("cache-control", "no-store"),
        ],
        HEALTHZ_BODY,
    )
}

/// What Go's server answers a request line whose path does not decode (`url.ParseRequestURI` fails).
pub fn bad_request() -> Response<Body> {
    response(
        StatusCode::BAD_REQUEST,
        &[
            ("content-type", "text/plain; charset=utf-8"),
            ("connection", "close"),
        ],
        "400 Bad Request",
    )
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decodes `s` as Go's `url.unescape`: `%XX` becomes a byte, a bad escape is an error; in a query
/// component `+` is a space.
fn unescape(s: &str, query: bool) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hi = hex(*b.get(i + 1)?)?;
                let lo = hex(*b.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 3;
            }
            b'+' if query => {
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

/// The decoded request path (Go's `URL.Path`), or None when an escape is malformed. Bytes that are not UTF-8 stay
/// unmatchable: they become U+FFFD, which no route and no node id contains.
pub fn decode_path(raw: &str) -> Option<String> {
    unescape(raw, false).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The query's pairs as Go's `url.ParseQuery` keeps them: pairs with a `;` or a bad escape are skipped.
pub fn query_pairs(raw: &str) -> Vec<(String, String)> {
    raw.split('&')
        .filter(|p| !p.is_empty() && !p.contains(';'))
        .filter_map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let k = unescape(k, true)?;
            let v = unescape(v, true)?;
            Some((
                String::from_utf8_lossy(&k).into_owned(),
                String::from_utf8_lossy(&v).into_owned(),
            ))
        })
        .collect()
}

/// The first value of `key` in the query (`URL.Query().Get`).
pub fn query_get(raw: Option<&str>, key: &str) -> String {
    raw.map(query_pairs)
        .and_then(|pairs| pairs.into_iter().find(|(k, _)| k == key).map(|(_, v)| v))
        .unwrap_or_default()
}

/// Every value of a header, as text (a value that is not text reads as empty, which matches nothing).
pub fn header_values<'a>(h: &'a HeaderMap, name: &str) -> impl Iterator<Item = &'a str> {
    h.get_all(name).iter().map(|v| v.to_str().unwrap_or(""))
}

/// The first value of a header, or "" (`Header.Get`).
pub fn header_get<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    header_values(h, name).next().unwrap_or("")
}

/// The request's Host (`Request.Host`): the authority of an absolute request target, else the Host header.
pub fn request_host<B>(req: &Request<B>) -> String {
    if let Some(a) = req.uri().authority() {
        return a.as_str().to_owned();
    }
    header_get(req.headers(), "host").to_owned()
}

/// Whether any comma-separated token of the header is `token`, ignoring case (`headerContainsTokenIgnoreCase`).
fn header_contains_token(h: &HeaderMap, name: &str, token: &str) -> bool {
    header_values(h, name).any(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
}

/// Go's `%q` (`strconv.Quote`) for the header values coder/websocket quotes in its refusals.
pub fn go_quote(s: &str) -> String {
    go_quote_bytes(s.as_bytes())
}

/// Go's `%q` of a byte string: bytes that are not UTF-8 are written `\xNN`.
pub fn go_quote_bytes(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len() + 2);
    out.push('"');
    for chunk in b.utf8_chunks() {
        quote_chars(&mut out, chunk.valid());
        for byte in chunk.invalid() {
            out.push_str(&format!("\\x{byte:02x}"));
        }
    }
    out.push('"');
    out
}

fn quote_chars(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
}

fn proto_name(v: Version) -> &'static str {
    match v {
        Version::HTTP_09 => "HTTP/0.9",
        Version::HTTP_10 => "HTTP/1.0",
        Version::HTTP_11 => "HTTP/1.1",
        Version::HTTP_2 => "HTTP/2.0",
        Version::HTTP_3 => "HTTP/3.0",
        _ => "HTTP/?",
    }
}

/// A refusal of the handshake, boxed: it is the rare path.
fn refuse(status: StatusCode, msg: &str, headers: &[(&'static str, &str)]) -> Box<Response<Body>> {
    Box::new(http_error(status, msg, headers))
}

/// coder/websocket's `verifyClientRequest`: the request's `Sec-WebSocket-Key`, or the refusal Accept writes.
pub fn verify_client_request<B>(req: &Request<B>) -> Result<String, Box<Response<Body>>> {
    let h = req.headers();
    let upgrade_headers = [("connection", "Upgrade"), ("upgrade", "websocket")];
    if req.version() < Version::HTTP_11 {
        let msg = format!(
            "WebSocket protocol violation: handshake request must be at least HTTP/1.1: {}",
            go_quote(proto_name(req.version()))
        );
        return Err(refuse(StatusCode::UPGRADE_REQUIRED, &msg, &[]));
    }
    if !header_contains_token(h, "connection", "Upgrade") {
        let msg = format!(
            "WebSocket protocol violation: Connection header {} does not contain Upgrade",
            go_quote(header_get(h, "connection"))
        );
        return Err(refuse(StatusCode::UPGRADE_REQUIRED, &msg, &upgrade_headers));
    }
    if !header_contains_token(h, "upgrade", "websocket") {
        let msg = format!(
            "WebSocket protocol violation: Upgrade header {} does not contain websocket",
            go_quote(header_get(h, "upgrade"))
        );
        return Err(refuse(StatusCode::UPGRADE_REQUIRED, &msg, &upgrade_headers));
    }
    if req.method() != hyper::Method::GET {
        let msg = format!(
            "WebSocket protocol violation: handshake request method is not GET but {}",
            go_quote(req.method().as_str())
        );
        return Err(refuse(StatusCode::METHOD_NOT_ALLOWED, &msg, &[]));
    }
    if header_get(h, "sec-websocket-version") != "13" {
        let msg = format!(
            "unsupported WebSocket protocol version (only 13 is supported): {}",
            go_quote(header_get(h, "sec-websocket-version"))
        );
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            &msg,
            &[("sec-websocket-version", "13")],
        ));
    }
    let keys: Vec<&str> = header_values(h, "sec-websocket-key").collect();
    if keys.is_empty() {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "WebSocket protocol violation: missing Sec-WebSocket-Key",
            &[],
        ));
    }
    if keys.len() > 1 {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "WebSocket protocol violation: multiple Sec-WebSocket-Key headers",
            &[],
        ));
    }
    let key = keys[0].trim();
    // Go's StdEncoding accepts nonzero unused trailing bits; so does this.
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    let valid = engine.decode(key).is_ok_and(|v| v.len() == 16);
    if !valid {
        let msg = format!(
            "WebSocket protocol violation: invalid Sec-WebSocket-Key {}, must be a 16 byte base64 encoded string",
            go_quote(key)
        );
        return Err(refuse(StatusCode::BAD_REQUEST, &msg, &[]));
    }
    // Accept derives the answer from the header as sent, untrimmed.
    Ok(keys[0].to_owned())
}

/// The 101 answer of `Accept` (no extensions: the relay disables compression).
pub fn switching_protocols(key: &str, subprotocol: Option<&str>) -> Response<Body> {
    let accept = derive_accept_key(key.as_bytes());
    let mut headers = vec![
        ("upgrade", "websocket"),
        ("connection", "Upgrade"),
        ("sec-websocket-accept", accept.as_str()),
    ];
    if let Some(p) = subprotocol {
        headers.push(("sec-websocket-protocol", p));
    }
    response(StatusCode::SWITCHING_PROTOCOLS, &headers, Bytes::new())
}

/// Whether the request asks for a WebSocket at all (`strings.EqualFold(r.Header.Get("Upgrade"), "websocket")`).
pub fn wants_websocket(h: &HeaderMap) -> bool {
    header_get(h, "upgrade").eq_ignore_ascii_case("websocket")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_decode_as_go_url_path() {
        assert_eq!(decode_path("/v1/node/abc").as_deref(), Some("/v1/node/abc"));
        assert_eq!(
            decode_path("/v1/node/a%2Fb").as_deref(),
            Some("/v1/node/a/b")
        );
        assert_eq!(decode_path("/a+b").as_deref(), Some("/a+b"));
        assert_eq!(decode_path("/%zz"), None);
        assert_eq!(decode_path("/%4"), None);
    }

    #[test]
    fn queries_parse_as_go_url_query() {
        assert_eq!(query_get(Some("channel=control"), "channel"), "control");
        assert_eq!(
            query_get(Some("channel=con%74rol&channel=x"), "channel"),
            "control"
        );
        assert_eq!(query_get(Some("channel=control;x=1"), "channel"), "");
        assert_eq!(query_get(Some("a=%zz&channel=c+d"), "channel"), "c d");
        assert_eq!(query_get(None, "channel"), "");
    }

    #[test]
    fn go_quote_matches_strconv_quote() {
        assert_eq!(go_quote("keep-alive"), "\"keep-alive\"");
        assert_eq!(go_quote(""), "\"\"");
        assert_eq!(go_quote("a\"b\\c\t"), "\"a\\\"b\\\\c\\t\"");
        assert_eq!(go_quote("\u{1}"), "\"\\x01\"");
        assert_eq!(go_quote_bytes(&[0xff]), "\"\\xff\"");
        assert_eq!(go_quote_bytes(&[3]), "\"\\x03\"");
    }

    #[test]
    fn the_accept_key_is_the_rfc_example() {
        let res = switching_protocols("dGhlIHNhbXBsZSBub25jZQ==", None);
        assert_eq!(
            res.headers()["sec-websocket-accept"],
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }
}
