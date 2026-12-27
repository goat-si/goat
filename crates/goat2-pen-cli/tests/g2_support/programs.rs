//! The programs a G2 mesh serves and the CLI children that reach them: a TCP echo, a PENSVC/1 echo program, the
//! `service register` holder, `pipe` and `forward`. Each child proves it started (its registered, ready or forwarding
//! line) before a test arms a deadline, and is killed and reaped on drop.

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_pen_proto::tokens::service::{parse_answer, service_challenge_line, service_mac};
use goat2_pen_proto::wire::ChannelTag;

use super::{Impl, Node, WAIT, line_reader};

/// Ends an accept loop when dropped: it marks the loop stopped and connects once to wake its accept.
pub struct Stopper {
    port: u16,
    stopped: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Stopper {
    fn drop(&mut self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Serves every connection `l` accepts with `each` on a thread of its own, until the returned [`Stopper`] drops.
fn accept_loop(l: TcpListener, each: impl Fn(TcpStream) + Send + 'static) -> Stopper {
    let port = l.local_addr().unwrap().port();
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = Arc::clone(&stopped);
    std::thread::spawn(move || {
        for c in l.incoming() {
            if seen.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let Ok(c) = c else { return };
            each(c);
        }
    });
    Stopper { port, stopped }
}

/// Kills and reaps a child that has not been handed to its owner yet (a readiness check that panics leaves nothing).
struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn get(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
    fn take(mut self) -> Child {
        self.0.take().unwrap()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// A TCP echo on loopback (a member's `tcp` stream and `forward` reach it).
pub struct TcpEcho {
    pub port: u16,
    _stop: Stopper,
}

impl TcpEcho {
    pub fn start() -> TcpEcho {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let stop = accept_loop(l, |mut c| {
            std::thread::spawn(move || {
                let mut w = c.try_clone().unwrap();
                let _ = std::io::copy(&mut c, &mut w);
                let _ = w.shutdown(std::net::Shutdown::Write);
            });
        });
        TcpEcho { port, _stop: stop }
    }
}

/// A program that serves a Pen service: it passes the PENSVC/1 proof with its key, records the identity line the
/// node sends (line 3), then echoes the stream.
pub struct ServiceProgram {
    pub port: u16,
    pub key: [u8; 32],
    pub name: String,
    pub identities: Arc<Mutex<Vec<String>>>,
    /// Connections the node opened to the program.
    pub accepts: Arc<std::sync::atomic::AtomicUsize>,
    /// Streams that reached their end (the member's FIN) after line 3.
    pub ends: Arc<std::sync::atomic::AtomicUsize>,
    _stop: Stopper,
}

impl ServiceProgram {
    pub fn start(name: &str, key: [u8; 32]) -> ServiceProgram {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let identities = Arc::new(Mutex::new(Vec::new()));
        let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&accepts);
        let ends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ended = Arc::clone(&ends);
        let (ids, label) = (
            Arc::clone(&identities),
            format!("{}-svc/1 {name}", ChannelTag::Release.proto()),
        );
        let stop = accept_loop(l, move |c| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (ids, label, ended) = (Arc::clone(&ids), label.clone(), Arc::clone(&ended));
            std::thread::spawn(move || {
                if serve_program(c, &key, &label, &ids) {
                    ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        });
        ServiceProgram {
            port,
            key,
            name: name.to_owned(),
            identities,
            accepts,
            ends,
            _stop: stop,
        }
    }

    /// The key line `service register` reads on stdin.
    pub fn key_line(&self) -> String {
        format!("{}\n", b64url(&self.key))
    }
}

pub fn b64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for ch in b.chunks(3) {
        let n = (u32::from(ch[0]) << 16)
            | (u32::from(*ch.get(1).unwrap_or(&0)) << 8)
            | u32::from(*ch.get(2).unwrap_or(&0));
        let chars = ch.len() + 1;
        for i in 0..chars {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// One delivery; true when the stream reached the member's FIN.
fn serve_program(c: TcpStream, key: &[u8; 32], label: &str, ids: &Mutex<Vec<String>>) -> bool {
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut w = c;
    let mut l1 = String::new();
    if r.read_line(&mut l1).is_err() {
        return false;
    }
    let Some(nd) = l1
        .strip_prefix("PENSVC/1 ")
        .and_then(|s| goat2_pen_proto::tokens::service::decode_key32(s.trim_end()))
    else {
        return false;
    };
    if l1 != service_challenge_line(&nd) {
        return false;
    }
    let ng = [7u8; 32];
    let a = service_mac(key, label, &[&nd, &ng]);
    let answer = format!("{} {}\n", b64url(&ng), b64url(&a));
    assert!(parse_answer(answer.as_bytes()).is_some());
    if w.write_all(answer.as_bytes()).is_err() {
        return false;
    }
    let mut l3 = String::new();
    if r.read_line(&mut l3).is_err() || l3.is_empty() {
        return false;
    }
    ids.lock().unwrap().push(l3.trim_end().to_owned());
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf) {
            Ok(0) => {
                let _ = w.shutdown(std::net::Shutdown::Write);
                return true;
            }
            Err(_) => return false,
            Ok(n) => {
                if w.write_all(&buf[..n]).is_err() {
                    return false;
                }
            }
        }
    }
}

/// A `service register` child holding a registration while its stdin stays open.
pub struct Holder {
    child: Child,
    stdin: Option<ChildStdin>,
    pub lines: mpsc::Receiver<String>,
    pub registered: String,
}

impl Holder {
    pub fn start(node: &Node, imp: Impl, prog: &ServiceProgram) -> Holder {
        let child = node
            .cmd(imp)
            .args([
                "service",
                "register",
                &prog.name,
                "--port",
                &prog.port.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut child = ChildGuard(Some(child));
        let mut stdin = child.get().stdin.take().unwrap();
        stdin.write_all(prog.key_line().as_bytes()).unwrap();
        let lines = line_reader(child.get().stdout.take().unwrap());
        let errs = line_reader(child.get().stderr.take().unwrap());
        let registered = match lines.recv_timeout(WAIT) {
            Ok(l) => l,
            Err(_) => panic!(
                "no registered line from {}: {:?}",
                node.name,
                errs.try_iter().collect::<Vec<_>>()
            ),
        };
        Holder {
            child: child.take(),
            stdin: Some(stdin),
            lines,
            registered,
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Holder {
    /// Forwards one op line to the node on the registration (contract "Ops on the registration") and returns the
    /// reply the holder prints (bounded by [`WAIT`]).
    pub fn send(&mut self, op: &serde_json::Value) -> String {
        let s = self.stdin.as_mut().expect("the holder's stdin is open");
        s.write_all(format!("{op}\n").as_bytes()).unwrap();
        let (reply_type, correlation) = match op["op"].as_str().unwrap() {
            "service.clients" => ("clients", "gen"),
            "service.clients.vouch" => ("vouched", "gen"),
            "service.invite" => ("invite", "id"),
            "service.invite.cancel" => ("invite-cancelled", "id"),
            name => panic!("unknown holder request {name}"),
        };
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let line = self
                .lines
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .expect("holder reply");
            let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
            match reply["t"].as_str() {
                Some("invite-burned" | "invite-exhausted") => {}
                Some("refused") => {
                    assert_eq!(reply["op"], op["op"], "{line}");
                    return line;
                }
                _ => {
                    assert_eq!(reply["t"], reply_type, "{line}");
                    assert_eq!(reply[correlation], op[correlation], "{line}");
                    return line;
                }
            }
        }
    }
}

/// A `pipe` child: stdin and stdout are the stream, stderr carries the ready and path lines.
pub struct Pipe {
    child: Child,
    stdin: Option<ChildStdin>,
    out: mpsc::Receiver<Vec<u8>>,
    pub err: mpsc::Receiver<String>,
}

impl Pipe {
    pub fn start(node: &Node, imp: Impl, args: &[&str]) -> Pipe {
        let mut child = node
            .cmd(imp)
            .arg("pipe")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let mut so = child.stdout.take().unwrap();
        let (tx, out) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match so.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let err = line_reader(child.stderr.take().unwrap());
        Pipe {
            child,
            stdin,
            out,
            err,
        }
    }

    /// The next stderr line.
    pub fn err_line(&self) -> String {
        self.err.recv_timeout(WAIT).unwrap_or_default()
    }

    /// Writes `b` and reads the same number of bytes back.
    pub fn echo(&mut self, b: &[u8]) -> Vec<u8> {
        self.stdin.as_mut().unwrap().write_all(b).unwrap();
        let mut got = Vec::new();
        let deadline = Instant::now() + WAIT;
        while got.len() < b.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.out.recv_timeout(left) {
                Ok(c) => got.extend(c),
                Err(_) => break,
            }
        }
        got
    }

    /// [`Self::echo`] on a pipe that may have ended: a failed write reads nothing back.
    pub fn try_echo(&mut self, b: &[u8]) -> Vec<u8> {
        let wrote = self.stdin.as_mut().is_some_and(|s| s.write_all(b).is_ok());
        let mut got = Vec::new();
        let deadline = Instant::now() + WAIT;
        while wrote && got.len() < b.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.out.recv_timeout(left) {
                Ok(c) => got.extend(c),
                Err(_) => break,
            }
        }
        got
    }

    /// Waits for the pipe to end; its exit code and the rest of stderr.
    pub fn finish(mut self) -> (Option<i32>, String) {
        drop(self.stdin.take());
        let deadline = Instant::now() + WAIT;
        let code = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s.code();
            }
            // discipline-allow: test-wall-clock bound of a poll after the child proved it started
            assert!(Instant::now() < deadline, "the pipe did not end in time");
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        while let Ok(l) = self.err.recv_timeout(Duration::from_secs(2)) {
            rest.push_str(&l);
        }
        (code, rest)
    }

    /// Waits for the pipe to end on its own (stdin kept open).
    pub fn wait_end(mut self) -> (Option<i32>, String) {
        let deadline = Instant::now() + WAIT;
        let code = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s.code();
            }
            // discipline-allow: test-wall-clock bound of a poll after the child proved it started
            assert!(Instant::now() < deadline, "the pipe did not end in time");
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        while let Ok(l) = self.err.recv_timeout(Duration::from_secs(2)) {
            rest.push_str(&l);
        }
        drop(self.stdin.take());
        (code, rest)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A `forward` child; its first stdout line is the forwarding line.
pub struct Forward {
    child: Child,
    _stdin: ChildStdin,
    pub line: String,
    pub local: u16,
    pub err: mpsc::Receiver<String>,
}

impl Forward {
    pub fn start(node: &Node, imp: Impl, args: &[&str]) -> Forward {
        let child = node
            .cmd(imp)
            .arg("forward")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut child = ChildGuard(Some(child));
        let stdin = child.get().stdin.take().unwrap();
        let out = line_reader(child.get().stdout.take().unwrap());
        let err = line_reader(child.get().stderr.take().unwrap());
        let line = match out.recv_timeout(WAIT) {
            Ok(l) => l,
            Err(_) => panic!(
                "no forwarding line from {}: {:?}",
                node.name,
                err.try_iter().collect::<Vec<_>>()
            ),
        };
        // "forwarding 127.0.0.1:<local> -> <name>:<port> (Ctrl-C stops)"
        let local = line
            .split_whitespace()
            .nth(1)
            .and_then(|a| a.rsplit(':').next())
            .and_then(|p| p.parse().ok())
            .unwrap_or_else(|| panic!("forwarding line {line:?}"));
        Forward {
            child: child.take(),
            _stdin: stdin,
            line,
            local,
            err,
        }
    }

    /// One connection through the forward: writes `b`, half-closes, reads to the end.
    pub fn echo(&self, b: &[u8]) -> Vec<u8> {
        let mut c = TcpStream::connect(("127.0.0.1", self.local)).unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        c.write_all(b).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        let mut got = Vec::new();
        // the forward's end must come as an EOF, not as the read timeout
        c.read_to_end(&mut got)
            .expect("the forwarded stream ended with an EOF");
        got
    }

    /// Waits for the forward to end by itself.
    pub fn wait_end(mut self) -> (Option<i32>, String) {
        let deadline = Instant::now() + WAIT;
        let code = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s.code();
            }
            // discipline-allow: test-wall-clock bound of a poll after the child proved it started
            assert!(Instant::now() < deadline, "the forward did not end in time");
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        while let Ok(l) = self.err.recv_timeout(Duration::from_secs(2)) {
            rest.push_str(&l);
        }
        (code, rest)
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A TCP proxy on loopback in front of `target` that counts the connections it accepted.
pub struct CountingProxy {
    pub port: u16,
    pub accepted: Arc<std::sync::atomic::AtomicUsize>,
    _stop: Stopper,
}

impl CountingProxy {
    pub fn start(target: u16) -> CountingProxy {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&accepted);
        let stop = accept_loop(l, move |c| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let Ok(up) = TcpStream::connect(("127.0.0.1", target)) else {
                return;
            };
            for (mut from, mut to) in [(c.try_clone().unwrap(), up.try_clone().unwrap()), (up, c)] {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        CountingProxy {
            port,
            accepted,
            _stop: stop,
        }
    }

    pub fn count(&self) -> usize {
        self.accepted.load(std::sync::atomic::Ordering::SeqCst)
    }
}
