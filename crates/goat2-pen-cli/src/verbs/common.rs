//! Helpers several verbs share: flag parsing and the exit code of a failure, the state store and the local view,
//! daemon options from the environment, the default node name, short node ids, the terminal-safe labels `ls` and
//! `login` print, and the checked control connection every client verb uses. The replaceable stdin of
//! `common.go:24-25` (`Stdin`) is plain `std::io::stdin` for `pipe`, `login` and `service register`; the signals
//! that end a session (`sessionStopSignals`) are P2-E's, in `pipe`.
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/common.go` (all but `sessionStopSignals`),
//! `qrlabel.go`, Go's `flag` package as the verbs use it (`newFlags`, `parse`, `flagPassed`, `PrintDefaults`), and
//! the client side of the switch check for this binary's own verbs (blueprint "Host opt-in switch contract").

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::mesh_file::MeshFile;

use crate::channel::Channel;

pub(super) fn tag(ch: Channel) -> ChannelTag {
    match ch {
        Channel::Release => ChannelTag::Release,
        Channel::Dev => ChannelTag::Dev,
    }
}

/// `fail`: `pen: <err>` on stderr, exit 1.
pub(super) fn fail(e: impl std::fmt::Display) -> i32 {
    eprintln!("pen: {e}");
    1
}

/// `openState`.
pub(super) fn open_state(ch: Channel) -> Result<Home, String> {
    Home::open(tag(ch)).map_err(|e| e.to_string())
}

// ---- Go's flag package ----

enum Kind {
    Bool(bool),
    Str(String),
    Multi,
}

struct Def {
    name: &'static str,
    kind: Kind,
    usage: &'static str,
}

#[derive(Clone)]
enum Val {
    Bool(bool),
    Str(String),
    Multi(Vec<String>),
}

/// A verb's flags (`flag.NewFlagSet("pen <verb>", ContinueOnError)` with stderr output).
pub(super) struct Flags {
    verb: &'static str,
    defs: Vec<Def>,
    vals: BTreeMap<&'static str, Val>,
    passed: HashSet<&'static str>,
}

/// `strconv.ParseBool`.
fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

impl Flags {
    pub fn new(verb: &'static str) -> Self {
        Flags {
            verb,
            defs: Vec::new(),
            vals: BTreeMap::new(),
            passed: HashSet::new(),
        }
    }

    pub fn bool(mut self, name: &'static str, default: bool, usage: &'static str) -> Self {
        self.vals.insert(name, Val::Bool(default));
        self.defs.push(Def {
            name,
            kind: Kind::Bool(default),
            usage,
        });
        self
    }

    pub fn string(mut self, name: &'static str, default: &str, usage: &'static str) -> Self {
        self.vals.insert(name, Val::Str(default.to_owned()));
        self.defs.push(Def {
            name,
            kind: Kind::Str(default.to_owned()),
            usage,
        });
        self
    }

    pub fn multi(mut self, name: &'static str, usage: &'static str) -> Self {
        self.vals.insert(name, Val::Multi(Vec::new()));
        self.defs.push(Def {
            name,
            kind: Kind::Multi,
            usage,
        });
        self
    }

    pub fn get_bool(&self, name: &str) -> bool {
        matches!(self.vals.get(name), Some(Val::Bool(true)))
    }

    pub fn get_str(&self, name: &str) -> String {
        match self.vals.get(name) {
            Some(Val::Str(s)) => s.clone(),
            _ => String::new(),
        }
    }

    pub fn get_multi(&self, name: &str) -> Vec<String> {
        match self.vals.get(name) {
            Some(Val::Multi(v)) => v.clone(),
            _ => Vec::new(),
        }
    }

    /// `flagPassed`.
    pub fn passed(&self, name: &str) -> bool {
        self.passed.contains(name)
    }

    /// `(*FlagSet).PrintDefaults` after Go's default usage line.
    fn usage(&self) -> String {
        let mut out = format!("Usage of pen {}:\n", self.verb);
        let mut defs: Vec<&Def> = self.defs.iter().collect();
        defs.sort_by_key(|d| d.name);
        for d in defs {
            let (mut tname, mut usage) = match &d.kind {
                Kind::Bool(_) => ("", d.usage.to_owned()),
                Kind::Str(_) => ("string", d.usage.to_owned()),
                Kind::Multi => ("value", d.usage.to_owned()),
            };
            // UnquoteUsage: a back-quoted word in the usage names the argument.
            let quoted;
            if let Some(a) = d.usage.find('\x60')
                && let Some(len) = d.usage[a + 1..].find('\x60')
            {
                quoted = d.usage[a + 1..a + 1 + len].to_owned();
                usage = format!("{}{}{}", &d.usage[..a], quoted, &d.usage[a + 2 + len..]);
                tname = &quoted;
            }
            let mut b = format!("  -{}", d.name);
            if !tname.is_empty() {
                b.push(' ');
                b.push_str(tname);
            }
            if b.len() <= 4 {
                b.push('\t');
            } else {
                b.push_str("\n    \t");
            }
            b.push_str(&usage.replace('\n', "\n    \t"));
            match &d.kind {
                Kind::Bool(true) => b.push_str(" (default true)"),
                Kind::Str(s) if !s.is_empty() => {
                    b.push_str(&format!(" (default {})", crate::pq_flag::quote(s)));
                }
                _ => {}
            }
            out.push_str(&b);
            out.push('\n');
        }
        out
    }

    fn failf(&self, msg: &str) {
        eprint!("{msg}\n{}", self.usage());
    }

    /// `flag.Parse` up to the first positional argument or `--` (consumed); the rest.
    fn parse_flags<'a>(&mut self, mut args: &'a [String]) -> Result<&'a [String], ()> {
        while let Some(a) = args.first() {
            if a.len() < 2 || !a.starts_with('-') {
                break;
            }
            let dashes = if a.starts_with("--") { 2 } else { 1 };
            if dashes == 2 && a.len() == 2 {
                return Ok(&args[1..]);
            }
            args = &args[1..];
            let body = &a[dashes..];
            if body.is_empty() || body.starts_with('-') || body.starts_with('=') {
                self.failf(&format!("bad flag syntax: {a}"));
                return Err(());
            }
            let (name, value) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (body, None),
            };
            let Some(def) = self.defs.iter().find(|d| d.name == name) else {
                if name == "help" || name == "h" {
                    eprint!("{}", self.usage());
                } else {
                    self.failf(&format!("flag provided but not defined: -{name}"));
                }
                return Err(());
            };
            let key = def.name;
            let val = match &def.kind {
                Kind::Bool(_) => match value {
                    None => Val::Bool(true),
                    Some(v) => match parse_bool(&v) {
                        Some(b) => Val::Bool(b),
                        None => {
                            self.failf(&format!(
                                "invalid boolean value {} for -{name}: parse error",
                                crate::pq_flag::quote(&v)
                            ));
                            return Err(());
                        }
                    },
                },
                kind => {
                    let v = match value {
                        Some(v) => v,
                        None => match args.split_first() {
                            Some((v, rest)) => {
                                args = rest;
                                v.clone()
                            }
                            None => {
                                self.failf(&format!("flag needs an argument: -{name}"));
                                return Err(());
                            }
                        },
                    };
                    match (kind, self.vals.get(key)) {
                        (Kind::Multi, Some(Val::Multi(old))) => {
                            let mut all = old.clone();
                            all.push(v);
                            Val::Multi(all)
                        }
                        _ => Val::Str(v),
                    }
                }
            };
            self.vals.insert(key, val);
            self.passed.insert(key);
        }
        Ok(args)
    }

    /// `parse`: flags may come before or after positional arguments; the positional ones.
    pub fn parse(&mut self, args: &[String]) -> Result<Vec<String>, ()> {
        let mut pos = Vec::new();
        let mut args = args;
        loop {
            args = self.parse_flags(args)?;
            let Some((first, rest)) = args.split_first() else {
                return Ok(pos);
            };
            if first == "--" {
                pos.extend(rest.iter().cloned());
                return Ok(pos);
            }
            pos.push(first.clone());
            args = rest;
        }
    }
}

// ---- names and labels ----

/// `envBool`: the first of `names` that holds a boolean word; `def` when none does.
pub(super) fn env_bool(def: bool, names: &[String]) -> bool {
    for n in names {
        match std::env::var(n)
            .unwrap_or_default()
            .trim()
            .to_lowercase()
            .as_str()
        {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }
    def
}

/// `ident.ValidName`: 1 to 32 of a-z 0-9 - _ ., starting with a letter or digit.
pub(super) fn valid_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_.".contains(c))
}

/// `nodeNameFromHost`.
pub(super) fn node_name_from_host(h: &str) -> String {
    let lower = h.to_lowercase();
    let h = lower.strip_suffix(".local").unwrap_or(&lower);
    let mapped: String = h
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut n = mapped.trim_start_matches(['-', '_', '.']).to_owned();
    if n.len() > 32 {
        let mut cut = n[..32].to_owned();
        if n.as_bytes()[32] != b'.'
            && let Some(i) = cut.rfind('.')
            && i > 0
        {
            cut.truncate(i);
        }
        n = cut.trim_end_matches(['-', '_', '.']).to_owned();
    }
    if valid_name(&n) { n } else { "node".into() }
}

/// `os.Hostname`: `gethostname` on Unix, `COMPUTERNAME` on Windows.
fn hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: buf is valid for its length; gethostname writes at most that many bytes.
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc != 0 {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }
}

/// `defaultName`.
pub(super) fn default_name() -> String {
    node_name_from_host(&hostname())
}

/// `short`: the first 8 characters of a node id.
pub(super) fn short(node_id: &str) -> &str {
    node_id.get(..8).unwrap_or(node_id)
}

/// Names an account by its email, which an account may not share (Sign in with Apple; Go `shownEmail`).
pub(super) fn shown_email(email: &str) -> String {
    if email.is_empty() {
        return "an account without an email".into();
    }
    sanitize(email)
}
/// `sanitizeQRLabel`: terminal and bidi controls dropped.
pub(super) fn sanitize(s: &str) -> String {
    s.chars()
        .filter(|&r| {
            let c = r as u32;
            !(r == '\u{fffd}'
                || c < 0x20
                || c == 0x7f
                || (0x80..=0x9f).contains(&c)
                || c == 0x061c
                || c == 0x200e
                || c == 0x200f
                || (0x202a..=0x202e).contains(&c)
                || (0x2066..=0x2069).contains(&c))
        })
        .collect()
}

/// `localView`: the mesh view from disk (no daemon needed).
pub(super) fn local_view(home: &Home) -> Result<View, String> {
    match MeshFile::load(home) {
        Ok(Some(m)) => Ok(m.set.compute_view()),
        Ok(None) => Err(
            "no mesh here yet; run goat2-pen login, goat2-pen join <token>, or goat2-pen up".into(),
        ),
        Err(e) => Err(e.to_string()),
    }
}

// ---- the checked control connection ----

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

/// The deadline of the check (Go's control dial timeout, as P1-C).
pub(super) const CHECK_DEADLINE: Duration = Duration::from_secs(2);
/// The check answer's cap (P1-C: a compact status is under 4 KiB; anything over 64 KiB is no Rust daemon).
const CHECK_CAP: usize = 64 << 10;
/// Answers after the check are bounded only by memory sanity, as Go's `json.Decoder` reads them (`ls` of a large
/// mesh with host keys passes 64 KiB).
const ANSWER_CAP: usize = 256 << 20;

/// A control connection on which a Rust daemon answered the check.
pub(super) struct Checked {
    stream: Stream,
    /// Bytes read past the last line.
    buf: Vec<u8>,
    /// The compact status.
    pub status: serde_json::Map<String, serde_json::Value>,
}

/// What a dial found.
pub(super) enum Dialed {
    /// Nothing listens (`ErrNotRunning`).
    NotRunning,
    Rust(Checked),
}

/// One line (LF removed) from `buf` and then `stream`, at most `cap` bytes with its LF, before `deadline`; bytes
/// after the LF stay in `buf`. The receive timeout is set per read and a refusal to set it is ignored: macOS refuses
/// `SO_RCVTIMEO` once the peer closed, and the answer may already be waiting.
fn read_line(
    stream: &mut Stream,
    buf: &mut Vec<u8>,
    cap: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    // only bytes not looked at yet are scanned, so a long answer costs linear time
    let mut scanned = 0;
    loop {
        if let Some(i) = buf[scanned..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| scanned + i)
        {
            if i + 1 > cap {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            let mut line: Vec<u8> = buf.drain(..=i).collect();
            line.pop();
            return Ok(line);
        }
        scanned = buf.len();
        if buf.len() >= cap {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "deadline"))?;
        let _ = stream.set_read_timeout(Some(left));
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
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
                return Err(io::Error::new(io::ErrorKind::TimedOut, "deadline"));
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Opens `<home>/control.sock` and runs the implementation check on it: only a Rust daemon passes; a Go daemon is
/// refused before it gets anything but the check line.
pub(super) fn dial_checked(home: &Home) -> Result<Dialed, String> {
    dial_checked_kind(home).map_err(|f| match f {
        CheckFailure::Go(e, _) | CheckFailure::Other(e) => e,
    })
}

/// As [dial_checked] for `down`, which stops a Go daemon of an earlier GOAT version too: that is how a node the host
/// cannot move gets to this program. Go serves one request per connection, so `stop` goes on a new one.
pub(super) fn dial_to_stop(home: &Home) -> Result<Dialed, String> {
    match dial_checked_kind(home) {
        Err(CheckFailure::Go(_, status)) => {
            let Ok(stream) = connect(&home.path("control.sock")) else {
                return Ok(Dialed::NotRunning);
            };
            stream
                .set_write_timeout(Some(CHECK_DEADLINE))
                .map_err(|e| e.to_string())?;
            let buf = Vec::new();
            Ok(Dialed::Rust(Checked {
                stream,
                buf,
                status,
            }))
        }
        Err(CheckFailure::Other(e)) => Err(e),
        Ok(dialed) => Ok(dialed),
    }
}

/// Why the implementation check did not pass.
enum CheckFailure {
    /// A Go daemon answered (no `"impl":"rust"`): the refusal, and its status.
    Go(String, serde_json::Map<String, serde_json::Value>),
    /// Anything else: a broken or late answer.
    Other(String),
}

/// What the implementation check found, for the service code's probes (Go's `daemon.CallWithin(status)`).
pub(super) enum DialAnswer {
    /// A Rust daemon passed the check (its pid).
    Rust(i64),
    /// A Go daemon answered; the text names it.
    Go(String),
    /// Nothing listens.
    None,
    /// Something on the socket answered but did not pass the check (broken or late): not proof that nothing runs.
    Unverified(String),
}

/// One implementation check on the node's control socket, the connection then closed without a request.
pub(super) fn dial_answer(home: &Home) -> DialAnswer {
    match dial_checked_kind(home) {
        Ok(Dialed::Rust(c)) => DialAnswer::Rust(c.pid()),
        Ok(Dialed::NotRunning) => DialAnswer::None,
        Err(CheckFailure::Other(e)) => DialAnswer::Unverified(e),
        Err(CheckFailure::Go(e, _)) => DialAnswer::Go(e),
    }
}

fn dial_checked_kind(home: &Home) -> Result<Dialed, CheckFailure> {
    let path = home.path("control.sock");
    let mut stream = match connect(&path) {
        Ok(s) => s,
        // Go's Dial turns every dial error into ErrNotRunning.
        Err(_) => return Ok(Dialed::NotRunning),
    };
    let bad = |e: &dyn std::fmt::Display| {
        CheckFailure::Other(format!("daemon implementation check failed: {e}"))
    };
    stream
        .set_write_timeout(Some(CHECK_DEADLINE))
        .map_err(|e| bad(&e))?;
    stream
        .write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .map_err(|e| bad(&e))?;
    let mut buf = Vec::new();
    let line = read_line(
        &mut stream,
        &mut buf,
        CHECK_CAP,
        Instant::now() + CHECK_DEADLINE,
    )
    .map_err(|e| bad(&e))?;
    let status = serde_json::from_slice::<serde_json::Value>(&line)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| bad(&"invalid response"))?;
    if status.get("impl").and_then(|v| v.as_str()) != Some("rust") {
        let text =
            crate::control_client::go_daemon(&path, goat2_pen_store::dirs::binary(home.channel()));
        return Err(CheckFailure::Go(text, status));
    }
    // A Rust daemon answers the check and then waits for the request: bytes after the line, read with it or queued
    // on the socket, or its end, are not one.
    if !buf.is_empty() || more_waiting(&mut stream).map_err(|e| bad(&e))? {
        return Err(bad(&"unexpected data after the status"));
    }
    Ok(Dialed::Rust(Checked {
        stream,
        buf,
        status,
    }))
}

impl Checked {
    /// The daemon's pid from the compact status.
    pub fn pid(&self) -> i64 {
        self.status.get("pid").and_then(|p| p.as_i64()).unwrap_or(0)
    }

    /// Sends the one request this connection carries.
    pub fn send(&mut self, line: &[u8]) -> Result<(), String> {
        self.stream
            .write_all(line)
            .and_then(|()| self.stream.write_all(b"\n"))
            .map_err(|e| e.to_string())
    }

    /// The next answer line, within `timeout` (none: wait).
    pub fn next(&mut self, timeout: Option<Duration>) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + timeout.unwrap_or(Duration::from_secs(365 * 24 * 3600));
        read_line(&mut self.stream, &mut self.buf, ANSWER_CAP, deadline).map_err(|e| e.to_string())
    }
}

/// Whether bytes, or the peer's end, are waiting on the socket right now (P1-C's check: a Rust daemon answers the
/// check and then waits for the request, so anything more means it is not one).
fn more_waiting(stream: &mut Stream) -> io::Result<bool> {
    stream.set_nonblocking(true)?;
    let mut one = [0u8; 1];
    let r = stream.read(&mut one);
    stream.set_nonblocking(false)?;
    match r {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(e),
    }
}

/// An answer's `error` member, if it is one.
pub(super) fn answer_error(line: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(line).ok()?;
    v.get("error")
        .map(|e| e.as_str().map_or_else(|| e.to_string(), str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn flags_as_go_parses_them() {
        let mut f = Flags::new("t")
            .bool("json", false, "print JSON")
            .multi("relay", "relay URL")
            .string("name", "", "this node's name")
            .bool("zero", true, "z");
        let pos = f
            .parse(&args(&[
                "a",
                "--json",
                "-relay",
                "r1",
                "--relay=r2",
                "b",
                "-zero=false",
                "--",
                "-x",
            ]))
            .unwrap();
        assert_eq!(pos, args(&["a", "b", "-x"]));
        assert!(f.get_bool("json") && !f.get_bool("zero") && f.passed("zero"));
        assert_eq!(f.get_multi("relay"), args(&["r1", "r2"]));
        assert!(!f.passed("name"));
        assert_eq!(
            f.usage(),
            "Usage of pen t:\n  -json\n    \tprint JSON\n  -name string\n    \tthis node's name\n  -relay value\n    \trelay URL\n  -zero\n    \tz (default true)\n"
        );
        assert!(Flags::new("t").parse(&args(&["--nope"])).is_err());
        assert!(
            Flags::new("t")
                .string("n", "", "")
                .parse(&args(&["-n"]))
                .is_err()
        );
    }

    #[test]
    fn names_from_hosts() {
        assert_eq!(node_name_from_host("Jun-MacBook.local"), "jun-macbook");
        assert_eq!(
            node_name_from_host("ip-172-16-255-2.us-west-2.compute.internal"),
            "ip-172-16-255-2.us-west-2"
        );
        assert_eq!(node_name_from_host("___"), "node");
        assert_eq!(sanitize("a\u{1b}[31mb\u{202e}c"), "a[31mbc");
        assert_eq!(short("abcdefghij"), "abcdefgh");
    }
}
