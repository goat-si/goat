//! T3 (blueprint "Differential conformance"): one home served by the Go oracle and then by the Rust daemon, compared
//! reply by reply. The Rust home is a copy of the Go one, so ids, keys, the mesh and every deterministic value are
//! equal; pids and times are masked. The only allowed differences are the Rust-only additions: `impl` first in
//! `status` and `watch.snapshot`, and `features` absent while Rust serves none of Go's (D9). The CLIs' `identity
//! --json`, `ls`, `ls --json` (daemon and offline) and `down` are compared byte for byte. Then the rollback (`yield`,
//! then Go on the same home) and, through the real binary, a home holding account state (D7a lifted: both serve it).
//!
//! Daemons are children with a scratch `HOME` and a cleared environment, started with a ready pipe (fd 3,
//! `GOAT2_PEN_READY_FD`) whose `ready` line is awaited before any deadline (AGENTS.md fake-child rule), and killed by
//! their guard if a test fails.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

const READY_WAIT: Duration = Duration::from_secs(30);
/// A throwaway public host key (the fixture of Go's `hostkeys` record; public, no secret).
const HOST_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvFVxVXYPWzo/Ew8rzgbupTS+OFWE6v+l5BeRchtf06 t3\n";

fn recording_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/t3_control.json")
}

fn recording() -> serde_json::Value {
    std::fs::read(recording_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn record_case(name: &str, value: serde_json::Value) {
    if std::env::var_os("PEN_GO_RECORD").is_none() {
        return;
    }
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = LOCK.lock().unwrap();
    let path = recording_path();
    let mut all = recording();
    all[name] = value;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec_pretty(&all).unwrap()).unwrap();
}

fn output_value(out: &Output) -> serde_json::Value {
    serde_json::json!({
        "code": out.status.code(),
        "stdout": String::from_utf8(out.stdout.clone()).unwrap(),
        "stderr": String::from_utf8(out.stderr.clone()).unwrap(),
    })
}

const NODE_FILES: [&str; 4] = ["channel", "identity.json", "config.json", "mesh.json"];

fn node_files(home: &Home) -> serde_json::Value {
    NODE_FILES
        .into_iter()
        .map(|f| {
            (
                f.to_owned(),
                serde_json::json!(std::fs::read_to_string(home.pen().join(f)).unwrap()),
            )
        })
        .collect::<serde_json::Map<String, serde_json::Value>>()
        .into()
}

fn all_home_files(home: &Home) -> serde_json::Value {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::read_dir(home.pen())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let value = serde_json::json!({
                "mode": entry.metadata().unwrap().permissions().mode() & 0o777,
                "bytes": std::fs::read(entry.path()).unwrap(),
            });
            (name, value)
        })
        .collect::<serde_json::Map<String, serde_json::Value>>()
        .into()
}

fn recorded_seed(home: &Home, case: &str) -> bool {
    if std::env::var_os("PEN_GO_RECORD").is_none() {
        return false;
    }
    let all = recording();
    let Some(case) = all.get(case) else {
        return false;
    };
    std::fs::create_dir_all(home.pen()).unwrap();
    if let Some(files) = case.get("all_home").and_then(serde_json::Value::as_object) {
        use std::os::unix::fs::PermissionsExt as _;
        for (name, file) in files {
            let bytes: Vec<u8> = serde_json::from_value(file["bytes"].clone()).unwrap();
            let path = home.pen().join(name);
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(
                path,
                std::fs::Permissions::from_mode(file["mode"].as_u64().unwrap() as u32),
            )
            .unwrap();
        }
    } else {
        let seed = &case["home"];
        for f in NODE_FILES {
            std::fs::write(home.pen().join(f), seed[f].as_str().unwrap()).unwrap();
        }
    }
    true
}

fn go() -> &'static Path {
    static GO: OnceLock<PathBuf> = OnceLock::new();
    GO.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-t3/release");
        let mut cmd = Command::new("go");
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let ok = cmd
            .current_dir(root.join("pen"))
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .status()
            .expect("go is required")
            .success();
        assert!(ok, "Go release build failed");
        out
    })
}

