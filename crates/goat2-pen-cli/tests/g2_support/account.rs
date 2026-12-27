//! Gate G2b harness (Phase 0 blueprint, "Gate G2b"): the Go login service (`pen/internal/logintest/cmd/logintest`, built from
//! this checkout) as a child that approves every device flow for one account, CLI children that run in the background
//! (a `login` waiting for a member's approval), the topology matrix shared by the G2b files, and the masking that makes
//! two runs' transcripts compare (ids, keys, fingerprints, mesh ids, URLs, device codes and times).
//!
//! As in the rest of the harness, every child proves it started before a deadline is armed (the service by its `url`
//! line), runs with a cleared environment and a scratch `HOME`, and is killed and reaped on drop. The production login
//! service is never reached: every `login` passes `--login-url` and `GOAT2_PEN_LOGIN` names the same child.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Impl, Node, TOPOLOGIES, WAIT};

/// The account every G2b sign-in is approved as.
pub const SUB: &str = "g2b-sub";
pub const EMAIL: &str = "g2b@example.test";

/// Builds a Go package of this checkout once per test binary, under a lock shared by the test binaries cargo runs at
/// once, into a staging name renamed over the binary (a running copy keeps its file).
pub fn go_build(package: &str, name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("g2b-go");
    std::fs::create_dir_all(&dir).unwrap();
    let lock = std::fs::File::create(dir.join("build.lock")).unwrap();
    lock.lock().unwrap(); // released when `lock` closes
    let out = dir.join(name);
    let staging = dir.join(format!(".{name}.building"));
    let mut cmd = Command::new("go");
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let ok = cmd
        .env("GOTOOLCHAIN", "local")
        .current_dir(root.join("pen"))
        .args(["build", "-o"])
        .arg(&staging)
        .arg(package)
        .status()
        .expect("go is required")
        .success();
    assert!(ok, "go build {package} failed");
    std::fs::rename(&staging, &out).unwrap();
    drop(lock);
    out
}

/// The Go login service binary.
pub fn logintest() -> &'static Path {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| go_build("./internal/logintest/cmd/logintest", "logintest"))
}

/// A `logintest` child approving every sign-in as [`SUB`] / [`EMAIL`], killed and reaped on drop.
pub struct LoginService {
    child: Child,
    _dir: tempfile::TempDir,
    pub url: String,
}

impl LoginService {
    pub fn start() -> LoginService {
        LoginService::start_with(&format!("{SUB},{EMAIL}"), &[])
    }

    /// A service that approves every sign-in as `approve` (`sub,email[,accountId]`), started with more flags.
    pub fn start_with(approve: &str, flags: &[&str]) -> LoginService {
        let dir = tempfile::Builder::new()
            .prefix("g2b-login-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut cmd = Command::new(logintest());
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let child = cmd
            .env_clear()
            .env("HOME", dir.path())
            .args(["--listen", "127.0.0.1:0", "--approve"])
            .arg(approve)
            .args(flags)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn logintest");
        // owned (and reaped on drop) before the readiness wait below can panic
        let mut s = LoginService {
            child,
            _dir: dir,
            url: String::new(),
        };
        let out = s.child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut l = String::new();
            let _ = BufReader::new(out).read_line(&mut l);
            let _ = tx.send(l);
        });
        let line = rx.recv_timeout(WAIT).expect("logintest printed its url");
        s.url = line
            .trim_end()
            .strip_prefix("url ")
            .unwrap_or_else(|| panic!("logintest line {line:?}"))
            .to_owned();
        s
    }
}

impl Drop for LoginService {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A CLI child left running (a `login` that waits for an approval); its output is collected as it comes.
pub struct Bg {
    child: Option<Child>,
    out: Arc<Mutex<Vec<u8>>>,
    err: Arc<Mutex<Vec<u8>>>,
    readers: Vec<std::thread::JoinHandle<()>>,
}

fn collect(
    mut r: impl std::io::Read + Send + 'static,
    to: Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => to.lock().unwrap().extend_from_slice(&buf[..n]),
            }
        }
    })
}

impl Bg {
    pub fn start(node: &Node, imp: Impl, args: &[&str]) -> Bg {
        let mut child = node
            .cmd(imp)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (out, err) = (Arc::default(), Arc::default());
        let readers = vec![
            collect(child.stdout.take().unwrap(), Arc::clone(&out)),
            collect(child.stderr.take().unwrap(), Arc::clone(&err)),
        ];
        Bg {
            child: Some(child),
            out,
            err,
            readers,
        }
    }

