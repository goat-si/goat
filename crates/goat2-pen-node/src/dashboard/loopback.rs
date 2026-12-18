//! The page's actions run the same daemon ops the CLI sends (Go's `ds.d.do`). Lanes register their ops with P2-A's
//! registry, which no other lane can reach in process, so the dashboard sends each op line to this node's own control
//! socket: first `{"op":"status","continue":true}` (only a Rust daemon passes, the switch contract's check), then the
//! op, then one answer line. The op therefore passes the gates every client passes: an op no installed lane serves
//! answers `unknown op`, and a node that failed closed refuses every mutating op.
//!
//! Owner: lane P2-I (dashboard). Ports the `d.do` call of `pen/internal/daemon/dashboard.go` `run`.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The check line of the switch contract.
const CHECK: &[u8] = b"{\"op\":\"status\",\"continue\":true}\n";
/// How long the check may take.
const CHECK_WAIT: Duration = Duration::from_secs(10);
/// How long an op may take: approve, revoke and lock push to every member (30 s each), as Go's write timeout allows.
pub const ANSWER_WAIT: Duration = Duration::from_secs(90);
/// The longest check answer read: a Rust daemon's compact status is under 4 KiB, and the switch contract reads at
/// most 64 KiB (a longer line cannot be from Rust).
const CHECK_CAP: usize = 64 << 10;
/// The longest op answer read (an `ls` of a full mesh stays far below it).
const LINE_CAP: usize = 16 << 20;

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = socket2::Socket;

#[cfg(unix)]
fn connect(path: &Path) -> io::Result<Stream> {
    Stream::connect(path)
}

#[cfg(windows)]
fn connect(path: &Path) -> io::Result<Stream> {
    let s = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    s.connect(&socket2::SockAddr::unix(path)?)?;
    Ok(s)
}

fn read_line(
    s: &mut Stream,
    buf: &mut Vec<u8>,
    cap: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    loop {
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            if i + 1 > cap {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "answer over the cap",
                ));
            }
            return Ok(buf.drain(..=i).collect());
        }
        if buf.len() >= cap {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "answer over the cap",
            ));
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "i/o timeout"))?;
        s.set_read_timeout(Some(left))?;
        let mut chunk = [0u8; 8192];
        let room = chunk.len().min(cap - buf.len());
        match s.read(&mut chunk[..room]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the daemon closed the connection",
                ));
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "i/o timeout"));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn call_blocking(sock: &Path, line: &[u8]) -> Result<Vec<u8>, String> {
    let mut s = connect(sock).map_err(|e| format!("control socket: {e}"))?;
    s.set_write_timeout(Some(CHECK_WAIT))
        .map_err(|e| e.to_string())?;
    s.write_all(CHECK).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let first = read_line(&mut s, &mut buf, CHECK_CAP, Instant::now() + CHECK_WAIT)
        .map_err(|e| e.to_string())?;
    let is_rust = serde_json::from_slice::<serde_json::Value>(&first)
        .ok()
        .is_some_and(|v| v.get("impl").and_then(|i| i.as_str()) == Some("rust"));
    if !is_rust {
        return Err("the control socket is not served by this Rust node".into());
    }
    s.write_all(line).map_err(|e| e.to_string())?;
    read_line(&mut s, &mut buf, LINE_CAP, Instant::now() + ANSWER_WAIT).map_err(|e| e.to_string())
}

/// Runs the op `line` (LF included) on the control socket at `sock`: its answer line, or the `error` it answered.
pub async fn call(sock: PathBuf, line: Vec<u8>) -> Result<Vec<u8>, String> {
    let answer = tokio::task::spawn_blocking(move || call_blocking(&sock, &line))
        .await
        .map_err(|e| e.to_string())??;
    if let Ok(serde_json::Value::Object(m)) = serde_json::from_slice::<serde_json::Value>(&answer)
        && let Some(e) = m.get("error")
    {
        return Err(e.as_str().map_or_else(|| e.to_string(), str::to_owned));
    }
    Ok(answer)
}
