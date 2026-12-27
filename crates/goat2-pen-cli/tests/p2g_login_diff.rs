//! Go differential of `login` and `logout` (lane P2-G): Go `goat2-pen` and `goat2-pen-rust` run as children on fresh scratch
//! homes against one Go `logintest` (or a scripted service that denies), and their exit codes, output (ids, codes,
//! fingerprints and times masked) and the files each home ends with are compared. Every child gets a scrubbed
//! environment and a scratch HOME; the login service is awaited ready before any deadline; every child is reaped, and
//! the Go daemons `goat2-pen login` starts are stopped with `goat2-pen down`. The production login service is never
//! reached (every login passes `--login-url`, and `GOAT2_PEN_LOGIN` points at the same service).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use goat2_pen_proto::identity::fingerprint;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::{ChannelTag, Home};
use goat2_pen_testkit::{LoginOptions, LoginService};

const SUB: &str = "p2g-diff";
const EMAIL: &str = "diff@example.test";
const BOUND: Duration = Duration::from_secs(90);

fn build(pkg: &str, name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p2g-login-diff");
    std::fs::create_dir_all(&dir).unwrap();
    // One fixed folder reused by every run; parallel test binaries build one at a time under an exclusive lock, into a
    // staging name renamed over the binary.
    let lock = std::fs::File::create(dir.join("build.lock")).unwrap();
    lock.lock().unwrap(); // released when `lock` closes
    let out = dir.join(name);
    let staging = dir.join(format!(".{name}.building"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cmd = Command::new("go");
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let status = cmd
        .env("GOTOOLCHAIN", "local")
        .current_dir(root.join("pen"))
        .args(["build", "-o"])
        .arg(&staging)
        .arg(pkg)
        .status()
        .expect("go is required");
    assert!(status.success(), "building {pkg} failed");
    std::fs::rename(&staging, &out).unwrap();
    drop(lock);
    out
}

fn go_pen() -> &'static Path {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| build(".", "goat2-pen"))
}

fn logintest_bin() -> &'static Path {
    static B: OnceLock<PathBuf> = OnceLock::new();
    B.get_or_init(|| build("./internal/logintest/cmd/logintest", "logintest"))
}

fn rust_pen() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
}

struct Service {
    child: Option<Child>,
    url: String,
    _home: Option<tempfile::TempDir>,
    _rust: Option<LoginService>,
}

impl Service {
    fn start() -> Self {
        if std::env::var_os("PEN_GO_RECORD").is_none() {
            let service = LoginService::start(LoginOptions::approving(&format!("{SUB},{EMAIL}")));
            return Service {
                url: service.url.clone(),
                child: None,
                _home: None,
                _rust: Some(service),
            };
        }
        let home = scratch("p2g-svc-");
        let mut cmd = Command::new(logintest_bin());
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let child = cmd
            .env_clear()
            .env("HOME", home.path())
            .args(["--listen", "127.0.0.1:0", "--approve"])
            .arg(format!("{SUB},{EMAIL}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // The guard first: a failed readiness wait below still kills and reaps the child.
        let mut svc = Service {
            child: Some(child),
            url: String::new(),
            _home: Some(home),
            _rust: None,
        };
        let out = svc.child.as_mut().unwrap().stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut l = String::new();
            let _ = BufReader::new(out).read_line(&mut l);
            let _ = tx.send(l);
        });
        let line = rx
            .recv_timeout(Duration::from_secs(120))
            .expect("logintest ready");
        svc.url = line.trim().strip_prefix("url ").unwrap().to_owned();
        svc
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn scratch(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap()
}

#[derive(Debug)]
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

fn command(bin: &Path, home: &Path, login_url: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(bin);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.env_clear()
        .env("HOME", home)
        .env("GOAT2_PEN_HOME", home.join("pen"))
        .env("GOAT2_PEN_LOGIN", login_url)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Runs a child to its end, killed and reaped after `BOUND`; with `stop_at`, SIGTERM once stdout shows that text.
fn run(bin: &Path, home: &Path, login_url: &str, args: &[&str], stop_at: Option<&str>) -> Ran {
    run_command(command(bin, home, login_url, args), stop_at)
}

/// [`run`] for a command already built.
fn run_command(mut cmd: Command, stop_at: Option<&str>) -> Ran {
    let mut child = cmd.spawn().unwrap();
    let pid = child.id();
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match so.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    all.extend_from_slice(&buf[..n]);
                    let _ = tx.send(String::from_utf8_lossy(&all).into_owned());
                }
            }
        }
        String::from_utf8_lossy(&all).into_owned()
    });
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = se.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + BOUND;
    let mut termed = false;
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break Some(st);
        }
        if let (Some(t), false) = (stop_at, termed)
            && rx.try_iter().last().is_some_and(|s| s.contains(t))
        {
            // SAFETY: signals the child this test started and has not reaped yet.
            unsafe { libc::kill(i32::try_from(pid).unwrap(), libc::SIGTERM) };
            termed = true;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        // discipline-allow: test-fixed-sleep poll interval of a child's exit and output, bounded by BOUND
        std::thread::sleep(Duration::from_millis(20));
    };
    Ran {
        code: status.and_then(|s| s.code()),
        out: reader.join().unwrap(),
        err: errs.join().unwrap(),
    }
}