    /// Stdout so far.
    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    /// Polls stdout until it holds `what` (bounded by [`WAIT`]).
    pub fn wait_stdout(&self, what: &str) {
        let deadline = Instant::now() + WAIT;
        while !self.stdout().contains(what) {
            // discipline-allow: test-wall-clock bound of a poll after the child started
            assert!(
                Instant::now() < deadline,
                "no {what:?} in time; stdout:\n{}\nstderr:\n{}",
                self.stdout(),
                String::from_utf8_lossy(&self.err.lock().unwrap())
            );
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child started, never a sleep then read
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits for the child to end by itself (bounded by `within`): its output.
    pub fn finish(mut self, within: Duration) -> Output {
        let mut child = self.child.take().unwrap();
        let deadline = Instant::now() + within;
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the background CLI did not end within {within:?}; stdout:\n{}\nstderr:\n{}",
                    self.stdout(),
                    String::from_utf8_lossy(&self.err.lock().unwrap())
                );
            }
            // discipline-allow: test-fixed-sleep bounded poll of a child's end, never a sleep then read
            std::thread::sleep(Duration::from_millis(20));
        };
        for r in self.readers.drain(..) {
            let _ = r.join();
        }
        Output {
            status,
            stdout: self.out.lock().unwrap().clone(),
            stderr: self.err.lock().unwrap().clone(),
        }
    }
}