fn rust() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
}

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        Home(
            tempfile::Builder::new()
                .prefix("t3-")
                .tempdir_in("/tmp")
                .unwrap(),
        )
    }
    fn pen(&self) -> PathBuf {
        self.0.path().join("pen")
    }
    fn sock(&self) -> PathBuf {
        self.pen().join("control.sock")
    }
    /// A home whose Go daemon publishes a host key and a login user (Go's `hostkeys` record).
    fn with_keys() -> Home {
        let h = Home::new();
        let keys = h.0.path().join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::write(keys.join("ssh_host_ed25519_key.pub"), HOST_KEY).unwrap();
        h
    }
    fn cmd(&self, bin: &Path) -> Command {
        let mut c = Command::new(bin);
        let keys = self.0.path().join("keys");
        let (glob, user) = if keys.exists() {
            (keys.join("ssh_host_*_key.pub").into_os_string(), "t3user")
        } else {
            ("none".into(), "none")
        };
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.0.path())
            .env("GOAT2_PEN_HOME", self.pen())
            .env("GOAT2_PEN_HOSTKEYS", glob)
            .env("GOAT2_PEN_SSH_USER", user)
            .env("GOAT2_PEN_SSH_DIR", self.0.path().join("ssh"))
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off");
        c
    }
    fn cli(&self, bin: &Path, args: &[&str]) -> Output {
        self.cmd(bin).args(args).output().unwrap()
    }
    /// The Go home's node state, for a second home that serves the same node.
    fn copy_node_to(&self, to: &Home) {
        std::fs::create_dir_all(to.pen()).unwrap();
        for f in ["channel", "identity.json", "config.json", "mesh.json"] {
            std::fs::copy(self.pen().join(f), to.pen().join(f)).unwrap();
        }
    }
}

/// A daemon child, reaped by a thread as soon as it ends (so `down` sees it gone); killed on drop unless it ended.
struct Daemon {
    pid: i32,
    exit: std::sync::mpsc::Receiver<Option<i32>>,
    code: Option<Option<i32>>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.code.is_none() {
            // SAFETY: a signal to this test's own child, which the reaper thread has not reported reaped.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            let _ = self.exit.recv_timeout(READY_WAIT);
        }
    }
}

impl Daemon {
    fn start(home: &Home, bin: &Path, args: &[&str]) -> Daemon {
        let mut fds = [0i32; 2];
        // SAFETY: fds holds two descriptors for pipe to fill.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        // close-on-exec on both, so a child another test starts meanwhile inherits neither
        for fd in fds {
            // SAFETY: fd is a descriptor this function owns.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let mut cmd = home.cmd(bin);
        cmd.args(["up", "--foreground"])
            .args(args)
            .env("GOAT2_PEN_READY_FD", "3")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: only async-signal-safe calls between fork and exec: the write end becomes fd 3 (dup2 clears
        // close-on-exec there); the originals close at exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(w, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child: Child = cmd.spawn().unwrap();
        // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
        unsafe { libc::close(w) };
        let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(ready).read_line(&mut s);
            let _ = tx.send(s);
        });
        let pid = i32::try_from(child.id()).unwrap();
        let (etx, exit) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = etx.send(child.wait().ok().and_then(|s| s.code()));
        });
        let d = Daemon {
            pid,
            exit,
            code: None,
        };
        let got = rx
            .recv_timeout(READY_WAIT)
            .expect("the daemon reported ready in time");
        assert_eq!(got, "ready\n", "{}", bin.display());
        d
    }

    fn wait(&mut self) -> Option<i32> {
        let code = self
            .exit
            .recv_timeout(READY_WAIT)
            .expect("the daemon ended in time");
        self.code = Some(code);
        code
    }
}