fn open(home: &Path) -> Home {
    Home::open_dir_with(ChannelTag::Release, &home.join("pen"), Some(home)).unwrap()
}

/// The home's own values masked: its fingerprint, node id, mesh id and path, the service URL, the device code and the
/// milliseconds after sign-in.
fn mask(s: &str, home: &Path, url: &str) -> String {
    let mut s = s
        .replace(&home.display().to_string(), "<HOME>")
        .replace(url, "<URL>");
    let h = open(home);
    if let Ok(Some(id)) = h.load_identity() {
        s = s
            .replace(&fingerprint(id.noise_pub()), "<FP>")
            .replace(&id.node_id(), "<NODE>");
    }
    if let Ok(Some(m)) = MeshFile::load(&h) {
        s = s.replace(&m.set.mesh_id, "<MESH>");
    }
    let mut out = Vec::new();
    for line in s.lines() {
        let mut l = line.to_owned();
        if let Some(i) = l.find("type the code ") {
            l.truncate(i + "type the code ".len());
            l.push_str("<CODE>");
        }
        if let Some(i) = l.find(" ms after sign-in") {
            let start = l[..i].rfind(' ').map_or(0, |j| j + 1);
            l.replace_range(start..i, "<N>");
        }
        out.push(l);
    }
    out.join("\n")
}

/// The files of a home: name, mode, and for JSON its top-level keys in order (sockets and locks left out).
fn files(home: &Path) -> BTreeMap<String, (u32, Vec<String>)> {
    let mut m = BTreeMap::new();
    for e in std::fs::read_dir(home.join("pen")).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().to_string_lossy().into_owned();
        let md = e.metadata().unwrap();
        if !md.is_file() || name.ends_with(".lock") {
            continue;
        }
        let keys = if name.ends_with(".json") {
            match goat2_pen_proto::strictjson::parse(&std::fs::read(e.path()).unwrap()) {
                Ok(goat2_pen_proto::strictjson::Value::Object(ref o)) => {
                    o.iter().map(|(k, _)| k.clone()).collect()
                }
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        m.insert(name, (md.permissions().mode() & 0o777, keys));
    }
    m
}

/// Go's daemon on a home, stopped (and awaited) with `goat2-pen down` when dropped.
struct GoDaemon<'a>(&'a Path, &'a str);

impl Drop for GoDaemon<'_> {
    fn drop(&mut self) {
        let r = run(go_pen(), self.0, self.1, &["down"], None);
        assert!(r.code.is_some(), "goat2-pen down ended: {r:?}");
    }
}

fn login_args(url: &str) -> Vec<&str> {
    vec![
        "login",
        "--login-url",
        url,
        "--name",
        "node",
        "--yes",
        "--no-service",
    ]
}

/// A login service that starts a device flow and denies it (logintest's command cannot deny).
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

fn report(title: &str, go: &str, rust: &str) {
    eprintln!("=== {title}\n--- Go\n{go}\n--- Rust\n{rust}");
}

