//! Shared helpers of the P2-I live tests (included with `#[path]`): a raw HTTP/1.1 client for the dashboard (every
//! request on its own connection unless the test holds one), the `dashboard` op and the token exchange, and the Go
//! `goat2-pen` oracle built from this checkout. Nothing here touches a live data home or the user's `~/.ssh`.
#![allow(dead_code)]
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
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

/// Builds `goat2-pen` from this checkout once per test binary (a scratch folder under `CARGO_TARGET_TMPDIR`).
pub fn go_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-p2i/goat2-pen");
        let mut cmd = Command::new("go");
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let ok = cmd
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen"))
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .status()
            .expect("go is required")
            .success();
        assert!(ok, "Go release build failed");
        std::fs::canonicalize(&out).unwrap()
    })
    .clone()
}

/// How long a Go child may take to report ready (a first build may be slow; no test deadline runs before it).
pub const READY_WAIT: Duration = Duration::from_secs(60);

/// A Go daemon child with a scratch `HOME` and a cleared environment, started with a ready pipe (fd 3) whose
/// `ready` line is awaited before any deadline (AGENTS.md fake-child rule); killed by its guard unless it ended.
pub struct GoDaemon {
    pub pid: i32,
    pub exit: std::sync::mpsc::Receiver<Option<i32>>,
    pub ended: bool,
}

impl Drop for GoDaemon {
    fn drop(&mut self) {
        if !self.ended {
            // SAFETY: a signal to this test's own child, which the reaper thread has not reported reaped.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            let _ = self.exit.recv_timeout(READY_WAIT);
        }
    }
}

impl GoDaemon {
    /// `goat2-pen up --foreground <args>` on `<root>/pen` with `env` added to the base settings.
    pub fn start(root: &Path, args: &[&str], env: &[(&str, String)]) -> GoDaemon {
        use std::io::BufRead as _;
        use std::os::unix::process::CommandExt as _;
        let mut fds = [0i32; 2];
        // SAFETY: fds holds two descriptors for pipe to fill.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        for fd in fds {
            // SAFETY: fd is a descriptor this function owns.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let mut cmd = Command::new(go_pen());
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("GOAT2_PEN_HOME", root.join("pen"))
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_USER", "none")
            .env("GOAT2_PEN_SSH_DIR", root.join("ssh"))
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off")
            .env("GOAT2_PEN_READY_FD", "3");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.args(["up", "--foreground"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: only async-signal-safe calls between fork and exec: the write end becomes fd 3.
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(w, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
        unsafe { libc::close(w) };
        let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::BufReader::new(ready).read_line(&mut s);
            let _ = tx.send(s);
        });
        let pid = i32::try_from(child.id()).unwrap();
        let (etx, exit) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = etx.send(child.wait().ok().and_then(|s| s.code()));
        });
        let d = GoDaemon {
            pid,
            exit,
            ended: false,
        };
        assert_eq!(rx.recv_timeout(READY_WAIT).unwrap(), "ready\n");
        d
    }
}

/// One request line on a fresh connection to a Go daemon; its answer line.
pub fn ask_go(sock: &Path, line: &[u8]) -> Vec<u8> {
    use std::io::{BufRead as _, Write as _};
    let mut s = std::os::unix::net::UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(line).unwrap();
    let mut out = Vec::new();
    std::io::BufReader::new(s)
        .read_until(b'\n', &mut out)
        .unwrap();
    out
}

pub const HOME_FILES: &[&str] = &["channel", "identity.json", "config.json", "mesh.json"];

pub fn capture_home(home: &Path) -> serde_json::Value {
    let mut files = serde_json::Map::new();
    for &name in HOME_FILES {
        if let Ok(contents) = std::fs::read_to_string(home.join(name)) {
            files.insert(name.into(), contents.into());
        }
    }
    files.into()
}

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

pub fn recording_path(suite: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/go_recorded")
        .join(format!("{suite}.json"))
}

pub fn save_recording(suite: &str, value: &serde_json::Value) {
    if std::env::var_os("PEN_GO_RECORD").is_some() {
        std::fs::write(
            recording_path(suite),
            serde_json::to_vec_pretty(value).unwrap(),
        )
        .unwrap();
    }
}

pub fn previous_recording(suite: &str) -> Option<serde_json::Value> {
    if std::env::var_os("PEN_GO_RECORD").is_some() {
        std::fs::read(recording_path(suite))
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    } else {
        None
    }
}
