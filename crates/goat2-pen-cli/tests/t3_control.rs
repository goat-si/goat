//! Control and CLI parity against Go pen/ recordings at 2b747c0bf5.
//! Daemons use isolated scratch homes and a readiness pipe, and are killed and reaped on drop.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

const READY_WAIT: Duration = Duration::from_secs(30);
/// A throwaway public host key (the fixture of Go's `hostkeys` record; public, no secret).
const HOST_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDvFVxVXYPWzo/Ew8rzgbupTS+OFWE6v+l5BeRchtf06 t3\n";

fn recording() -> serde_json::Value {
    serde_json::from_str(include_str!("go_recorded/t3_control.json")).unwrap()
}

fn output_value(out: &Output) -> serde_json::Value {
    serde_json::json!({
        "code": out.status.code(),
        "stdout": String::from_utf8(out.stdout.clone()).unwrap(),
        "stderr": String::from_utf8(out.stderr.clone()).unwrap(),
    })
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
                "bytes": std::fs::read_to_string(entry.path()).unwrap(),
            });
            (name, value)
        })
        .collect::<serde_json::Map<String, serde_json::Value>>()
        .into()
}

fn load_node(home: &Home, files: &serde_json::Value) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(home.pen()).unwrap();
    for (name, file) in files.as_object().unwrap() {
        let path = home.pen().join(name);
        std::fs::write(&path, file.as_str().unwrap()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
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
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut reader = BufReader::new(s.try_clone().unwrap());
    let out: Vec<Vec<u8>> = lines
        .iter()
        .map(|line| {
            s.write_all(line).unwrap();
            let mut answer = Vec::new();
            reader.read_until(b'\n', &mut answer).unwrap();
            answer
        })
        .collect();
    for (l, a) in lines.iter().zip(&out) {
        assert!(
            a.ends_with(b"\n"),
            "no complete answer to {}",
            String::from_utf8_lossy(l)
        );
    }
    out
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

fn transcript(home: &Home) -> Transcript {
    let one = |l: &[u8]| ask(&home.sock(), &[l]).remove(0);
    let unknown = ask(
        &home.sock(),
        &[
            b"{\"op\":\"status\",\"continue\":true}\n",
            b"{\"op\":\"dashboard-x\"}\n",
        ],
    )
    .remove(1);
    Transcript {
        status: mask(&one(b"{\"op\":\"status\"}\n"), "pid"),
        status_verified: mask(
            &ask(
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
        ls_json: home.cli(rust(), &["ls", "--json"]),
        ls_text: home.cli(rust(), &["ls"]),
    }
}

fn expected_bytes<'a>(case: &'a serde_json::Value, key: &str) -> &'a [u8] {
    case[key].as_str().unwrap().as_bytes()
}

fn assert_output(out: &Output, expected: &serde_json::Value, what: &str) {
    assert_eq!(&output_value(out), expected, "{what}");
}

#[test]
fn recorded_control_and_cli_answers() {
    let all = recording();
    let expected = &all["control"];
    let home = Home::with_keys();
    load_node(&home, &expected["home"]);
    let args = ["--name", "t3node", "--relay", "https://relay.example"];
    let mut daemon = Daemon::start(&home, rust(), &args);
    let got = transcript(&home);
    assert_eq!(
        strip_features(&strip_impl(&got.status)),
        strip_features(expected_bytes(expected, "status"))
    );
    let (actual_features, recorded_features) = (
        features_of(&got.status),
        features_of(expected_bytes(expected, "status")),
    );
    assert!(!actual_features.is_empty());
    let mut remaining = recorded_features.iter();
    assert!(actual_features.iter().all(|f| remaining.any(|g| g == f)));
    assert_eq!(
        got.status_verified, got.status,
        "a verified connection gets the same status"
    );
    assert_eq!(got.ls, expected_bytes(expected, "ls"));
    assert_eq!(got.watch, expected_bytes(expected, "watch"));
    assert_eq!(
        mask_gen(&strip_impl(&got.snapshot)),
        expected["snapshot"].as_str().unwrap()
    );
    assert_eq!(got.unknown, expected_bytes(expected, "unknown"));
    assert_eq!(got.bad, expected_bytes(expected, "bad"));
    assert_output(&got.ls_json, &expected["ls_json"], "ls --json");
    assert_output(&got.ls_text, &expected["ls_text"], "ls");
    let down = home.cli(rust(), &["down"]);
    assert_output(&down, &expected["down"], "down");
    assert_eq!(down.stdout, b"stopped pen\n");
    assert_eq!(daemon.wait(), Some(0));
    assert!(home.pen().join("down").exists());
    for (args, key) in [
        (&["identity", "--json"][..], "identity_json"),
        (&["identity"][..], "identity"),
        (&["ls", "--json"][..], "offline_json"),
        (&["ls"][..], "offline_text"),
        (&["down"][..], "offline_down"),
    ] {
        assert_output(&home.cli(rust(), args), &expected[key], key);
    }

    // A recorded Go status still exercises the CLI's cross-implementation refusal.
    let listener = UnixListener::bind(home.sock()).unwrap();
    let status = expected_bytes(expected, "status").to_vec();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(line.contains("status"));
        stream.write_all(&status).unwrap();
    });
    let refused = home.cli(rust(), &["ls"]);
    peer.join().unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("is Go goat2-pen"));
}