/// Preserve the panic's traceback, masking only machine paths and variable memory addresses.
fn panic_trace(raw: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap();
    let raw = raw.replace(&root.display().to_string(), "<REPO>");
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut line = line.to_owned();
        if let Some(src) = line
            .find("/src/")
            .filter(|_| line.contains("/toolchain@") || line.contains("/usr/local/go/"))
        {
            let begin = line.find('/').unwrap();
            line.replace_range(begin..src, "<GOROOT>");
        }
        let bytes = line.as_bytes();
        let mut normalized = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i..].starts_with(b"0x") && (i == 0 || bytes[i - 1] != b'+') {
                let mut end = i + 2;
                while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                    end += 1;
                }
                if end > i + 6 {
                    normalized.push_str("0x<ADDR>");
                    i = end;
                    continue;
                }
            }
            normalized.push(char::from(bytes[i]));
            i += 1;
        }
        if normalized.contains("/home/") || normalized.contains("/tmp/") {
            let tail = normalized
                .rsplit('/')
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("/");
            panic!("unmasked panic source suffix: {tail}");
        }
        out.push(normalized);
    }
    out.join("\n")
}

fn seed_pair(
    name: &str,
    rust_home: &Path,
    go_home: &Path,
    url: &str,
    inputs: &mut BTreeMap<String, String>,
) {
    if std::env::var_os("PEN_GO_RECORD").is_none() {
        return;
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/p2g_login_diff.json");
    let saved = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let identity = saved
        .as_ref()
        .and_then(|v| v["identity_inputs"][name].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let result = run(go_pen(), go_home, url, &["identity"], None);
            assert_eq!(result.code, Some(0), "Go identity: {result:?}");
            std::fs::read_to_string(go_home.join("pen/identity.json")).unwrap()
        });
    for home in [rust_home, go_home] {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(home.join("pen")).unwrap();
        let channel = home.join("pen/channel");
        std::fs::write(&channel, b"release\n").unwrap();
        std::fs::set_permissions(channel, std::fs::Permissions::from_mode(0o600)).unwrap();
        let path = home.join("pen/identity.json");
        std::fs::write(&path, &identity).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    inputs.insert(name.to_owned(), identity);
}

/// Decode signed mesh bodies for comparison while preserving every nonvolatile field. The store
/// verifies each signature when loading; the signature bytes and hashes change when times do.
fn normalized_mesh(
    home: &Path,
    url: &str,
    normalize: &impl Fn(String) -> String,
) -> serde_json::Value {
    use base64::Engine as _;
    let loaded = MeshFile::load(&open(home)).unwrap().unwrap();
    let account = loaded.set.compute_view().account;
    let kid = account
        .as_ref()
        .map(|a| a.login_key.kid.as_str())
        .unwrap_or("");
    let key = account
        .as_ref()
        .map(|a| a.login_key.pub_key.as_str())
        .unwrap_or("");
    let raw = std::fs::read_to_string(home.join("pen/mesh.json")).unwrap();
    let raw_json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        loaded.set.len(),
        raw_json["records"].as_array().unwrap().len(),
        "every recorded mesh record verified"
    );
    let raw = normalize(mask(&raw, home, url));
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    fn walk(
        value: &mut serde_json::Value,
        home: &Path,
        url: &str,
        kid: &str,
        key: &str,
        norm: &impl Fn(String) -> String,
    ) {
        match value {
            serde_json::Value::Object(object) => {
                if let (Some(body), Some(_)) = (
                    object.get("body").and_then(serde_json::Value::as_str),
                    object.get("sig"),
                ) {
                    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .decode(body)
                        .unwrap();
                    let mut decoded: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
                    walk(&mut decoded, home, url, kid, key, norm);
                    object.insert("body".into(), decoded);
                    object.insert("sig".into(), serde_json::json!("<VERIFIED-SIGNATURE>"));
                }
                for (name, child) in object.iter_mut() {
                    if name == "at" && child.is_number() {
                        *child = serde_json::json!(0);
                    } else if name == "nonce" && child.is_string() {
                        *child = serde_json::json!("<NONCE>");
                    } else if name == "prev" && child.is_array() {
                        for hash in child.as_array_mut().unwrap() {
                            *hash = serde_json::json!("<HASH>");
                        }
                    } else if (name == "prev" || name == "selfLast")
                        && child.as_str().is_some_and(|s| !s.is_empty() && s != "-")
                    {
                        *child = serde_json::json!("<HASH>");
                    } else {
                        walk(child, home, url, kid, key, norm);
                    }
                }
            }
            serde_json::Value::Array(values) => {
                for child in values {
                    walk(child, home, url, kid, key, norm);
                }
            }
            serde_json::Value::String(s) => {
                *s = norm(mask(s, home, url));
                if !kid.is_empty() {
                    *s = s.replace(kid, "<KID>");
                }
                if !key.is_empty() {
                    *s = s.replace(key, "<LOGIN-KEY>");
                }
            }
            _ => {}
        }
    }
    walk(&mut v, home, url, kid, key, normalize);
    v
}

