//! The HTTP side of an account-room upgrade: Go's `http.Error` answers, the handler's Upgrade check, and the request
//! checks and 101 answer of coder/websocket's `Accept` (v1.8.14 `accept.go` `accept`, `verifyClientRequest`,
//! `headerTokens`), with `CompressionDisabled` (no extension is ever negotiated) and `InsecureSkipVerify` (no
//! Origin check: members authenticate with the challenge instead).

use std::fmt::Write as _;

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Full};
use hyper::header::{
    CONNECTION, CONTENT_TYPE, HeaderName, HeaderValue, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY,
    SEC_WEBSOCKET_VERSION, UPGRADE,
};
use hyper::http::request::Parts;
use hyper::{HeaderMap, Method, Response, StatusCode, Version};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;

use crate::service::Body;

/// Go's `base64.StdEncoding`: padding required, non-zero trailing bits accepted (it is not `Strict`).
const GO_STD_ENCODING: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
);

/// Go's `http.Error`: the message and a newline as `text/plain; charset=utf-8`, with `nosniff`.
pub(super) fn http_error(status: StatusCode, msg: &str) -> Response<Body> {
    let mut resp = Response::new(Full::new(Bytes::from(format!("{msg}\n"))).boxed());
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    resp
}

/// The handler's own check (`accountroom.go:151`): the first `Upgrade` value, whole, is `websocket` in any case.
pub(super) fn upgrade_is_websocket(headers: &HeaderMap) -> bool {
    headers
        .get(UPGRADE)
        .is_some_and(|v| equal_fold(trim(v.as_bytes()), "websocket"))
}

/// `verifyClientRequest`: Ok with the client's key, or the answer coder/websocket gives (`http.Error` with its
/// message, plus the headers it sets).
pub(super) fn verify_client_request(req: &Parts) -> Result<String, Box<Response<Body>>> {
    if matches!(req.version, Version::HTTP_09 | Version::HTTP_10) {
        let msg = format!(
            "WebSocket protocol violation: handshake request must be at least HTTP/1.1: {}",
            go_quote(proto(req.version).as_bytes())
        );
        return Err(Box::new(http_error(StatusCode::UPGRADE_REQUIRED, &msg)));
    }
    for (name, token) in [(CONNECTION, "Upgrade"), (UPGRADE, "websocket")] {
        if !header_contains_token(&req.headers, &name, token) {
            let first = req
                .headers
                .get(&name)
                .map_or(&b""[..], |v| trim(v.as_bytes()));
            let label = if name == CONNECTION {
                "Connection"
            } else {
                "Upgrade"
            };
            let msg = format!(
                "WebSocket protocol violation: {label} header {} does not contain {token}",
                go_quote(first)
            );
            let mut resp = http_error(StatusCode::UPGRADE_REQUIRED, &msg);
            resp.headers_mut()
                .insert(CONNECTION, HeaderValue::from_static("Upgrade"));
            resp.headers_mut()
                .insert(UPGRADE, HeaderValue::from_static("websocket"));
            return Err(Box::new(resp));
        }
    }
    if req.method != Method::GET {
        let msg = format!(
            "WebSocket protocol violation: handshake request method is not GET but {}",
            go_quote(req.method.as_str().as_bytes())
        );
        return Err(Box::new(http_error(StatusCode::METHOD_NOT_ALLOWED, &msg)));
    }
    let version = req
        .headers
        .get(SEC_WEBSOCKET_VERSION)
        .map_or(&b""[..], |v| trim(v.as_bytes()));
    if version != b"13" {
        let msg = format!(
            "unsupported WebSocket protocol version (only 13 is supported): {}",
            go_quote(version)
        );
        let mut resp = http_error(StatusCode::BAD_REQUEST, &msg);
        resp.headers_mut()
            .insert(SEC_WEBSOCKET_VERSION, HeaderValue::from_static("13"));
        return Err(Box::new(resp));
    }
    let mut keys = req.headers.get_all(SEC_WEBSOCKET_KEY).iter();
    let (Some(key), None) = (keys.next(), keys.next()) else {
        let msg = if req.headers.contains_key(SEC_WEBSOCKET_KEY) {
            "WebSocket protocol violation: multiple Sec-WebSocket-Key headers"
        } else {
            "WebSocket protocol violation: missing Sec-WebSocket-Key"
        };
        return Err(Box::new(http_error(StatusCode::BAD_REQUEST, msg)));
    };
    let key = trim(key.as_bytes());
    match GO_STD_ENCODING.decode(key) {
        Ok(v) if v.len() == 16 => Ok(String::from_utf8_lossy(key).into_owned()),
        _ => {
            let msg = format!(
                "WebSocket protocol violation: invalid Sec-WebSocket-Key {}, must be a 16 byte base64 encoded string",
                go_quote(key)
            );
            Err(Box::new(http_error(StatusCode::BAD_REQUEST, &msg)))
        }
    }
}