impl Drop for Bg {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Polls op `req` until `pred` holds (bounded by [`WAIT`]).
pub fn wait_op(node: &Node, req: &Value, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        let v = node.op(req);
        if pred(&v) {
            return v;
        }
        assert!(
            Instant::now() < deadline,
            "{} ({}): {what} did not happen; last answer to {req}:\n{v:#}",
            node.name,
            node.imp.label()
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Polls op `req` while `pred` does not hold, for at most `within`: the last answer (a state that may or may not
/// settle, compared between implementations afterwards).
pub fn settle_op(
    node: &Node,
    req: &Value,
    within: Duration,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + within;
    loop {
        let v = node.op(req);
        if pred(&v) || Instant::now() >= deadline {
            return v;
        }
        // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Replaces the values that differ between runs by labels.
#[derive(Default, Clone)]
pub struct Masker {
    pairs: Vec<(String, String)>,
}

impl Masker {
    pub fn new() -> Masker {
        Masker::default()
    }

    pub fn add(&mut self, from: &str, to: &str) {
        if !from.is_empty() {
            self.pairs.push((from.to_owned(), to.to_owned()));
        }
    }

    /// A node's id (and its 8-character short form), keys, fingerprint and request id (the fingerprint's first 9
    /// characters), and its scratch home.
    pub fn node(&mut self, n: &Node, label: &str) {
        let id = n.identity();
        let node_id = id["nodeId"].as_str().unwrap_or_default().to_owned();
        let noise = id["noisePub"].as_str().unwrap_or_default().to_owned();
        let sign = id["signPub"].as_str().unwrap_or_default().to_owned();
        let fp = goat2_pen_proto::identity::decode_key_32(&noise)
            .map(|k| goat2_pen_proto::identity::fingerprint(&k))
            .unwrap_or_default();
        self.add(&node_id, &format!("<{label}-ID>"));
        if node_id.len() >= 8 {
            self.add(&node_id[..8], &format!("<{label}-SHORT>"));
        }
        self.add(&noise, &format!("<{label}-NOISE>"));
        self.add(&sign, &format!("<{label}-SIGN>"));
        self.add(&fp, &format!("<{label}-FP>"));
        if fp.len() >= 9 {
            self.add(&fp[..9], &format!("<{label}-REQ>"));
        }
        self.add(&n.path().display().to_string(), &format!("<{label}-HOME>"));
    }

    /// `s` with every pair replaced (longest first), the device code, the milliseconds after sign-in, local times
    /// (`YYYY-MM-DD HH:MM:SS`) and ages (`(3s ago)`) masked.
    pub fn apply(&self, s: &str) -> String {
        let mut out = super::mask(s, &self.pairs);
        out = mask_after(
            &out,
            "type the code ",
            |c| c.is_ascii_alphanumeric() || c == '-',
            "<CODE>",
        );
        out = mask_before(&out, " ms after sign-in", "<N>");
        out = mask_times(&out);
        mask_ages(&out)
    }

    /// A CLI run: its exit code, stdout and stderr, masked.
    pub fn out(&self, what: &str, o: &Output) -> String {
        self.apply(&format!(
            "{what}: exit {:?}\n--- stdout\n{}--- stderr\n{}",
            o.status.code(),
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ))
    }

    /// A JSON answer, masked.
    pub fn json(&self, what: &str, v: &Value) -> String {
        self.apply(&format!("{what}: {v}"))
    }
}

/// Every `marker` followed by a run of characters `keep` accepts: the run replaced by `with`.
fn mask_after(s: &str, marker: &str, keep: impl Fn(char) -> bool, with: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(marker) {
        out.push_str(&rest[..i + marker.len()]);
        rest = &rest[i + marker.len()..];
        let end = rest.find(|c: char| !keep(c)).unwrap_or(rest.len());
        out.push_str(with);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The word before every `marker` replaced by `with`.
fn mask_before(s: &str, marker: &str, with: &str) -> String {
    s.lines()
        .map(|l| match l.find(marker) {
            Some(i) => {
                let start = l[..i].rfind(' ').map_or(0, |j| j + 1);
                format!("{}{with}{}", &l[..start], &l[i..])
            }
            None => l.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if s.ends_with('\n') { "\n" } else { "" }
}

/// `YYYY-MM-DD HH:MM:SS` -> `<TIME>`.
fn mask_times(s: &str) -> String {
    let shape = b"dddd-dd-dd dd:dd:dd";
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let hit = b.len() - i >= shape.len()
            && shape.iter().zip(&b[i..]).all(|(p, c)| match p {
                b'd' => c.is_ascii_digit(),
                p => p == c,
            });
        if hit {
            out.push_str("<TIME>");
            i += shape.len();
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// `(12s ago)`, `(3m ago)` -> `(<AGE> ago)`.
fn mask_ages(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(" ago)") {
        let head = &rest[..i];
        let start = head.rfind('(').map_or(i, |j| j + 1);
        let age = &head[start..];
        if !age.is_empty() && age.chars().all(|c| c.is_ascii_alphanumeric()) {
            out.push_str(&head[..start]);
            out.push_str("<AGE>");
        } else {
            out.push_str(head);
        }
        out.push_str(" ago)");
        rest = &rest[i + " ago)".len()..];
    }
    out.push_str(rest);
    out
}

/// Runs `f` once per topology on its own thread; the transcripts in [`TOPOLOGIES`] order.
pub fn per_topology(f: fn(Impl, Impl) -> Vec<String>) -> Vec<Vec<String>> {
    on_topologies(&TOPOLOGIES, f)
}

/// [`per_topology`] over `pairs` (Go-Go first).
pub fn on_topologies(pairs: &[(Impl, Impl)], f: fn(Impl, Impl) -> Vec<String>) -> Vec<Vec<String>> {
    let handles: Vec<_> = pairs
        .iter()
        .map(|&(a, b)| {
            std::thread::Builder::new()
                .name(format!("{}-{}", a.label(), b.label()))
                .spawn(move || f(a, b))
                .unwrap()
        })
        .collect();
    // every thread is joined before any failure is reported, so no topology's children outlive the test
    let results: Vec<_> = handles.into_iter().map(|h| h.join()).collect();
    results
        .into_iter()
        .zip(pairs)
        .map(|(r, (a, b))| {
            r.unwrap_or_else(|_| {
                panic!(
                    "topology {}-{} failed (its panic is printed above)",
                    a.label(),
                    b.label()
                )
            })
        })
        .collect()
}

/// Record the original Go transcript, keyed by its test and scenario, for later replay.
#[track_caller]
pub fn record_go(what: &str, transcript: &[String]) {
    if std::env::var("PEN_GO_RECORD").as_deref() != Ok("1") {
        return;
    }
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    let caller = std::panic::Location::caller();
    let suite = Path::new(caller.file())
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap();
    let dir = std::env::var_os("PEN_GO_RECORD_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded"),
        PathBuf::from,
    );
    let path = dir.join(format!("{suite}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut data: serde_json::Map<String, Value> = std::fs::read(&path)
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or_default();
    let current = std::thread::current();
    let test = current.name().expect("named test thread");
    let key = format!("{test}:{what}");
    let value = serde_json::to_value(transcript).unwrap();
    if let Some(previous) = data.insert(key.clone(), value.clone()) {
        assert_eq!(previous, value, "Go recording changed within a run: {key}");
    }
    std::fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
}

/// Every topology's transcript equals the first (Go-Go): the first differing line of each is reported, with both.
#[track_caller]
pub fn same_as_go_go(pairs: &[(Impl, Impl)], all: &[Vec<String>]) {
    let mut diffs = Vec::new();
    for (t, (a, b)) in all.iter().zip(pairs).skip(1) {
        if t == &all[0] {
            continue;
        }
        let i = t
            .iter()
            .zip(&all[0])
            .position(|(x, y)| x != y)
            .unwrap_or(t.len().min(all[0].len()));
        diffs.push(format!(
            "topology {}-{} differs from go-go at step {i}:\n--- go-go\n{}\n--- {}-{}\n{}",
            a.label(),
            b.label(),
            all[0].get(i).map_or("<none>", String::as_str),
            a.label(),
            b.label(),
            t.get(i).map_or("<none>", String::as_str),
        ));
    }
    assert!(diffs.is_empty(), "{}", diffs.join("\n\n"));
    record_go("topology", &all[0]);
}
/// Two runs' transcripts (Go's first) are equal: both are printed, and the first differing step is reported.
#[track_caller]
pub fn report_same(what: &str, go: &[String], rust: &[String]) {
    eprintln!(
        "==== {what}\n--- go\n{}\n--- rust\n{}",
        go.join("\n"),
        rust.join("\n")
    );
    if go == rust {
        record_go(what, go);
        return;
    }
    let i = go
        .iter()
        .zip(rust)
        .position(|(x, y)| x != y)
        .unwrap_or(go.len().min(rust.len()));
    panic!(
        "{what}: differs from Go at step {i}:\n--- go\n{}\n--- rust\n{}",
        go.get(i).map_or("<none>", String::as_str),
        rust.get(i).map_or("<none>", String::as_str)
    );
}
/// `ls --json` without what changes with time (times, presence, traffic, the uplink and relay shown by status).
pub fn ls_view(v: &Value) -> Value {
    const VOLATILE: [&str; 9] = [
        "since", "lastSeen", "online", "rttMs", "rttAt", "traffic", "uplink", "relay", "path",
    ];
    fn strip(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| !VOLATILE.contains(&k.as_str()))
                    .map(|(k, x)| (k.clone(), strip(x)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
            x => x.clone(),
        }
    }
    strip(v)
}

/// The files a home's state folder holds (sockets, locks and the daemon's pid file left out).
pub fn home_files(n: &Node) -> Vec<String> {
    let mut f: Vec<String> = std::fs::read_dir(n.pen())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        // daemon.json and the temporary file of its atomic rewrite (`.daemon.json.tmp<n>`) follow the running daemon's
        // uplink state on their own schedule
        .filter(|f| {
            !f.ends_with(".lock") && f != "daemon.json" && !f.starts_with(".daemon.json.tmp")
        })
        .collect();
    f.sort();
    f
}

/// An unsigned entitlement JWT with `claims` (a node reads its claims; a relay, which checks signatures, refuses it).
pub fn jwt(claims: &str) -> String {
    format!(
        "eyJhbGciOiJFZERTQSJ9.{}.sig",
        super::b64url(claims.as_bytes())
    )
}

/// `account.status` without what follows other processes' timing: the vouch counters (the login service's registry
/// answers on its own schedule) kept as present or absent, and `uplink` dropped where `keep_uplink` is false.
pub fn account_view(v: &Value, keep_uplink: bool) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        if o.contains_key("meshVouch") {
            o.insert("meshVouch".into(), serde_json::json!("<present>"));
        }
        if !keep_uplink {
            o.remove("uplink");
        }
    }
    v
}

/// A queued account request as the `pending` op lists it: its keys, and the values that do not change between runs.
pub fn pending_view(p: &Value) -> Value {
    let mut keys: Vec<&String> = p
        .as_object()
        .map(|o| o.keys().collect())
        .unwrap_or_default();
    keys.sort();
    let stable = [
        "id",
        "fingerprint",
        "name",
        "nodeId",
        "signPub",
        "email",
        "sub",
        "issuer",
        "deviceOs",
        "meshId",
        "approverNodeId",
        "hostFingerprint",
        "observedRemoteAddr",
        "acctGen",
    ];
    let mut vals = serde_json::Map::new();
    for k in stable {
        if let Some(x) = p.get(k) {
            vals.insert(k.to_owned(), x.clone());
        }
    }
    serde_json::json!({"keys": keys, "values": vals})
}