/// Capture each step's output, shape, and masked file contents.
fn record_step(
    recording: &mut BTreeMap<String, serde_json::Value>,
    name: &str,
    result: &Ran,
    home: &Path,
    url: &str,
    normalize: impl Fn(String) -> String,
) {
    let file_shapes = if home.join("pen").is_dir() {
        serde_json::to_value(files(home)).unwrap()
    } else {
        serde_json::json!({})
    };
    let mut contents = BTreeMap::new();
    for file in [
        "channel",
        "config.json",
        "identity.json",
        "account_state.json",
        "login.json",
        "signout.pending",
    ] {
        if let Ok(content) = std::fs::read_to_string(home.join("pen").join(file)) {
            // Identity keys are the fixed synthetic Go-generated input and must stay byte-equal.
            let value = if file == "identity.json" {
                content
            } else {
                normalize(mask(&content, home, url))
            };
            contents.insert(file, value);
        }
    }
    if home.join("pen/mesh.json").is_file() {
        recording.insert(
            format!("{name}_mesh"),
            normalized_mesh(home, url, &normalize),
        );
    }
    if let Ok(raw) = std::fs::read_to_string(home.join("pen/daemon.json")) {
        let mut daemon: serde_json::Value =
            serde_json::from_str(&normalize(mask(&raw, home, url))).unwrap();
        daemon["pid"] = serde_json::json!(0);
        daemon["started"] = serde_json::json!("<TIME>");
        recording.insert(format!("{name}_daemon"), daemon);
    }
    if home.join("pen/daemon.log").is_file() {
        let deadline = Instant::now() + Duration::from_secs(10);
        let raw = loop {
            let raw = std::fs::read_to_string(home.join("pen/daemon.log")).unwrap();
            if !raw.is_empty() {
                break raw;
            }
            assert!(
                Instant::now() < deadline,
                "the started Go daemon wrote no entitlement diagnostic"
            );
            // discipline-allow: test-fixed-sleep bounded poll after the daemon has started
            std::thread::sleep(Duration::from_millis(20));
        };
        for line in raw.lines() {
            assert!(
                line.contains(
                    "entitlement refresh failed (retry in 10s): login service answered 403:"
                ) && (line.contains("entitlement_unavailable")
                    || line.contains("node_not_registered")),
                "unexpected daemon diagnostic: {line}"
            );
        }
        // The service can register before or after refresh; timestamps, repeat count and the two
        // expected service refusals vary with scheduling. Reject any other diagnostic above.
        recording.insert(
            format!("{name}_daemon_log"),
            serde_json::json!("<ENTITLEMENT-REFRESH-DIAGNOSTICS>"),
        );
    }
    recording.insert(
        name.to_owned(),
        serde_json::json!({
            "code": result.code,
            "stdout": normalize(mask(&result.out, home, url)),
            "stderr": normalize(mask(&result.err, home, url)),
            "file_shapes": file_shapes,
            "stable_files": contents,
        }),
    );
}