/// Request lines on one connection; one complete answer line each.
fn ask(sock: &Path, lines: &[&[u8]]) -> Vec<Vec<u8>> {
    let out = ask_until_closed(sock, lines);
    for (l, a) in lines.iter().zip(&out) {
        assert!(
            a.ends_with(b"\n"),
            "no complete answer to {}",
            String::from_utf8_lossy(l)
        );
    }
    out
}

/// As [`ask`], but a daemon that closes (Go after a `status`, whatever `continue` says) answers the rest empty.
fn ask_until_closed(sock: &Path, lines: &[&[u8]]) -> Vec<Vec<u8>> {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    lines
        .iter()
        .map(|l| {
            let mut out = Vec::new();
            if s.write_all(l).is_ok() {
                let _ = r.read_until(b'\n', &mut out);
            }
            out
        })
        .collect()
}

/// Replaces the digits after each `"<key>":` with 0.
fn mask(b: &[u8], key: &str) -> Vec<u8> {
    let pat = format!("\"{key}\":");
    let (mut out, mut rest) = (Vec::new(), b);
    while let Some(i) = rest.windows(pat.len()).position(|w| w == pat.as_bytes()) {
        out.extend_from_slice(&rest[..i + pat.len()]);
        rest = &rest[i + pat.len()..];
        let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        out.push(b'0');
        rest = &rest[n..];
    }
    out.extend_from_slice(rest);
    out
}

/// Removes the Rust-only `"impl":"rust",` that must come first.
fn strip_impl(b: &[u8]) -> Vec<u8> {
    let p = b"{\"impl\":\"rust\",";
    assert!(b.starts_with(p), "{}", String::from_utf8_lossy(b));
    [b"{".as_slice(), &b[p.len()..]].concat()
}

/// Removes `,"features":[...]` (D9: Rust advertises only what it serves; [`features_of`] compares the lists).
fn strip_features(b: &[u8]) -> Vec<u8> {
    let p = b",\"features\":[";
    let Some(i) = b.windows(p.len()).position(|w| w == p) else {
        return b.to_vec();
    };
    let end = i + b[i..].iter().position(|&c| c == b']').unwrap() + 1;
    [&b[..i], &b[end..]].concat()
}