/// The 101 answer for a verified `key`: `Upgrade`, `Connection` and `Sec-WebSocket-Accept`, no subprotocol and
/// no extension.
pub(super) fn switching_protocols(key: &str) -> Response<Body> {
    let Ok(accept) = HeaderValue::try_from(derive_accept_key(key.as_bytes())) else {
        return http_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    };
    let mut resp = Response::new(Empty::new().boxed());
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = resp.headers_mut();
    h.insert(UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    h.insert(SEC_WEBSOCKET_ACCEPT, accept);
    resp
}

/// Go's `Request.Proto`.
fn proto(v: Version) -> &'static str {
    match v {
        Version::HTTP_09 => "HTTP/0.9",
        Version::HTTP_10 => "HTTP/1.0",
        Version::HTTP_11 => "HTTP/1.1",
        Version::HTTP_2 => "HTTP/2.0",
        Version::HTTP_3 => "HTTP/3.0",
        _ => "HTTP/?",
    }
}

/// `headerContainsTokenIgnoreCase`: some comma-separated token of some value of `name` equals `token`.
fn header_contains_token(headers: &HeaderMap, name: &HeaderName, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .flat_map(|v| trim(v.as_bytes()).split(|&b| b == b','))
        .any(|t| equal_fold(trim(t), token))
}

/// `strings.TrimSpace` on a header value: Unicode white space when the bytes are UTF-8, ASCII white space otherwise
/// (Go never trims a byte that is not valid UTF-8).
fn trim(b: &[u8]) -> &[u8] {
    match std::str::from_utf8(b) {
        Ok(s) => s.trim().as_bytes(),
        Err(_) => b.trim_ascii(),
    }
}