#[test]
fn login_and_logout_against_go() {
    let mut recording = BTreeMap::new();
    let mut identity_inputs = BTreeMap::new();
    let svc = Service::start();
    let url = svc.url.clone();

    // (1) Found and bind with no daemon running, Rust first (it registers nothing), then Go on its own fresh home.
    let r_home = scratch("p2g-r-");
    let g_home = scratch("p2g-g-");
    seed_pair(
        "found",
        r_home.path(),
        g_home.path(),
        &url,
        &mut identity_inputs,
    );
    let rust = run(rust_pen(), r_home.path(), &url, &login_args(&url), None);
    let go = run(go_pen(), g_home.path(), &url, &login_args(&url), None);
    let _go_daemon = GoDaemon(g_home.path(), &url);
    let (ro, go_o) = (
        mask(&rust.out, r_home.path(), &url),
        mask(&go.out, g_home.path(), &url),
    );
    let (re, ge) = (
        mask(&rust.err, r_home.path(), &url),
        mask(&go.err, g_home.path(), &url),
    );
    report("found, no daemon: stdout", &go_o, &ro);
    report("found, no daemon: stderr", &ge, &re);
    assert_eq!(go.code, Some(0), "{go:?}");
    assert_eq!(
        rust.code,
        Some(1),
        "D6: the Rust login starts no daemon: {rust:?}"
    );
    let (gl, rl): (Vec<&str>, Vec<&str>) = (go_o.lines().collect(), ro.lines().collect());
    assert_eq!(rl.len(), 5, "{ro}");
    assert_eq!(gl[..5], rl[..], "the sign-in and the question are Go's");
    assert_eq!(
        gl[5],
        format!("mesh <MESH> is bound to {EMAIL}; other machines join it with goat2-pen login")
    );
    assert_eq!(
        re,
        "pen: the pen daemon is not running; start it with goat2-pen-rust up --foreground and run this login again (goat2-pen-rust does not start its daemon in the background)\npen: goat2-pen up failed"
    );
    let (gf, rf) = (files(g_home.path()), files(r_home.path()));
    record_step(&mut recording, "found", &go, g_home.path(), &url, |s| s);
    eprintln!("=== found, no daemon: files\n--- Go\n{gf:#?}\n--- Rust\n{rf:#?}");
    for name in ["identity.json", "config.json", "mesh.json"] {
        assert_eq!(gf.get(name), rf.get(name), "{name}: mode and keys");
    }
    for (name, v) in &rf {
        assert_eq!(gf.get(name), Some(v), "Rust wrote {name} as Go");
    }
    assert_eq!(
        gf["login.json"],
        (
            0o600,
            vec![
                "loginUrl".into(),
                "sub".into(),
                "email".into(),
                "meshId".into()
            ]
        ),
        "the shape the Rust save_login writes (unit test found_and_bind_through_a_rust_daemon...)"
    );
    let gview = MeshFile::load(&open(g_home.path()))
        .unwrap()
        .unwrap()
        .set
        .compute_view();
    let gacct = gview.account.expect("Go bound its mesh");
    recording.get_mut("found").unwrap()["account"] = serde_json::json!({
        "login_url": "<URL>",
        "sub": gacct.sub,
        "members": gview.members.len(),
    });
    assert_eq!(
        (gacct.login_url.as_str(), gacct.sub.as_str()),
        (url.as_str(), SUB)
    );
    let rview = MeshFile::load(&open(r_home.path()))
        .unwrap()
        .unwrap()
        .set
        .compute_view();
    assert!(
        rview.account.is_none(),
        "the Rust home's mesh is founded and unbound"
    );
    assert_eq!(rview.members.len(), gview.members.len());

    // (2) The account's mesh is Go's now. With Go's daemon down and a relay that refuses connections, both join
    // attempts fail on the dial (not a 4404 offline answer, so no retry). The dial error's text is the transport's (Go's
    // websocket library, goat2-pen-net here) and differs; the rest is equal.
    drop(_go_daemon);
    let mesh_g = MeshFile::load(&open(g_home.path()))
        .unwrap()
        .unwrap()
        .set
        .mesh_id;
    let gid = open(g_home.path()).load_identity().unwrap().unwrap();
    let unmask = |s: String| {
        s.replace(&mesh_g, "<GMESH>")
            .replace(&fingerprint(gid.noise_pub()), "<GFP>")
            .replace(&gid.node_id(), "<GNODE>")
    };
    let mut relay_args = login_args(&url);
    relay_args.extend(["--relay", "https://127.0.0.1:9"]);
    let (r2, g2) = (scratch("p2g-r2-"), scratch("p2g-g2-"));
    seed_pair(
        "join_offline",
        r2.path(),
        g2.path(),
        &url,
        &mut identity_inputs,
    );
    let rust = run(
        rust_pen(),
        r2.path(),
        &url,
        &relay_args,
        Some("retrying every 5 s"),
    );
    let go = run(
        go_pen(),
        g2.path(),
        &url,
        &relay_args,
        Some("retrying every 5 s"),
    );
    let (ro, go_o) = (
        unmask(mask(&rust.out, r2.path(), &url)),
        unmask(mask(&go.out, g2.path(), &url)),
    );
    let (re, ge) = (
        unmask(mask(&rust.err, r2.path(), &url)),
        unmask(mask(&go.err, g2.path(), &url)),
    );
    record_step(
        &mut recording,
        "join_offline",
        &go,
        g2.path(),
        &url,
        &unmask,
    );
    report("join, member offline: stdout", &go_o, &ro);
    report("join, member offline: stderr", &ge, &re);
    assert_eq!((rust.code, &ro), (go.code, &go_o));
    assert_eq!(rust.code, Some(1));
    assert!(
        ge.starts_with("pen: failed to WebSocket dial: ") && ge.contains("connection refused"),
        "{ge}"
    );
    assert!(re.starts_with("pen: relay: Connection refused"), "{re}");
    assert_eq!(files(r2.path()), files(g2.path()));

    // (2b) The same join with no relay configured: Go's OpenAny returns no session and no error for an empty relay
    // list (pen/internal/daemon/push.go:200-219) and the join then panics on the nil session; Rust fails the join.
    let (r2b, g2b) = (scratch("p2g-r2b-"), scratch("p2g-g2b-"));
    seed_pair(
        "join_no_relay",
        r2b.path(),
        g2b.path(),
        &url,
        &mut identity_inputs,
    );
    let rust = run(
        rust_pen(),
        r2b.path(),
        &url,
        &login_args(&url),
        Some("retrying every 5 s"),
    );
    let go = run(
        go_pen(),
        g2b.path(),
        &url,
        &login_args(&url),
        Some("retrying every 5 s"),
    );
    // The stack trace includes Go runtime addresses. The old test compares its first line only.
    let first_error = go.err.lines().next().unwrap_or_default().to_owned();
    let recorded_go = Ran {
        code: go.code,
        out: go.out.clone(),
        err: first_error,
    };
    record_step(
        &mut recording,
        "join_no_relay",
        &recorded_go,
        g2b.path(),
        &url,
        &unmask,
    );
    recording.insert(
        "join_no_relay_full_stderr".into(),
        serde_json::json!(panic_trace(&go.err)),
    );
    eprintln!(
        "=== join, no relay
--- Go (exit {:?})
{}
--- Rust (exit {:?})
{}",
        go.code,
        go.err.lines().next().unwrap_or(""),
        rust.code,
        rust.err
    );
    assert_eq!(
        unmask(mask(&rust.out, r2b.path(), &url)),
        unmask(mask(&go.out, g2b.path(), &url))
    );
    assert_eq!(go.code, Some(2));
    assert!(
        go.err
            .starts_with("panic: runtime error: invalid memory address or nil pointer dereference")
    );
    assert_eq!(
        (rust.code, rust.err.as_str()),
        (
            Some(1),
            "pen: relay: no relays
"
        )
    );

    // (3) A denied sign-in.
    let deny = denying_service();
    let (r3, g3) = (scratch("p2g-r3-"), scratch("p2g-g3-"));
    seed_pair("denied", r3.path(), g3.path(), &deny, &mut identity_inputs);
    let args = [
        "login",
        "--login-url",
        &deny,
        "--name",
        "node",
        "--no-service",
    ];
    let rust = run(rust_pen(), r3.path(), &deny, &args, None);
    let go = run(go_pen(), g3.path(), &deny, &args, None);
    record_step(&mut recording, "denied", &go, g3.path(), &deny, |s| s);
    let (ro, go_o) = (
        mask(&rust.out, r3.path(), &deny),
        mask(&go.out, g3.path(), &deny),
    );
    report(
        "denied",
        &format!("{go_o}\n{}", go.err),
        &format!("{ro}\n{}", rust.err),
    );
    assert_eq!((rust.code, ro, rust.err), (go.code, go_o, go.err));
    assert_eq!(files(r3.path()), files(g3.path()));

    // (4) Logout with no daemon: without login.json, then with one at the service (forget, then the request).
    let (r4, g4) = (scratch("p2g-r4-"), scratch("p2g-g4-"));
    let rust = run(rust_pen(), r4.path(), &url, &["logout"], None);
    let go = run(go_pen(), g4.path(), &url, &["logout"], None);
    record_step(&mut recording, "logout_empty", &go, g4.path(), &url, |s| s);
    report(
        "logout, no daemon",
        &format!("{}{}", go.out, go.err),
        &format!("{}{}", rust.out, rust.err),
    );
    assert_eq!(
        (rust.code, &rust.out, &rust.err),
        (go.code, &go.out, &go.err)
    );
    assert_eq!(
        rust.out,
        "no pen daemon answered; it signs out as soon as one runs\n"
    );
    assert_eq!(files(r4.path()), files(g4.path()));
    assert_eq!(
        std::fs::read(r4.path().join("pen/signout.pending")).unwrap(),
        b"1\n"
    );
    let (r5, g5) = (scratch("p2g-r5-"), scratch("p2g-g5-"));
    seed_pair(
        "logout_saved",
        r5.path(),
        g5.path(),
        &url,
        &mut identity_inputs,
    );
    for (bin, h) in [(rust_pen(), r5.path()), (go_pen(), g5.path())] {
        assert_eq!(run(bin, h, &url, &["identity"], None).code, Some(0));
        let saved = format!(
            "{{\n  \"loginUrl\": \"{url}\",\n  \"sub\": \"{SUB}\",\n  \"email\": \"{EMAIL}\",\n  \"meshId\": \"m-x\"\n}}\n"
        );
        std::fs::write(h.join("pen/login.json"), saved).unwrap();
    }
    let rust = run(rust_pen(), r5.path(), &url, &["logout"], None);
    let go = run(go_pen(), g5.path(), &url, &["logout"], None);
    record_step(&mut recording, "logout_saved", &go, g5.path(), &url, |s| s);
    report(
        "logout with login.json, no daemon",
        &format!("{}{}", go.out, go.err),
        &format!("{}{}", rust.out, rust.err),
    );
    assert_eq!(
        (rust.code, &rust.out, &rust.err),
        (go.code, &go.out, &go.err)
    );
    assert_eq!(files(r5.path()), files(g5.path()));

    // (5) Go's daemon running on Go's signed-in home: the Rust logout and login refuse it before any request.
    let up = run(go_pen(), g_home.path(), &url, &["up", "--no-service"], None);
    assert_eq!(up.code, Some(0), "{up:?}");
    let _go_daemon = GoDaemon(g_home.path(), &url);
    let mut socket = UnixStream::connect(g_home.path().join("pen/control.sock")).unwrap();
    socket.write_all(b"{\"op\":\"status\"}\n").unwrap();
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line).unwrap();
    let mut go_status: serde_json::Value =
        serde_json::from_str(&mask(&line, g_home.path(), &url)).unwrap();
    go_status["pid"] = serde_json::json!(0);
    recording.insert("daemon_status".into(), go_status);
    let before = files(g_home.path());
    let rust = run(rust_pen(), g_home.path(), &url, &["logout"], None);
    eprintln!("=== Rust logout against Go's daemon\n{rust:?}");
    assert_eq!(rust.code, Some(1));
    assert!(rust.out.is_empty());
    assert!(
        rust.err.starts_with("pen: the daemon did not sign out: the daemon at ")
            && rust.err.ends_with("is Go goat2-pen (no \"impl\":\"rust\" in its status); goat2-pen-rust drives only a Rust daemon\n"),
        "{}",
        rust.err
    );
    assert_eq!(
        files(g_home.path()),
        before,
        "login.json stays, nothing written"
    );
    let rust = run(rust_pen(), g_home.path(), &url, &login_args(&url), None);
    let ro = mask(&rust.out, g_home.path(), &url);
    eprintln!("=== Rust login against Go's daemon\n{ro}\n{}", rust.err);
    assert_eq!(rust.code, Some(1));
    assert_eq!(
        ro.lines().nth(4),
        Some("this machine is already a member of mesh <MESH>")
    );
    let el: Vec<&str> = rust.err.lines().collect();
    assert!(
        el[0].starts_with("pen: the daemon at ")
            && el[0].ends_with("goat2-pen-rust drives only a Rust daemon"),
        "{}",
        rust.err
    );
    assert_eq!(el[1..], ["pen: goat2-pen up failed"]);
    let ls = run(go_pen(), g_home.path(), &url, &["account"], None);
    record_step(
        &mut recording,
        "account_running",
        &ls,
        g_home.path(),
        &url,
        |s| s.replace(&gacct.login_key.kid, "<KID>"),
    );
    assert_eq!(ls.code, Some(0), "Go's daemon still answers: {ls:?}");
    assert!(
        ls.out
            .starts_with(&format!("account  Google sub {SUB} via {url}")),
        "{}",
        ls.out
    );
    if std::env::var_os("PEN_GO_RECORD").is_some() {
        recording.insert(
            "identity_inputs".into(),
            serde_json::to_value(identity_inputs).unwrap(),
        );
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/p2g_login_diff.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec_pretty(&recording).unwrap()).unwrap();
    }
}

