//! In-process tests of `login`: the verb's core over writers and stdin, against the Go login service (`logintest`, a
//! child on loopback, awaited ready before any deadline, killed and reaped on drop), a scripted login service that
//! denies, and fake daemons on the control socket of a scratch home. No production service is reached.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
#[cfg(unix)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_node::account::client::{Client, Ctx};
use goat2_pen_node::account::{AccountDialer, DialCtx};
use goat2_pen_node::membership::{MeshLink, SessionError};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::close_code;
use goat2_pen_store::ChannelTag;
use goat2_pen_store::mesh_file::MeshFile;

use super::*;

const SUB: &str = "p2g-cli";
const EMAIL: &str = "cli@example.test";

/// A Go program built once per test process into one fixed folder under this target (never a mktemp build dir, never a
/// name per process): parallel test processes build one at a time under an exclusive lock, into a staging name renamed
/// over the binary.
fn go_build(pkg: &'static str, name: &'static str) -> PathBuf {
    static BUILT: OnceLock<Mutex<Vec<(&'static str, PathBuf)>>> = OnceLock::new();
    let built = BUILT.get_or_init(|| Mutex::new(Vec::new()));
    let mut built = built.lock().unwrap();
    if let Some((_, p)) = built.iter().find(|(n, _)| *n == name) {
        return p.clone();
    }
    // target/debug/deps/<test> -> target/tmp, the folder CARGO_TARGET_TMPDIR names for integration tests
    let exe = std::env::current_exe().unwrap();
    let dir = exe.ancestors().nth(3).unwrap().join("tmp/p2g-cli-oracles");
    std::fs::create_dir_all(&dir).unwrap();
    let lock = std::fs::File::create(dir.join("build.lock")).unwrap();
    lock.lock().unwrap(); // released when `lock` closes
    let out = dir.join(name);
    let staging = dir.join(format!(".{name}.building"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cmd = Command::new("go");
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.env("GOTOOLCHAIN", "local");
    let status = cmd
        .current_dir(root.join("pen"))
        .args(["build", "-o"])
        .arg(&staging)
        .arg(pkg)
        .status()
        .expect("go is required for the login oracle");
    assert!(status.success(), "building {pkg} failed");
    std::fs::rename(&staging, &out).unwrap();
    drop(lock);
    built.push((name, out.clone()));
    out
}

/// The Go login service, auto-approving every sign-in as `SUB`.
struct LoginTest {
    child: Child,
    url: String,
    _home: tempfile::TempDir,
}

impl LoginTest {
    fn start() -> Self {
        let bin = go_build("./internal/logintest/cmd/logintest", "logintest");
        let home = tempfile::Builder::new()
            .prefix("p2g-lt-")
            .tempdir()
            .unwrap();
        let mut cmd = Command::new(bin);
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        cmd.env_clear().env("HOME", home.path());
        // Go's Windows runtime cannot load Winsock without SystemRoot ("socket: The requested service provider could
        // not be loaded or initialized"), so the cleared environment keeps it.
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        let child = cmd
            .args(["--listen", "127.0.0.1:0", "--approve"])
            .arg(format!("{SUB},{EMAIL}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // The guard first: a failed readiness wait below still kills and reaps the child.
        let mut svc = LoginTest {
            child,
            url: String::new(),
            _home: home,
        };
        let stdout = svc.child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        // ready first: no deadline below runs before the service listens
        let line = rx
            .recv_timeout(Duration::from_secs(120))
            .expect("logintest became ready");
        svc.url = line.trim().strip_prefix("url ").unwrap().to_owned();
        svc
    }
}

impl Drop for LoginTest {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// /tmp on Unix (a control socket's path must stay short); the system's temporary folder elsewhere.
fn scratch_root() -> std::path::PathBuf {
    if cfg!(unix) {
        "/tmp".into()
    } else {
        std::env::temp_dir()
    }
}

fn scratch() -> (tempfile::TempDir, Home) {
    // No login test may reach the production service (a flag default or an unset GOAT2_PEN_LOGIN falls back to it).
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let dir = tempfile::Builder::new()
        .prefix("p2g-cli-")
        .tempdir_in(scratch_root())
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    (dir, home)
}

fn parsed(args: &[&str]) -> Flags {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let mut f = flags(Channel::Release);
    let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    f.parse(&args).unwrap();
    f
}

/// A login whose start drives the fake daemon of its test through the real `up` path. No test may start a real node (this
/// process is the test binary, and its home is no reason for an OS service), so a start with nothing on the socket panics.
fn setup(dialer: Arc<dyn AccountDialer>) -> Setup<'static> {
    Setup {
        channel: Channel::Release,
        pq: PqMode::Prefer,
        ctx: Ctx::background(),
        cancel: Cancel::new(),
        dialer,
        timing: Timing {
            retry: Duration::from_millis(50),
            patience: Duration::from_secs(2),
            member_sync_wait: Duration::from_secs(2),
        },
        settings: Box::new(|_, no_service| up::Start {
            no_service,
            zero_relay: true,
            ..up::Start::default()
        }),
        may_start: Box::new(|_, _| Ok(())),
        start: Box::new(|home, s, err| {
            let answers = super::super::common::dial_answer(home);
            assert!(
                !matches!(answers, super::super::common::DialAnswer::None),
                "a login test would start a real node"
            );
            up::start(home, s, &mut io::sink(), err)
        }),
    }
}

struct Ran {
    code: i32,
    out: String,
    err: String,
}

async fn login(s: &Setup<'_>, home: &Home, args: &[&str], input: &str) -> Ran {
    let f = parsed(args);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let h = home.clone();
    let code = run_with(
        s,
        &f,
        &mut input.as_bytes(),
        &mut out,
        &mut err,
        move || Ok(h),
    )
    .await;
    Ran {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

/// A dialer that finds every member offline; with `end`, it ends the login (Go's Ctrl-C) on its second account dial,
/// so a retry has happened first.
#[derive(Default)]
struct Offline {
    dials: std::sync::atomic::AtomicUsize,
    end: Option<Cancel>,
}

impl AccountDialer for Offline {
    fn open_account<'a>(
        &'a self,
        _dc: DialCtx,
        _id: &'a Arc<PenIdentity>,
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _name: &'a str,
        _cancel: &'a Cancel,
    ) -> Pin<Box<dyn Future<Output = Result<MeshLink, SessionError>> + Send + 'a>> {
        if self.dials.fetch_add(1, Ordering::SeqCst) >= 1
            && let Some(end) = &self.end
        {
            end.cancel();
        }
        Box::pin(async { Err(SessionError::closed(close_code::OFFLINE)) })
    }

    fn open_mesh<'a>(
        &'a self,
        _dc: DialCtx,
        _id: &'a Arc<PenIdentity>,
        _d: &'a [String],
        _r: &'a [String],
        _e: Option<&'a str>,
        _n: &'a str,
        _noise: [u8; 32],
        _cancel: &'a Cancel,
    ) -> Pin<Box<dyn Future<Output = Result<(MeshLink, String), (SessionError, String)>> + Send + 'a>>
    {
        Box::pin(async { Err((SessionError::closed(close_code::OFFLINE), String::new())) })
    }
}

/// A fake daemon on the home's control socket: each connection gets the implementation check (answered as a Rust
/// daemon when `rust`, else as Go), then one request, recorded and answered by `answer`.
#[cfg(unix)]
struct FakeDaemon {
    stop: Arc<AtomicBool>,
    reqs: Arc<Mutex<Vec<Value>>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl FakeDaemon {
    fn start(home: &Home, rust: bool, answer: impl Fn(&Value) -> String + Send + 'static) -> Self {
        let l = UnixListener::bind(home.path("control.sock")).unwrap();
        l.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let reqs = Arc::new(Mutex::new(Vec::new()));
        let (st, rq) = (Arc::clone(&stop), Arc::clone(&reqs));
        let worker = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                let Ok((mut s, _)) = l.accept() else {
                    // discipline-allow: test-fixed-sleep poll interval of a non-blocking accept, never a sleep then read
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                s.set_nonblocking(false).unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                assert_eq!(line, "{\"op\":\"status\",\"continue\":true}\n");
                if rust {
                    s.write_all(b"{\"impl\":\"rust\",\"pid\":1}\n").unwrap();
                } else {
                    s.write_all(b"{\"version\":\"go\"}\n").unwrap();
                }
                line.clear();
                let _ = r.read_line(&mut line);
                if line.is_empty() {
                    rq.lock().unwrap().push(Value::Null);
                    continue;
                }
                let v: Value = serde_json::from_str(&line).unwrap();
                let a = answer(&v);
                rq.lock().unwrap().push(v);
                let _ = writeln!(s, "{a}");
            }
        });
        FakeDaemon {
            stop,
            reqs,
            worker: Some(worker),
        }
    }

    /// The op of every connection, "" for one that ended after the implementation check.
    fn connections(&self) -> Vec<String> {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .map(|v| str_of(v, "op").to_owned())
            .collect()
    }

    /// The ops it was asked, without the connections that only checked the implementation.
    fn ops(&self) -> Vec<String> {
        let mut ops = self.connections();
        ops.retain(|op| !op.is_empty());
        ops
    }

    /// [`FakeDaemon::connections`] once at least `n` connections were recorded (bounded): a connection the client closed after
    /// the check line is recorded only when the fake reads its end, which can come after the client returned.
    fn connections_after(&self, n: usize) -> Vec<String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while self.reqs.lock().unwrap().len() < n && std::time::Instant::now() < deadline {
            // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
            std::thread::sleep(Duration::from_millis(5));
        }
        self.connections()
    }
}

#[cfg(unix)]
impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn sign_in_lines(out: &str, svc_url: &str) -> Vec<String> {
    let lines: Vec<String> = out.lines().map(str::to_owned).collect();
    assert!(
        lines[0].starts_with(&format!(
            "To sign in, open {svc_url}/device and type the code "
        )),
        "{out}"
    );
    assert!(
        lines[1].starts_with("  this machine: node-t, fingerprint "),
        "{out}"
    );
    assert_eq!(lines[2], "  waiting for the sign-in...");
    assert_eq!(lines[3], format!("signed in as {EMAIL}"));
    lines
}

#[test]
fn texts_as_go() {
    let want = Binding {
        login_url: "http://l".into(),
        kid: "k2".into(),
        key: "p".into(),
        sub: "s".into(),
        ..Binding::default()
    };
    assert_eq!(
        bind_again_question("m1", None, &want, "a@b"),
        "Mesh m1 is not bound to a Google account. Bind it to a@b again?"
    );
    let older = Binding {
        kid: "k1".into(),
        ..want.clone()
    };
    assert_eq!(
        bind_again_question("m1", Some(&older), &want, "a@b"),
        "Mesh m1 is bound to an older login key (k1). Bind it to the service's current key k2?"
    );
    let other = Binding {
        sub: "o\u{1b}".into(),
        ..want.clone()
    };
    assert_eq!(
        bind_again_question("m1", Some(&other), &want, "a@b"),
        "Mesh m1 is bound to another Google account (sub o). Bind it to a@b instead?"
    );
    assert_eq!(
        other_account_warning("m1", "o"),
        "warning: mesh m1 is bound to another Google account (sub o); binding replaces it"
    );
    assert_eq!(
        no_members("m1", "lists no machines (every one logged out)"),
        "mesh m1 lists no machines (every one logged out). Run goat2-pen login on one of its machines to list it again and retry here, or email GOAT support from the account's address (contact: https://trygoat.ai/privacy-policy/#operator) and ask for the account's fleet registration (mesh m1) to be reset rather than the account deleted; after the reset, run goat2-pen login here to bind this machine's mesh"
    );
    let mut tok = Token::default();
    tok.account.email = "a@b".into();
    tok.account.sub = "s".into();
    tok.mesh = Some(goat2_pen_node::account::client::OfferedMesh {
        mesh_id: "m2".into(),
        members: None,
    });
    let bound = record::Account {
        sub: "x".into(),
        ..record::Account::default()
    };
    assert_eq!(
        multi_member_refusal("m1", 3, Some(&bound), &tok),
        "this machine is in mesh m1 with 3 members, and a@b is registered with mesh m2 (an account holds one mesh); to join that mesh, goat2-pen leave first. Mesh m1 is bound to another account"
    );
    assert_eq!(
        multi_member_refusal("m1", 3, None, &tok),
        "this machine is in mesh m1 with 3 members, and a@b is registered with mesh m2 (an account holds one mesh); to join that mesh, goat2-pen leave first. To keep this mesh instead, email GOAT support from the account's address (contact: https://trygoat.ai/privacy-policy/#operator) and ask for the account's fleet registration (mesh m2) to be reset rather than the account deleted; after the reset, run goat2-pen login again here to bind this mesh"
    );
    let ws = serde_json::json!([{"url": "https://a"}, {"url": "https://t", "source": "tailscale"}]);
    assert!(up::same_relays(&ws, &["https://a".into()]));
    assert!(!up::same_relays(&ws, &["https://b".into()]));
    let mut confirm_out = Vec::new();
    assert!(confirm(&mut confirm_out, &mut &b" Yes\n"[..], false, "Q?"));
    assert!(!confirm(&mut confirm_out, &mut &b"no\n"[..], false, "Q?"));
    assert!(confirm(&mut confirm_out, &mut &b""[..], true, "Q?"));
    assert_eq!(
        String::from_utf8(confirm_out).unwrap(),
        "Q? [y/N] Q? [y/N] Q? [y/N] yes (--yes)\n"
    );
}

#[tokio::test]
async fn flag_refusals_change_nothing() {
    let s = setup(Arc::new(Offline::default()));
    let (_d, home) = scratch();
    let r = login(&s, &home, &["--owner", ""], "").await;
    assert_eq!(r.code, 1);
    assert_eq!(
        r.err,
        "pen: invalid --owner \"\": must be 1 to 64 characters, non-empty, and contain no control characters\n"
    );
    let r = login(&s, &home, &["--login-url", ""], "").await;
    assert_eq!(
        (r.code, r.err.as_str()),
        (
            1,
            "No login service URL is set; pass --login-url <https://...>\n"
        )
    );
    assert!(
        !home.path("identity.json").exists(),
        "refused before the identity"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn found_without_a_daemon_founds_the_mesh_then_a_failed_start_ends_the_login() {
    let svc = LoginTest::start();
    let mut s = setup(Arc::new(Offline::default()));
    let starts = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&starts);
    s.start = Box::new(move |home, start, err| {
        // the mesh is founded before the start, so the daemon finds it
        let founded = MeshFile::load(home).unwrap().is_some();
        seen.lock().unwrap().push((founded, start.no_service));
        let _ = writeln!(err, "pen: could not start the daemon");
        1
    });
    let (_d, home) = scratch();
    let r = login(
        &s,
        &home,
        &[
            "--login-url",
            &svc.url,
            "--name",
            "node-t",
            "--yes",
            "--no-service",
        ],
        "",
    )
    .await;
    assert_eq!(r.code, 1, "{} {}", r.out, r.err);
    let lines = sign_in_lines(&r.out, &svc.url);
    assert_eq!(
        lines[4],
        format!(
            "No mesh is registered for {EMAIL}. Found a mesh with this machine and bind it to {EMAIL}? [y/N] yes (--yes)"
        )
    );
    assert_eq!(lines.len(), 5);
    assert_eq!(
        r.err,
        "pen: could not start the daemon\npen: goat2-pen up failed\n"
    );
    assert_eq!(
        *starts.lock().unwrap(),
        [(true, true)],
        "one start, with --no-service"
    );
    let m = MeshFile::load(&home)
        .unwrap()
        .expect("the mesh was founded");
    assert_eq!(m.set.compute_view().members.len(), 1);
    assert!(m.set.compute_view().account.is_none());
    assert!(!home.path(LOGIN_FILE).exists());
    assert_eq!(home.load_config().unwrap().name, "node-t");
}

#[cfg(unix)] // a Unix-socket fake daemon
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn found_and_bind_through_a_rust_daemon_registers_and_saves_login_json() {
    let svc = LoginTest::start();
    let s = setup(Arc::new(Offline::default()));
    let (_d, home) = scratch();
    let h = home.clone();
    let fake = FakeDaemon::start(&home, true, move |v| match str_of(v, "op") {
        "status" => r#"{"name":"node-t","uplink":"","relays":[]}"#.into(),
        "login-bind" => {
            let mesh = MeshFile::load(&h).unwrap().unwrap().set.mesh_id;
            format!(r#"{{"status":{{"meshId":"{mesh}"}}}}"#)
        }
        "entitlement.set" => "{}".into(),
        op => format!(r#"{{"error":"unknown op \"{op}\""}}"#),
    });
    std::fs::write(home.path("down"), b"").unwrap();
    let r = login(
        &s,
        &home,
        &["--login-url", &svc.url, "--name", "node-t", "--yes"],
        "",
    )
    .await;
    assert_eq!(r.code, 0, "{} {}", r.out, r.err);
    assert!(r.err.is_empty(), "{}", r.err);
    let mesh = MeshFile::load(&home).unwrap().unwrap().set.mesh_id;
    let lines = sign_in_lines(&r.out, &svc.url);
    assert_eq!(
        lines[5],
        format!("mesh {mesh} is bound to {EMAIL}; other machines join it with goat2-pen login")
    );
    let ops = fake.ops();
    assert_eq!(&ops[..2], ["status", "login-bind"], "{ops:?}");
    assert!(
        !home.path("down").exists(),
        "a running daemon's start ends goat2-pen down"
    );
    let bind = fake
        .reqs
        .lock()
        .unwrap()
        .iter()
        .find(|v| v["op"] == "login-bind")
        .unwrap()
        .clone();
    assert_eq!(bind["account"]["loginUrl"], svc.url.as_str());
    assert_eq!(bind["account"]["sub"], SUB);
    assert!(bind["account"].get("accountId").is_none());
    let saved: Value =
        serde_json::from_slice(&std::fs::read(home.path(LOGIN_FILE)).unwrap()).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({"loginUrl": svc.url, "sub": SUB, "email": EMAIL, "meshId": mesh})
    );
    assert_eq!(
        std::fs::read_to_string(home.path(LOGIN_FILE)).unwrap(),
        format!(
            "{{\n  \"loginUrl\": \"{}\",\n  \"sub\": \"{SUB}\",\n  \"email\": \"{EMAIL}\",\n  \"meshId\": \"{mesh}\"\n}}\n",
            svc.url
        )
    );
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(home.path(LOGIN_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    // The registry now offers this mesh with this node.
    let probe = PenIdentity::from_seeds([9; 32], [109; 32]).unwrap();
    let c = Client::new(&svc.url);
    let ctx = Ctx::background().with_timeout(Duration::from_secs(30));
    let st = c.start(&ctx, Some(&probe), "probe").await.unwrap();
    let tok = c.wait(&ctx, &probe, &st).await.unwrap();
    assert_eq!(tok.mesh.unwrap().mesh_id, mesh);
}

/// The `goat2-pen up` pass honours the channel's DEFAULT_RELAYS as Go's RunUp does (cli/login.go:37-45, cli/up.go:42-45,
/// 113, 168, cli/startconfig.go:42-46): with it, a config with no relay gets this build's relays and the running daemon
/// is told to reconnect (status, reconnect, login-bind); without it, or when every relay was removed on purpose, the
/// config keeps no relay and nothing reconnects (status, login-bind). The variable's read is tested on the binary
/// (tests/p2g_login_diff.rs).
#[cfg(unix)] // a Unix-socket fake daemon
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_up_pass_honours_default_relays() {
    for (default_relays, relays_off, want_ops, want_relays) in [
        (false, false, &["status", "login-bind"][..], Vec::new()),
        (
            true,
            false,
            &["status", "reconnect", "login-bind"][..],
            goat2_pen_proto::wire::compiled_relays(ChannelTag::Release),
        ),
        (true, true, &["status", "login-bind"][..], Vec::new()),
    ] {
        // A fresh service per case: the account's mesh founded by one case would make the next one join it.
        let svc = LoginTest::start();
        let mut s = setup(Arc::new(Offline::default()));
        s.settings = Box::new(move |_, no_service| up::Start {
            no_service,
            default_relays,
            zero_relay: true,
            ..up::Start::default()
        });
        let (_d, home) = scratch();
        if relays_off {
            let mut c = home.load_config().unwrap_or_default();
            c.relays_off = true;
            home.save_config(&c).unwrap();
        }
        let h = home.clone();
        let fake = FakeDaemon::start(&home, true, move |v| match str_of(v, "op") {
            "status" => r#"{"name":"node-t","uplink":"","relays":[]}"#.into(),
            "reconnect" => "{}".into(),
            "login-bind" => {
                let mesh = MeshFile::load(&h).unwrap().unwrap().set.mesh_id;
                format!(r#"{{"status":{{"meshId":"{mesh}"}}}}"#)
            }
            "entitlement.set" => "{}".into(),
            op => format!(r#"{{"error":"unknown op \"{op}\""}}"#),
        });
        let r = login(
            &s,
            &home,
            &["--login-url", &svc.url, "--name", "node-t", "--yes"],
            "",
        )
        .await;
        let case = format!("default_relays={default_relays} relays_off={relays_off}");
        assert_eq!(r.code, 0, "{case}: {} {}", r.out, r.err);
        let ops = fake.ops();
        assert_eq!(&ops[..want_ops.len()], want_ops, "{case}: {ops:?}");
        assert!(!want_relays.is_empty() || !default_relays || relays_off);
        let cfg = home.load_config().unwrap();
        assert_eq!(cfg.relay_list(), want_relays, "{case}");
        assert_eq!(cfg.relays_off, relays_off, "{case}");
    }
}

#[cfg(unix)] // a Unix-socket fake daemon
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_go_daemon_is_refused_before_it_gets_a_request() {
    let svc = LoginTest::start();
    let s = setup(Arc::new(Offline::default()));
    let (_d, home) = scratch();
    let fake = FakeDaemon::start(&home, false, |_| "{}".into());
    let r = login(
        &s,
        &home,
        &["--login-url", &svc.url, "--name", "node-t", "--yes"],
        "",
    )
    .await;
    assert_eq!(r.code, 1);
    let lines: Vec<&str> = r.err.lines().collect();
    assert!(
        lines[0].starts_with("pen: the daemon at ")
            && lines[0].contains("is Go goat2-pen")
            && lines[0].ends_with("goat2-pen-rust drives only a Rust daemon"),
        "{}",
        r.err
    );
    assert_eq!(lines[1], "pen: goat2-pen up failed");
    assert_eq!(
        fake.connections_after(2),
        ["", ""],
        "the Go daemon got nothing after the check lines (this test's look at the socket and the start's)"
    );
}

/// A login service that starts a device flow and denies it.
fn denying_service() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let base = url.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            if r.read_line(&mut first).is_err() {
                continue;
            }
            let mut len = 0;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; len];
            let _ = r.read_exact(&mut body);
            let (status, answer) = if first.contains("/v1/device/start") {
                (
                    "200 OK",
                    format!(
                        r#"{{"deviceCode":"ZGM","userCode":"ABCD-EFGH","verificationUri":"{base}/device","interval":1,"expiresIn":600}}"#
                    ),
                )
            } else {
                ("403 Forbidden", r#"{"status":"denied"}"#.to_owned())
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_denied_sign_in_fails_with_the_services_answer() {
    let url = denying_service();
    let s = setup(Arc::new(Offline::default()));
    let (_d, home) = scratch();
    let r = login(&s, &home, &["--login-url", &url, "--name", "node-t"], "").await;
    assert_eq!(r.code, 1);
    assert_eq!(
        r.out.lines().next().unwrap(),
        format!("To sign in, open {url}/device and type the code ABCD-EFGH")
    );
    assert_eq!(r.err, "pen: the sign-in was denied\n");
    assert!(!home.path("mesh.json").exists());
}

/// Registers an identity under `SUB` with mesh `mesh` at `svc` (another machine of the account).
async fn register_other(svc: &LoginTest, seed: u8, mesh: &str) -> PenIdentity {
    let id = PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(100); 32]).unwrap();
    let c = Client::new(&svc.url);
    let ctx = Ctx::background().with_timeout(Duration::from_secs(30));
    let st = c.start(&ctx, Some(&id), "node-a").await.unwrap();
    let tok = c.wait(&ctx, &id, &st).await.unwrap();
    c.register(&ctx, &id, tok.assertion.as_ref().unwrap(), mesh)
        .await
        .unwrap();
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mesh_with_no_machines_listed_explains_the_ways_on() {
    let svc = LoginTest::start();
    let a = register_other(&svc, 3, "mesh-gone").await;
    let ctx = Ctx::background().with_timeout(Duration::from_secs(30));
    Client::new(&svc.url)
        .forget(&ctx, &a, &a.node_id(), SystemTime::now())
        .await
        .unwrap();
    let s = setup(Arc::new(Offline::default()));
    let (_d, home) = scratch();
    let r = login(
        &s,
        &home,
        &["--login-url", &svc.url, "--name", "node-t", "--yes"],
        "",
    )
    .await;
    assert_eq!(r.code, 1);
    let lines = sign_in_lines(&r.out, &svc.url);
    assert_eq!(
        lines[4],
        format!("{EMAIL} is registered with mesh mesh-gone:")
    );
    assert_eq!(
        r.err,
        format!(
            "pen: {}\n",
            no_members("mesh-gone", "lists no machines (every one logged out)")
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offline_mesh_is_retried_until_the_login_is_ended() {
    let svc = LoginTest::start();
    let a = register_other(&svc, 4, "mesh-off").await;
    let end = Cancel::new();
    let dialer = Arc::new(Offline {
        end: Some(end.clone()),
        ..Offline::default()
    });
    let mut s = setup(Arc::clone(&dialer) as Arc<dyn AccountDialer>);
    s.cancel = end;
    let (_d, home) = scratch();
    let r = login(
        &s,
        &home,
        &["--login-url", &svc.url, "--name", "node-t"],
        "y\n",
    )
    .await;
    assert_eq!(r.code, 1, "{} {}", r.out, r.err);
    let lines = sign_in_lines(&r.out, &svc.url);
    assert_eq!(
        lines[4],
        format!("{EMAIL} is registered with mesh mesh-off:")
    );
    assert_eq!(lines[5], format!("  {:<20} {}", "node-a", a.fingerprint()));
    assert_eq!(
        lines[6],
        "Join it as node-t? Every machine in it gets full access to this one, and this one to them. [y/N] no member online yet, retrying every 5 s"
    );
    assert_eq!(r.err, "pen: context canceled\n");
    assert!(
        !home.path("mesh.json").exists(),
        "nothing joined, nothing founded"
    );
}

/// A start that is not allowed ends the login before the sign-in, and before anything of the node is written: a node that
/// left its mesh stays left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_login_whose_daemon_may_not_start_changes_nothing() {
    let mut s = setup(Arc::new(Offline::default()));
    s.may_start = Box::new(|_, no_service| {
        assert!(no_service);
        Err("another service runs this node".into())
    });
    let (_d, home) = scratch();
    home.write_atomic(LEFT_MARKER, b"", 0o600).unwrap();
    // nothing listens there: a sign-in would fail with another text
    let args = [
        "--login-url",
        "http://127.0.0.1:1",
        "--name",
        "node-t",
        "--yes",
        "--no-service",
    ];
    let r = login(&s, &home, &args, "").await;
    assert_eq!(
        (r.code, r.out.as_str(), r.err.as_str()),
        (1, "", "pen: another service runs this node\n")
    );
    assert!(home.has(LEFT_MARKER).unwrap());
    for name in ["identity.json", "config.json", "mesh.json"] {
        assert!(!home.path(name).exists(), "{name} was written");
    }
}

/// The start is asked for again after the sign-in: one that stopped being allowed meanwhile ends the login before the join
/// asks a member for anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_refused_after_the_sign_in_dials_no_member() {
    let svc = LoginTest::start();
    register_other(&svc, 5, "mesh-on").await;
    let dialer = Arc::new(Offline::default());
    let mut s = setup(Arc::clone(&dialer) as Arc<dyn AccountDialer>);
    let asked = std::sync::atomic::AtomicUsize::new(0);
    s.may_start = Box::new(move |_, _| match asked.fetch_add(1, Ordering::SeqCst) {
        0 => Ok(()),
        _ => Err("another service runs this node".into()),
    });
    let (_d, home) = scratch();
    let args = ["--login-url", &svc.url, "--name", "node-t", "--yes"];
    let r = login(&s, &home, &args, "").await;
    assert_eq!(
        (r.code, r.err.as_str()),
        (1, "pen: another service runs this node\n"),
        "{}",
        r.out
    );
    assert_eq!(dialer.dials.load(Ordering::SeqCst), 0);
    assert!(!home.path("mesh.json").exists());
}