/// `strings.EqualFold` against an ASCII `target`: ASCII case folds, and so do the two non-ASCII letters whose
/// Unicode fold orbit reaches ASCII (U+017F LATIN SMALL LETTER LONG S with `s`, U+212A KELVIN SIGN with `k`).
fn equal_fold(a: &[u8], target: &str) -> bool {
    let Ok(a) = std::str::from_utf8(a) else {
        return false;
    };
    let mut a = a.chars();
    let mut t = target.chars();
    loop {
        match (a.next(), t.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                let same = x.eq_ignore_ascii_case(&y)
                    || (x == '\u{17f}' && y.eq_ignore_ascii_case(&'s'))
                    || (x == '\u{212a}' && y.eq_ignore_ascii_case(&'k'));
                if !same {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// Go's `%q` (`strconv.Quote`) of header bytes: escapes as Go writes them, invalid UTF-8 as `\xNN`. Go also
/// escapes non-ASCII runes outside its printable classes (letters, marks, numbers, punctuation, symbols); this keeps
/// every non-ASCII rune that is neither a control nor white space, which differs only for unassigned and format
/// runes in an error text.
fn go_quote(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len() + 2);
    out.push('"');
    for chunk in b.utf8_chunks() {
        for c in chunk.valid().chars() {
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
                c if (c as u32) < 0x20 || c == '\u{7f}' => {
                    let _ = write!(out, "\\x{:02x}", c as u32);
                }
                c if c.is_ascii() || !(c.is_control() || c.is_whitespace()) => out.push(c),
                c if (c as u32) < 0x10000 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => {
                    let _ = write!(out, "\\U{:08x}", c as u32);
                }
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(out, "\\x{byte:02x}");
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::Request;

    fn parts(method: &str, version: Version, headers: &[(&str, &[u8])]) -> Parts {
        let mut b = Request::builder()
            .method(method)
            .version(version)
            .uri("/v1/account-room/a");
        for (k, v) in headers {
            b = b.header(*k, HeaderValue::from_bytes(v).unwrap());
        }
        b.body(()).unwrap().into_parts().0
    }

    const OK: [(&str, &[u8]); 4] = [
        ("connection", b"Upgrade"),
        ("upgrade", b"websocket"),
        ("sec-websocket-version", b"13"),
        ("sec-websocket-key", b"dGhlIHNhbXBsZSBub25jZQ=="),
    ];

    async fn body(resp: Response<Body>) -> String {
        String::from_utf8(
            resp.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn p3d_http_error_is_go_http_error() {
        let resp = http_error(StatusCode::FORBIDDEN, "relay entitlement required");
        assert_eq!(resp.status(), 403);
        assert_eq!(resp.headers()[CONTENT_TYPE], "text/plain; charset=utf-8");
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
        assert_eq!(body(resp).await, "relay entitlement required\n");
    }

    #[tokio::test]
    async fn p3d_http_10_is_refused_426_naming_the_proto() {
        let err = verify_client_request(&parts("GET", Version::HTTP_10, &OK)).unwrap_err();
        assert_eq!(err.status(), 426);
        assert_eq!(
            body(*err).await,
            "WebSocket protocol violation: handshake request must be at least HTTP/1.1: \"HTTP/1.0\"\n"
        );
    }

    #[tokio::test]
    async fn p3d_upgrade_tokens_and_kelvin_fold_like_go() {
        // Go's EqualFold folds U+212A KELVIN SIGN to k: "websoc\u{212a}et" names websocket.
        let kelvin = "websoc\u{212a}et".as_bytes();
        let mut h = OK.to_vec();
        h[1] = ("upgrade", kelvin);
        assert!(verify_client_request(&parts("GET", Version::HTTP_11, &h)).is_ok());
        assert!(upgrade_is_websocket(
            &parts("GET", Version::HTTP_11, &h).headers
        ));
        h[1] = ("upgrade", b"h2c, websocket");
        assert!(verify_client_request(&parts("GET", Version::HTTP_11, &h)).is_ok());
        assert!(!upgrade_is_websocket(
            &parts("GET", Version::HTTP_11, &h).headers
        ));
        h[1] = ("upgrade", b"h2c");
        let err = verify_client_request(&parts("GET", Version::HTTP_11, &h)).unwrap_err();
        assert_eq!(err.status(), 426);
        assert_eq!(err.headers()[CONNECTION], "Upgrade");
        assert_eq!(
            body(*err).await,
            "WebSocket protocol violation: Upgrade header \"h2c\" does not contain websocket\n"
        );
    }

    #[test]
    fn p3d_the_accept_key_is_rfc_6455s() {
        let resp = switching_protocols("dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(resp.status(), 101);
        assert_eq!(
            resp.headers()[SEC_WEBSOCKET_ACCEPT],
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        assert_eq!(resp.headers()[UPGRADE], "websocket");
        assert_eq!(resp.headers()[CONNECTION], "Upgrade");
    }

    #[test]
    fn p3d_go_quote_matches_strconv_quote() {
        assert_eq!(go_quote(b""), r#""""#);
        assert_eq!(go_quote(b"keep-alive"), r#""keep-alive""#);
        assert_eq!(go_quote(b"a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(go_quote(b"\t\x01\x7f"), r#""\t\x01\x7f""#);
        assert_eq!(go_quote(b"\xff\xfeok"), r#""\xff\xfeok""#);
        assert_eq!(go_quote("é\u{a0}\u{85}".as_bytes()), r#""é\u00a0\u0085""#);
    }

    #[test]
    fn p3d_trailing_bits_decode_as_go_std_encoding_does() {
        assert_eq!(
            GO_STD_ENCODING
                .decode("dGhlIHNhbXBsZSBub25jZR==")
                .unwrap()
                .len(),
            16
        );
        assert!(GO_STD_ENCODING.decode("dGhlIHNhbXBsZSBub25jZQ").is_err());
    }
}