/// The `features` of a status line.
fn features_of(b: &[u8]) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(b).unwrap();
    v["features"]
        .as_array()
        .map(|a| a.iter().map(|f| f.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

/// A `watch.snapshot` frame with its `gen` masked. The generation counts the node's publications since its start,
/// and the Rust node's lanes publish their first state (direct listener, LAN advice, relays) separately where Go folds
/// some together; it only orders frames, so it must be a positive count, not equal.
fn mask_gen(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b).into_owned();
    let at = s.find("\"gen\":").expect("a gen") + "\"gen\":".len();
    let digits = s[at..].bytes().take_while(u8::is_ascii_digit).count();
    assert!(
        s[at..at + digits].parse::<u64>().is_ok_and(|g| g > 0),
        "{s}"
    );
    format!("{}<gen>{}", &s[..at], &s[at + digits..])
}

struct Transcript {
    status: Vec<u8>,
    status_verified: Vec<u8>,
    ls: Vec<u8>,
    watch: Vec<u8>,
    snapshot: Vec<u8>,
    unknown: Vec<u8>,
    bad: Vec<u8>,
    ls_json: Output,
    ls_text: Output,
}

fn transcript(home: &Home, cli: &Path, verified: bool) -> Transcript {
    let one = |l: &[u8]| ask(&home.sock(), &[l]).remove(0);
    let unknown = if verified {
        ask(
            &home.sock(),
            &[
                b"{\"op\":\"status\",\"continue\":true}\n",
                b"{\"op\":\"dashboard-x\"}\n",
            ],
        )
        .remove(1)
    } else {
        one(b"{\"op\":\"dashboard-x\"}\n")
    };
    Transcript {
        status: mask(&one(b"{\"op\":\"status\"}\n"), "pid"),
        // Go closes after any status, so only its transcript may come back short
        status_verified: mask(
            &(if verified { ask } else { ask_until_closed })(
                &home.sock(),
                &[
                    b"{\"op\":\"status\",\"continue\":true}\n",
                    b"{\"op\":\"status\"}\n",
                ],
            )
            .remove(1),
            "pid",
        ),
        ls: one(b"{\"op\":\"ls\"}\n"),
        watch: mask(&one(b"{\"op\":\"watch\"}\n"), "at"),
        snapshot: one(b"{\"op\":\"watch.snapshot\"}\n"),
        unknown,
        bad: one(b"{\"op\":\n"),
        ls_json: home.cli(cli, &["ls", "--json"]),
        ls_text: home.cli(cli, &["ls"]),
    }
}

fn same(a: &Output, b: &Output, what: &str) {
    assert_eq!(
        (
            a.status.code(),
            String::from_utf8_lossy(&a.stdout),
            String::from_utf8_lossy(&a.stderr)
        ),
        (
            b.status.code(),
            String::from_utf8_lossy(&b.stdout),
            String::from_utf8_lossy(&b.stderr)
        ),
        "{what}"
    );
}

#[test]
fn t3_go_and_rust_serve_the_same_home_alike() {
    let args = ["--name", "t3node", "--relay", "https://relay.example"];
    let (a, b) = (Home::with_keys(), Home::with_keys());
    // the node: founded by Go with an owner record, then Go's hostkeys record (host key and login user)
    if !recorded_seed(&a, "control") {
        let mut seed = Daemon::start(&a, go(), &[&args[..], &["--owner", "T3 Owner"]].concat());
        let deadline = std::time::Instant::now() + READY_WAIT;
        while !String::from_utf8_lossy(&ask(&a.sock(), &[b"{\"op\":\"ls\"}\n"])[0])
            .contains("\"hostKeys\"")
        {
            // discipline-allow: test-wall-clock bound of this poll for Go's own hostkeys record, after ready
            assert!(
                std::time::Instant::now() < deadline,
                "Go published no hostkeys record"
            );
            // discipline-allow: test-fixed-sleep bounded poll of a condition after ready, never a sleep then read
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(a.cli(go(), &["down"]).status.code(), Some(0));
        assert_eq!(seed.wait(), Some(0));
    }
    let home = node_files(&a);
    let all_home = all_home_files(&a);
    let mut godaemon = Daemon::start(&a, go(), &args);
    let g = transcript(&a, go(), false);
    assert!(String::from_utf8_lossy(&g.status).contains("\"owner\":{\"ownerName\":\"T3 Owner\""));
    assert!(String::from_utf8_lossy(&g.ls).contains("\"user\":\"t3user\""));
    // the Rust CLI drives no Go daemon
    let refused = a.cli(rust(), &["ls"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("is Go goat2-pen"));
    let go_down = a.cli(go(), &["down"]);
    assert_eq!(godaemon.wait(), Some(0));
    let identity_json = a.cli(go(), &["identity", "--json"]);
    let identity = a.cli(go(), &["identity"]);
    let offline_json = a.cli(go(), &["ls", "--json"]);
    let offline_text = a.cli(go(), &["ls"]);
    let offline_down = a.cli(go(), &["down"]);
    record_case(
        "control",
        serde_json::json!({
            "home": home,
            "all_home": all_home,
            "status": String::from_utf8(g.status.clone()).unwrap(),
            "status_verified": String::from_utf8(g.status_verified.clone()).unwrap(),
            "ls": String::from_utf8(g.ls.clone()).unwrap(),
            "watch": String::from_utf8(g.watch.clone()).unwrap(),
            "snapshot": mask_gen(&g.snapshot),
            "unknown": String::from_utf8(g.unknown.clone()).unwrap(),
            "bad": String::from_utf8(g.bad.clone()).unwrap(),
            "ls_json": output_value(&g.ls_json),
            "ls_text": output_value(&g.ls_text),
            "down": output_value(&go_down),
            "identity_json": output_value(&identity_json),
            "identity": output_value(&identity),
            "offline_json": output_value(&offline_json),
            "offline_text": output_value(&offline_text),
            "offline_down": output_value(&offline_down),
        }),
    );
    a.copy_node_to(&b);
    let mut rdaemon = Daemon::start(&b, rust(), &args);
    let r = transcript(&b, rust(), true);
    let rust_down = b.cli(rust(), &["down"]);
    assert_eq!(rdaemon.wait(), Some(0));

    assert_eq!(
        String::from_utf8_lossy(&strip_features(&strip_impl(&r.status))),
        String::from_utf8_lossy(&strip_features(&g.status))
    );
    // D9: every feature Rust advertises is one Go advertises, in Go's order (the lanes installed by `up` serve them)
    let (rf, gf) = (features_of(&r.status), features_of(&g.status));
    assert!(!rf.is_empty());
    let mut at = gf.iter();
    assert!(
        rf.iter().all(|f| at.any(|g| g == f)),
        "rust {rf:?} is not an ordered part of go {gf:?}"
    );
    assert_eq!(
        r.status_verified, r.status,
        "a verified connection gets the same status"
    );
    assert_eq!(
        String::from_utf8_lossy(&r.ls),
        String::from_utf8_lossy(&g.ls)
    );
    assert_eq!(
        String::from_utf8_lossy(&r.watch),
        String::from_utf8_lossy(&g.watch)
    );
    assert_eq!(mask_gen(&strip_impl(&r.snapshot)), mask_gen(&g.snapshot));
    assert_eq!(r.unknown, g.unknown);
    assert_eq!(r.bad, g.bad);
    same(&g.ls_json, &r.ls_json, "ls --json");
    same(&g.ls_text, &r.ls_text, "ls");
    same(&go_down, &rust_down, "down");
    assert_eq!(rust_down.stdout, b"stopped pen\n");
    assert!(a.pen().join("down").exists() && b.pen().join("down").exists());
    same(
        &identity_json,
        &b.cli(rust(), &["identity", "--json"]),
        "identity --json",
    );
    same(&identity, &b.cli(rust(), &["identity"]), "identity");
    same(
        &offline_json,
        &b.cli(rust(), &["ls", "--json"]),
        "offline ls --json",
    );
    same(&offline_text, &b.cli(rust(), &["ls"]), "offline ls");
    same(
        &offline_down,
        &b.cli(rust(), &["down"]),
        "down with no daemon",
    );
}

#[test]
fn rollback_yield_then_go_on_the_same_home() {
    let (a, b) = (Home::new(), Home::new());
    if !recorded_seed(&a, "rollback") {
        let mut godaemon = Daemon::start(&a, go(), &["--name", "t3node"]);
        assert_eq!(a.cli(go(), &["down"]).status.code(), Some(0));
        assert_eq!(godaemon.wait(), Some(0));
    }
    let home = node_files(&a);
    let all_home = all_home_files(&a);
    a.copy_node_to(&b);
    let mut rdaemon = Daemon::start(&b, rust(), &["--name", "t3node"]);
    let y = b.cli(rust(), &["yield"]);
    assert_eq!(
        y.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&y.stderr)
    );
    assert_eq!(rdaemon.wait(), Some(0));
    assert!(
        !b.pen().join("down").exists(),
        "yield writes no down marker"
    );
    let rust_yielded = all_home_files(&b);
    // Go takes the home back as it is
    let mut back = Daemon::start(&b, go(), &["--name", "t3node"]);
    let st = ask(&b.sock(), &[b"{\"op\":\"status\"}\n"]).remove(0);
    assert!(
        st.starts_with(b"{\"nodeId\":"),
        "{}",
        String::from_utf8_lossy(&st)
    );
    let down = b.cli(go(), &["down"]);
    assert_eq!(down.status.code(), Some(0));
    assert_eq!(back.wait(), Some(0));
    record_case(
        "rollback",
        serde_json::json!({
            "home": home,
            "all_home": all_home,
            "rust_yielded": rust_yielded,
            "go_status": String::from_utf8(mask(&st, "pid")).unwrap(),
            "go_down": output_value(&down),
            "go_after": all_home_files(&b),
        }),
    );
}

#[test]
fn account_state_and_the_uplink_gate_through_the_binary() {
    let a = Home::new();
    if !recorded_seed(&a, "account") {
        let mut godaemon = Daemon::start(&a, go(), &["--name", "t3node"]);
        assert_eq!(a.cli(go(), &["down"]).status.code(), Some(0));
        assert_eq!(godaemon.wait(), Some(0));
    }
    let home = node_files(&a);
    let all_home = all_home_files(&a);
    let mut go_cases = Vec::new();
    // a home holding account state (here an entitlement token) starts in both implementations, with and without
    // --require-pq, and both serve the same answers on copies of it (the D7a start refusal is lifted now that the
    // account lane honours that state)
    std::fs::write(a.pen().join("entitlement.token"), b"x").unwrap();
    for extra in [&[][..], &["--require-pq"][..]] {
        let mut args = vec!["--name", "t3node"];
        args.extend_from_slice(extra);
        let mut seen = Vec::new();
        for bin in [go(), rust()] {
            let c = Home::new();
            a.copy_node_to(&c);
            std::fs::copy(
                a.pen().join("entitlement.token"),
                c.pen().join("entitlement.token"),
            )
            .unwrap();
            let mut d = Daemon::start(&c, bin, &args);
            let ls = ask(&c.sock(), &[b"{\"op\":\"ls\"}\n"]).remove(0);
            let ls_json = c.cli(bin, &["ls", "--json"]);
            assert_eq!(c.cli(bin, &["down"]).status.code(), Some(0));
            assert_eq!(d.wait(), Some(0), "{}", bin.display());
            assert!(
                c.pen().join("entitlement.token").exists(),
                "{}: the token is kept",
                bin.display()
            );
            if bin == go() {
                go_cases.push(serde_json::json!({
                    "require_pq": !extra.is_empty(),
                    "ls": String::from_utf8(ls.clone()).unwrap(),
                    "ls_json": output_value(&ls_json),
                    "entitlement": std::fs::read_to_string(c.pen().join("entitlement.token")).unwrap(),
                }));
            }
            seen.push((String::from_utf8_lossy(&ls).into_owned(), ls_json));
        }
        assert_eq!(seen[0].0, seen[1].0, "ls with {extra:?}");
        same(&seen[0].1, &seen[1].1, "ls --json");
    }
    // a start that needs relay uplinks runs them (lane P2-C is installed): a relay nobody serves is "connecting" in
    // both implementations' status, never refused and never "up"
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    let args = [
        "--name",
        "t3node",
        "--relay",
        url.as_str(),
        "--zero-relay-anonymous=false",
    ];
    let mut go_uplink = serde_json::Value::Null;
    for bin in [go(), rust()] {
        let c = Home::new();
        let mut d = Daemon::start(&c, bin, &args);
        let st: serde_json::Value =
            serde_json::from_slice(&ask(&c.sock(), &[b"{\"op\":\"status\"}\n"])[0]).unwrap();
        assert_eq!(st["relays"][0]["url"], url.as_str(), "{}", bin.display());
        assert_eq!(st["relays"][0]["uplink"], "connecting", "{}", bin.display());
        if bin == go() {
            go_uplink = serde_json::json!({"url": "<RELAY>", "uplink": st["relays"][0]["uplink"]});
        }
        assert_eq!(c.cli(bin, &["down"]).status.code(), Some(0));
        assert_eq!(d.wait(), Some(0));
    }
    record_case(
        "account",
        serde_json::json!({"home": home, "all_home": all_home, "cases": go_cases, "uplink": go_uplink}),
    );
}
