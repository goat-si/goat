//! Shared helpers of the P2-I live tests (included with `#[path]`): a raw HTTP/1.1 client for the dashboard (every
//! request on its own connection unless the test holds one), the `dashboard` op and the token exchange, plus scratch home restoration.
#![allow(dead_code)]
#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// Bound on any wait (only after the daemon reported ready).
pub const HTTP_WAIT: Duration = Duration::from_secs(15);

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
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!("{} {}: {e}", self.code, String::from_utf8_lossy(&self.body))
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// A request: method, path, extra headers (`Host`, and for anything but GET `Origin` and `Content-Type`, default to
/// what the page sends unless given), and a body.
pub struct Req<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub headers: Vec<(&'a str, String)>,
    pub body: Option<Vec<u8>>,
}

impl<'a> Req<'a> {
    pub fn get(path: &'a str) -> Self {
        Req {
            method: "GET",
            path,
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn post(path: &'a str, body: &str) -> Self {
        Req {
            method: "POST",
            path,
            headers: Vec::new(),
            body: Some(body.as_bytes().to_vec()),
        }
    }

    #[must_use]
    pub fn header(mut self, k: &'a str, v: impl Into<String>) -> Self {
        self.headers.push((k, v.into()));
        self
    }

    #[must_use]
    pub fn bearer(self, b: &str) -> Self {
        self.header("Authorization", format!("Bearer {b}"))
    }

    fn bytes(&self, port: u16, close: bool) -> Vec<u8> {
        let has = |k: &str| self.headers.iter().any(|(h, _)| h.eq_ignore_ascii_case(k));
        let mut s = format!("{} {} HTTP/1.1\r\n", self.method, self.path);
        if !has("Host") {
            s.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
        }
        if self.method != "GET" && self.method != "HEAD" {
            if !has("Origin") {
                s.push_str(&format!("Origin: http://127.0.0.1:{port}\r\n"));
            }
            if !has("Content-Type") {
                s.push_str("Content-Type: application/json\r\n");
            }
        }
        for (k, v) in &self.headers {
            if !v.is_empty() {
                s.push_str(&format!("{k}: {v}\r\n"));
            }
        }
        let body = self.body.clone().unwrap_or_default();
        if self.body.is_some() || self.method == "POST" {
            s.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        if close {
            s.push_str("Connection: close\r\n");
        }
        s.push_str("\r\n");
        let mut out = s.into_bytes();
        out.extend(body);
        out
    }
}

/// Reads one response from `c` (Content-Length bodies; HEAD answers have none).
pub async fn read_reply(c: &mut TcpStream, head: bool) -> Reply {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16384];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = tokio::time::timeout(HTTP_WAIT, c.read(&mut chunk))
            .await
            .expect("reply in time")
            .unwrap();
        assert!(
            n > 0,
            "closed before a reply: {}",
            String::from_utf8_lossy(&buf)
        );
        buf.extend_from_slice(&chunk[..n]);
    };
    let head_text = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head_text.split("\r\n");
    let status = lines.next().unwrap();
    let code: u16 = status.split(' ').nth(1).unwrap().parse().unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, v)| v.parse().unwrap());
    let len = if head { 0 } else { len };
    let mut body = buf[end + 4..].to_vec();
    let chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked")
    });
    if chunked && !head {
        while !body.ends_with(b"0\r\n\r\n") {
            let n = tokio::time::timeout(HTTP_WAIT, c.read(&mut chunk))
                .await
                .expect("body in time")
                .unwrap();
            assert!(n > 0, "closed mid-body");
            body.extend_from_slice(&chunk[..n]);
        }
        return Reply {
            code,
            headers,
            body: dechunk(&body),
        };
    }
    while body.len() < len {
        let n = tokio::time::timeout(HTTP_WAIT, c.read(&mut chunk))
            .await
            .expect("body in time")
            .unwrap();
        assert!(n > 0, "closed mid-body");
        body.extend_from_slice(&chunk[..n]);
    }
    Reply {
        code,
        headers,
        body,
    }
}

/// A chunked body's data.
fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let i = b
            .windows(2)
            .position(|w| w == b"\r\n")
            .expect("chunk size line");
        let size = usize::from_str_radix(std::str::from_utf8(&b[..i]).unwrap().trim(), 16).unwrap();
        if size == 0 {
            return out;
        }
        out.extend_from_slice(&b[i + 2..i + 2 + size]);
        b = &b[i + 2 + size + 2..];
    }
}

/// One request on its own connection (`Connection: close`).
pub async fn http(port: u16, req: Req<'_>) -> Reply {
    let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    c.write_all(&req.bytes(port, true)).await.unwrap();
    read_reply(&mut c, req.method == "HEAD").await
}

/// One request on a held connection (kept alive).
pub async fn http_on(c: &mut TcpStream, port: u16, req: Req<'_>) -> Reply {
    c.write_all(&req.bytes(port, false)).await.unwrap();
    read_reply(c, req.method == "HEAD").await
}

/// Whether the server closed `c`: a read gives EOF or a reset, not data, within the wait.
pub async fn reads_eof(c: &mut TcpStream) -> bool {
    let mut one = [0u8; 1];
    match tokio::time::timeout(HTTP_WAIT, c.read(&mut one)).await {
        Ok(Ok(0)) | Ok(Err(_)) => true,
        Ok(Ok(_)) | Err(_) => false,
    }
}

/// The port and token of a `dashboard` answer's URL.
pub fn port_and_token(url: &str) -> (u16, String) {
    let (base, tok) = url.split_once("/#t=").expect("fragment token");
    let port = base
        .strip_prefix("http://127.0.0.1:")
        .expect("loopback origin")
        .parse()
        .unwrap();
    (port, tok.to_owned())
}

/// Trades `tok` for a bearer and its server id.
pub async fn login(port: u16, tok: &str) -> (String, String) {
    let r = http(
        port,
        Req::post("/api/session", &format!("{{\"token\":\"{tok}\"}}")),
    )
    .await;
    assert_eq!(r.code, 200, "{}", r.text());
    let v = r.json();
    (
        v["bearer"].as_str().unwrap().to_owned(),
        v["server"].as_str().unwrap().to_owned(),
    )
}

pub const HOME_FILES: &[&str] = &["channel", "identity.json", "config.json", "mesh.json"];

pub fn restore_home(home: &Path, files: &serde_json::Value) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(home).unwrap();
    std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (name, contents) in files.as_object().unwrap() {
        assert!(HOME_FILES.contains(&name.as_str()));
        let path = home.join(name);
        std::fs::write(&path, contents.as_str().unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}
