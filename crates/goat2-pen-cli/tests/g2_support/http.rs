//! A raw HTTP/1.1 client for a node's dashboard page (`pen/internal/daemon/dashboard.go`): one request per connection
//! (`Connection: close`), with the `Host`, `Origin` and `Content-Type` the page's own script sends, every read bounded.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;

use super::WAIT;

/// One answer.
#[derive(Debug, Clone)]
pub struct Reply {
    pub code: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    /// The first value of header `name` (any case), "" when absent.
    pub fn header(&self, name: &str) -> String {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| serde_json::Value::String(self.text()))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// `method path` on the page at `port`, with a bearer and a JSON body when given: the answer, or the connection
/// error (a closed page refuses the connection).
pub fn request(
    port: u16,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<&str>,
) -> Result<Reply, String> {
    let mut c = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.kind().to_string())?;
    c.set_read_timeout(Some(WAIT)).map_err(|e| e.to_string())?;
    let mut s = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    if method != "GET" {
        s.push_str(&format!(
            "Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\n"
        ));
    }
    if let Some(b) = bearer {
        s.push_str(&format!("Authorization: Bearer {b}\r\n"));
    }
    let body = body.unwrap_or_default();
    if method != "GET" {
        s.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    s.push_str("Connection: close\r\n\r\n");
    s.push_str(body);
    c.write_all(s.as_bytes())
        .map_err(|e| e.kind().to_string())?;
    let mut buf = Vec::new();
    c.read_to_end(&mut buf).map_err(|e| e.kind().to_string())?;
    let end = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "no reply".to_owned())?;
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let code = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| format!("status line {head:?}"))?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    let mut body = buf[end + 4..].to_vec();
    let chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked")
    });
    if chunked {
        body = dechunk(&body);
    }
    Ok(Reply {
        code,
        headers,
        body,
    })
}

/// A chunked body's data.
fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(i) = b.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&b[..i])
            .ok()
            .and_then(|s| usize::from_str_radix(s.trim(), 16).ok())
            .unwrap_or(0);
        if size == 0 || b.len() < i + 2 + size {
            break;
        }
        out.extend_from_slice(&b[i + 2..i + 2 + size]);
        b = &b[(i + 4 + size).min(b.len())..];
    }
    out
}

/// The port and token of a dashboard URL (`http://127.0.0.1:<port>/#t=<token>`).
pub fn port_and_token(url: &str) -> Option<(u16, String)> {
    let (base, tok) = url.trim().split_once("/#t=")?;
    let port = base.strip_prefix("http://127.0.0.1:")?.parse().ok()?;
    Some((port, tok.to_owned()))
}