#[test]
fn yield_then_continue_on_the_same_home() {
    let all = recording();
    let expected = &all["rollback"];
    let home = Home::new();
    load_node(&home, &expected["home"]);
    let mut first = Daemon::start(&home, rust(), &["--name", "t3node"]);
    let y = home.cli(rust(), &["yield"]);
    assert_eq!(
        y.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&y.stderr)
    );
    assert_eq!(first.wait(), Some(0));
    assert!(
        !home.pen().join("down").exists(),
        "yield writes no down marker"
    );
    assert_eq!(
        all_home_files(&home),
        expected["rust_yielded"],
        "home accepted by Go"
    );
    let mut second = Daemon::start(&home, rust(), &["--name", "t3node"]);
    let status = mask(
        &ask(&home.sock(), &[b"{\"op\":\"status\"}\n"]).remove(0),
        "pid",
    );
    assert_eq!(
        strip_features(&strip_impl(&status)),
        strip_features(expected_bytes(expected, "go_status"))
    );
    assert_output(&home.cli(rust(), &["down"]), &expected["go_down"], "down");
    assert_eq!(second.wait(), Some(0));
    assert_eq!(all_home_files(&home), expected["go_after"]);
}

#[test]
fn account_state_and_the_uplink_gate_through_the_binary() {
    let all = recording();
    let expected = &all["account"];
    let cases = expected["cases"].as_array().unwrap();
    let modes: Vec<_> = cases.iter().map(|c| c["require_pq"].as_bool()).collect();
    assert_eq!(modes, [Some(false), Some(true)]);
    for case in cases {
        let home = Home::new();
        load_node(&home, &expected["home"]);
        std::fs::write(home.pen().join("entitlement.token"), b"x").unwrap();
        let mut args = vec!["--name", "t3node"];
        if case["require_pq"].as_bool().unwrap() {
            args.push("--require-pq");
        }
        let mut daemon = Daemon::start(&home, rust(), &args);
        let ls = ask(&home.sock(), &[b"{\"op\":\"ls\"}\n"]).remove(0);
        assert_eq!(ls, expected_bytes(case, "ls"));
        assert_output(
            &home.cli(rust(), &["ls", "--json"]),
            &case["ls_json"],
            "ls --json",
        );
        assert_eq!(home.cli(rust(), &["down"]).status.code(), Some(0));
        assert_eq!(daemon.wait(), Some(0));
        assert_eq!(
            std::fs::read_to_string(home.pen().join("entitlement.token")).unwrap(),
            case["entitlement"].as_str().unwrap()
        );
    }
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
    let home = Home::new();
    let mut daemon = Daemon::start(&home, rust(), &args);
    let status: serde_json::Value =
        serde_json::from_slice(&ask(&home.sock(), &[b"{\"op\":\"status\"}\n"])[0]).unwrap();
    assert_eq!(status["relays"][0]["url"], url);
    assert_eq!(status["relays"][0]["uplink"], expected["uplink"]["uplink"]);
    assert_eq!(home.cli(rust(), &["down"]).status.code(), Some(0));
    assert_eq!(daemon.wait(), Some(0));
}
