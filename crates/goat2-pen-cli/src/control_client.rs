//! One checked connection for all control requests.
use crate::channel::Channel;
use std::{
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};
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
    let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    socket.connect(&socket2::SockAddr::unix(path)?)?;
    Ok(socket)
}
#[cfg(unix)]
fn wait_readable(stream: &Stream, timeout_ms: i32) -> io::Result<i32> {
    use std::os::fd::AsRawFd;
    let mut fd = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd points to one live pollfd for the duration of this call.
    let result = unsafe { libc::poll(&mut fd, 1, timeout_ms) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}
#[cfg(windows)]
fn wait_readable(stream: &Stream, timeout_ms: i32) -> io::Result<i32> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        POLLRDNORM, SOCKET_ERROR, WSAGetLastError, WSAPOLLFD, WSAPoll,
    };
    let mut fd = WSAPOLLFD {
        fd: stream.as_raw_socket() as _,
        events: POLLRDNORM,
        revents: 0,
    };
    // SAFETY: fd points to one live Winsock poll descriptor.
    let result = unsafe { WSAPoll(&mut fd, 1, timeout_ms) };
    if result == SOCKET_ERROR {
        Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }))
    } else {
        Ok(result)
    }
}
fn line(stream: &mut Stream, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "deadline"))?;
        let millis = remaining.as_millis().max(1).min(i32::MAX as u128) as i32;
        match wait_readable(stream, millis) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::TimedOut, "deadline")),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        let mut byte = [0u8; 1];
        if stream.read(&mut byte)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "missing line"));
        }
        if byte[0] == b'\n' {
            return Ok(data);
        }
        // the line, its LF included, fits in 64 KiB (Go's control line limit)
        if data.len() + 1 >= 65536 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        data.push(byte[0]);
    }
}
fn object(bytes: &[u8]) -> io::Result<serde_json::Map<String, serde_json::Value>> {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid response"))
}
pub fn yield_daemon(channel: Channel) -> Result<(), String> {
    let home = channel.home().map_err(|e| e.to_string())?;
    // the folder's channel first, before any socket (Go checks it before control.sock)
    channel.check_home(&home)?;
    let path = home.join("control.sock");
    let mut stream =
        connect(&path).map_err(|_| format!("no daemon answers at {}", path.display()))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .map_err(|e| e.to_string())?;
    let status = line(&mut stream, Instant::now() + Duration::from_secs(2))
        .map_err(|e| format!("daemon implementation check failed: {e}"))?;
    let status = object(&status).map_err(|e| format!("daemon implementation check failed: {e}"))?;
    if status.get("impl").and_then(|v| v.as_str()) != Some("rust") {
        return Err(go_daemon(&path, channel.text_name()));
    }
    stream.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut extra = [0u8; 1];
    let pending = stream.read(&mut extra);
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    match pending {
        // a Rust daemon waits for the request: queued bytes or its end both mean this is not one
        Ok(_) => {
            return Err(
                "daemon implementation check failed: unexpected extra data or close".into(),
            );
        }
        Err(e) if e.kind() != io::ErrorKind::WouldBlock => {
            return Err(format!("pending read: {e}"));
        }
        _ => {}
    }
    stream
        .write_all(b"{\"op\":\"impl.yield\"}\n")
        .map_err(|e| format!("yield write: {e}"))?;
    let reply = line(&mut stream, Instant::now() + Duration::from_secs(2))
        .and_then(|v| object(&v))
        .map_err(|e| format!("yield reply: {e}"))?;
    if let Some(err) = reply.get("error") {
        return Err(err.as_str().map_or_else(|| err.to_string(), str::to_owned));
    }
    Ok(())
}

/// The refusal of a Go daemon (`name`) from an earlier GOAT version, and how to move its node to this program.
pub(crate) fn go_daemon(path: &std::path::Path, name: &str) -> String {
    // releases ship this program as goat2-pen too; a Dev build has only its own name
    let command = if name == "goat2-pen" {
        name.to_owned()
    } else {
        format!("{name}-rust")
    };
    format!(
        "the daemon at {} is Go {name} (no \"impl\":\"rust\" in its status), from an earlier GOAT version: run {command} down and then {command} up to replace it; goat2-pen-rust drives only a Rust daemon",
        path.display()
    )
}