/// A running Rust daemon's control socket on `home` (a fake): each connection gets the implementation check, then one
/// request, whose op is recorded and answered as a daemon answers `login`.
struct FakeRustDaemon {
    stop: Arc<AtomicBool>,
    ops: Arc<Mutex<Vec<String>>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl FakeRustDaemon {
    fn start(home: &Home) -> Self {
        let l = UnixListener::bind(home.path("control.sock")).unwrap();
        l.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let ops = Arc::new(Mutex::new(Vec::new()));
        let (st, rec, h) = (Arc::clone(&stop), Arc::clone(&ops), home.clone());
        let worker = std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                let Ok((mut s, _)) = l.accept() else {
                    // discipline-allow: test-fixed-sleep poll interval of a non-blocking accept, never a sleep then read
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                s.set_nonblocking(false).unwrap();
                s.set_read_timeout(Some(BOUND)).unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                let _ = r.read_line(&mut line);
                let _ = s.write_all(b"{\"impl\":\"rust\",\"pid\":1}\n");
                line.clear();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                let op = v["op"].as_str().unwrap_or_default().to_owned();
                let answer = match op.as_str() {
                    "status" => r#"{"name":"node","uplink":"","relays":[]}"#.to_owned(),
                    "login-bind" => {
                        let mesh = MeshFile::load(&h).unwrap().unwrap().set.mesh_id;
                        format!(r#"{{"status":{{"meshId":"{mesh}"}}}}"#)
                    }
                    "reconnect" | "entitlement.set" => "{}".to_owned(),
                    other => format!(r#"{{"error":"unknown op \"{other}\""}}"#),
                };
                rec.lock().unwrap().push(op);
                let _ = writeln!(s, "{answer}");
            }
        });
        FakeRustDaemon {
            stop,
            ops,
            worker: Some(worker),
        }
    }
}

impl Drop for FakeRustDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

/// `login`'s `goat2-pen up` pass reads the channel's DEFAULT_RELAYS as Go's RunUp does (cli/login.go:37-45, cli/up.go:42-45,
/// 113, 168): set, a config with no relay gets this build's relays and the running daemon is told to reconnect (Go: three
/// relays; status, reconnect, login-bind); unset or 0, the config keeps no relay and nothing reconnects.
#[test]
fn login_reads_default_relays_from_the_channel_variable() {
    for value in [None, Some("0"), Some("1")] {
        let svc = Service::start(); // per case: a mesh founded by one case would make the next one join it
        let home = scratch("p2g-dr-");
        let h = open(home.path());
        let fake = FakeRustDaemon::start(&h);
        let mut cmd = command(rust_pen(), home.path(), &svc.url, &login_args(&svc.url));
        if let Some(v) = value {
            cmd.env("GOAT2_PEN_DEFAULT_RELAYS", v);
        }
        let r = run_command(cmd, None);
        assert_eq!(r.code, Some(0), "{value:?}: {r:?}");
        let on = value == Some("1");
        let ops = fake.ops.lock().unwrap().clone();
        let want: &[&str] = if on {
            &["status", "reconnect", "login-bind"]
        } else {
            &["status", "login-bind"]
        };
        assert_eq!(&ops[..want.len()], want, "{value:?}: {ops:?}");
        let relays = h.load_config().unwrap().relay_list();
        if on {
            assert_eq!(
                relays,
                goat2_pen_proto::wire::compiled_relays(ChannelTag::Release)
            );
            assert_eq!(relays.len(), 3, "Go's release build has three relays");
        } else {
            assert!(relays.is_empty(), "{value:?}: {relays:?}");
        }
    }
}
