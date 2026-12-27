//! Login and logout parity against Go pen/ recordings at 2b747c0bf5, using a synthetic login service.
//! Children run on isolated homes with cleared environments and are reaped on drop.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use goat2_pen_proto::identity::fingerprint;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::{ChannelTag, Home};
use goat2_pen_testkit::{LoginOptions, LoginService};

const SUB: &str = "p2g-diff";
const EMAIL: &str = "diff@example.test";
const BOUND: Duration = Duration::from_secs(90);

fn rust_pen() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
}

fn service() -> LoginService {
    LoginService::start(LoginOptions::approving(&format!("{SUB},{EMAIL}")))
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

fn recorded() -> serde_json::Value {
    serde_json::from_str(include_str!("go_recorded/p2g_login_diff.json")).unwrap()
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

fn seed_home(expected: &serde_json::Value, name: &str, home: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(home.join("pen")).unwrap();
    for (file, contents) in [
        ("channel", "release\n"),
        (
            "identity.json",
            expected["identity_inputs"][name].as_str().unwrap(),
        ),
    ] {
        let path = home.join("pen").join(file);
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn assert_recorded_files(
    expected: &serde_json::Value,
    home: &Path,
    url: &str,
    normalize: impl Fn(String) -> String,
) {
    let recorded = expected["stable_files"].as_object().unwrap();
    let written = files(home);
    assert!(!recorded.is_empty());
    for (name, want) in recorded {
        // Only "found" may lack a file here: the Rust login stops before Go's binds the mesh.
        if !written.contains_key(name) {
            assert!(
                ["login.json", "account_state.json"].contains(&name.as_str()),
                "{name} is missing"
            );
        } else {
            let contents = std::fs::read_to_string(home.join("pen").join(name)).unwrap();
            let contents = if name == "identity.json" {
                contents
            } else {
                normalize(mask(&contents, home, url))
            };
            assert_eq!(contents, want.as_str().unwrap(), "{name} contents");
        }
    }
}

/// A foreground daemon, with a ready pipe and a kill-and-reap guard.
struct PenDaemon(Child);
impl PenDaemon {
    fn start(home: &Path, url: &str) -> Self {
        use std::os::unix::process::CommandExt as _;
        let mut fds = [0; 2];
        // SAFETY: fds provides the two descriptors returned by pipe.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        for fd in fds {
            // SAFETY: both descriptors belong to this function.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let (read, write) = (fds[0], fds[1]);
        let mut cmd = command(
            rust_pen(),
            home,
            url,
            &["up", "--foreground", "--name", "node"],
        );
        cmd.env("GOAT2_PEN_READY_FD", "3")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: the child only performs async-signal-safe descriptor operations before exec.
        unsafe {
            cmd.pre_exec(move || {
                let status = if write == 3 {
                    libc::fcntl(write, libc::F_SETFD, 0)
                } else {
                    libc::dup2(write, 3)
                };
                if status < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().unwrap();
        let guard = Self(child);
        // SAFETY: these are the parent's descriptors; the File owns the read end.
        unsafe {
            libc::close(write);
        }
        let pipe = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(read) };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(pipe).read_line(&mut line);
            let _ = tx.send(line);
        });
        assert_eq!(rx.recv_timeout(BOUND).unwrap(), "ready\n");
        guard
    }
    fn wait(&mut self) {
        assert!(self.0.wait().unwrap().success());
    }
}
impl Drop for PenDaemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A peer that returns a recorded Go-style status, preserving the CLI's implementation guard.
struct RecordedPeer {
    stop: Arc<AtomicBool>,
    ops: Arc<Mutex<Vec<String>>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl RecordedPeer {
    fn start(home: &Home, status: &serde_json::Value) -> Self {
        let listener = UnixListener::bind(home.path("control.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let ops = Arc::new(Mutex::new(Vec::new()));
        let (flag, seen) = (stop.clone(), ops.clone());
        let mut response = serde_json::to_vec(status).unwrap();
        response.push(b'\n');
        let worker = std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                if let Ok((mut stream, _)) = listener.accept() {
                    stream.set_read_timeout(Some(BOUND)).unwrap();
                    let mut line = String::new();
                    BufReader::new(stream.try_clone().unwrap())
                        .read_line(&mut line)
                        .unwrap();
                    let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                    seen.lock()
                        .unwrap()
                        .push(request["op"].as_str().unwrap_or_default().to_owned());
                    let _ = stream.write_all(&response);
                } else {
                    // discipline-allow: test-fixed-sleep nonblocking accept poll
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        Self {
            stop,
            ops,
            worker: Some(worker),
        }
    }
}
impl Drop for RecordedPeer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.take().unwrap().join().unwrap();
    }
}

#[test]
fn login_and_logout_against_recorded_go() {
    let expected = recorded();
    let svc = service();
    let url = svc.url.clone();
    let r_home = scratch("p2g-r-");
    seed_home(&expected, "found", r_home.path());
    let rust = run(rust_pen(), r_home.path(), &url, &login_args(&url), None);
    let ro = mask(&rust.out, r_home.path(), &url);
    let re = mask(&rust.err, r_home.path(), &url);
    let go_lines: Vec<&str> = expected["found"]["stdout"]
        .as_str()
        .unwrap()
        .lines()
        .collect();
    let rust_lines: Vec<&str> = ro.lines().collect();
    assert_eq!(expected["found"]["code"], 0);
    assert_eq!(
        rust.code,
        Some(1),
        "the Rust login currently starts no daemon: {rust:?}"
    );
    assert_eq!(rust_lines.len(), 5, "{ro}");
    assert_eq!(&go_lines[..5], &rust_lines[..]);
    assert_eq!(
        go_lines[5],
        format!("mesh <MESH> is bound to {EMAIL}; other machines join it with goat2-pen login")
    );
    assert_eq!(
        re,
        "pen: the pen daemon is not running; start it with goat2-pen-rust up --foreground and run this login again (goat2-pen-rust does not start its daemon in the background)\npen: goat2-pen up failed"
    );
    assert_recorded_files(&expected["found"], r_home.path(), &url, |s| s);
    let mesh = normalized_mesh(r_home.path(), &url, &|s| s);
    assert_eq!(mesh["meshId"], expected["found_mesh"]["meshId"]);
    assert_eq!(
        mesh["records"][0], expected["found_mesh"]["records"][0],
        "the verified founder record"
    );
    assert_eq!(mesh["pool"], expected["found_mesh"]["pool"]);
    let rf = files(r_home.path());
    let gf = &expected["found"]["file_shapes"];
    for name in ["identity.json", "config.json", "mesh.json"] {
        assert_eq!(
            serde_json::to_value(rf.get(name)).unwrap(),
            gf[name],
            "{name}: mode and keys"
        );
    }
    for (name, value) in &rf {
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            gf[name],
            "Rust wrote {name} as Go"
        );
    }
    assert_eq!(
        gf["login.json"],
        serde_json::json!([0o600, ["loginUrl", "sub", "email", "meshId"]])
    );
    assert_eq!(expected["found"]["account"]["sub"], SUB);
    assert_eq!(expected["found"]["account"]["login_url"], "<URL>");
    let rview = MeshFile::load(&open(r_home.path()))
        .unwrap()
        .unwrap()
        .set
        .compute_view();
    assert!(
        rview.account.is_none(),
        "the Rust home's mesh is founded and unbound"
    );
    assert_eq!(
        rview.members.len() as u64,
        expected["found"]["account"]["members"].as_u64().unwrap()
    );

    // Register a fresh founder with the fake service so the following Rust join has a live account registry.
    let founder = scratch("p2g-founder-");
    let mut daemon = PenDaemon::start(founder.path(), &url);
    let founded = run(rust_pen(), founder.path(), &url, &login_args(&url), None);
    assert_eq!(founded.code, Some(0), "founder login: {founded:?}");
    assert_eq!(
        run(rust_pen(), founder.path(), &url, &["down"], None).code,
        Some(0)
    );
    daemon.wait();
    let mesh = MeshFile::load(&open(founder.path()))
        .unwrap()
        .unwrap()
        .set
        .mesh_id;
    let id = open(founder.path()).load_identity().unwrap().unwrap();
    let normalize = |s: String| {
        s.replace(&mesh, "<GMESH>")
            .replace(&fingerprint(id.noise_pub()), "<GFP>")
            .replace(&id.node_id(), "<GNODE>")
    };
    let mut relay_args = login_args(&url);
    relay_args.extend(["--relay", "https://127.0.0.1:9"]);
    let r2 = scratch("p2g-r2-");
    seed_home(&expected, "join_offline", r2.path());
    let rust = run(
        rust_pen(),
        r2.path(),
        &url,
        &relay_args,
        Some("retrying every 5 s"),
    );
    assert_eq!(rust.code, Some(1));
    assert_eq!(
        normalize(mask(&rust.out, r2.path(), &url)),
        expected["join_offline"]["stdout"].as_str().unwrap()
    );
    assert_eq!(expected["join_offline"]["code"], 1);
    let go_err = expected["join_offline"]["stderr"].as_str().unwrap();
    assert!(
        go_err.starts_with("pen: failed to WebSocket dial: ")
            && go_err.contains("connection refused")
    );
    assert!(
        normalize(mask(&rust.err, r2.path(), &url)).starts_with("pen: relay: Connection refused")
    );
    assert_eq!(
        serde_json::to_value(files(r2.path())).unwrap(),
        expected["join_offline"]["file_shapes"]
    );

    assert_recorded_files(&expected["join_offline"], r2.path(), &url, normalize);

    let r2b = scratch("p2g-r2b-");
    seed_home(&expected, "join_no_relay", r2b.path());
    let rust = run(
        rust_pen(),
        r2b.path(),
        &url,
        &login_args(&url),
        Some("retrying every 5 s"),
    );
    assert_eq!(
        normalize(mask(&rust.out, r2b.path(), &url)),
        expected["join_no_relay"]["stdout"].as_str().unwrap()
    );
    assert_eq!(expected["join_no_relay"]["code"], 2);
    assert!(
        expected["join_no_relay"]["stderr"]
            .as_str()
            .unwrap()
            .starts_with("panic: runtime error: invalid memory address or nil pointer dereference")
    );
    assert_eq!(
        (rust.code, rust.err.as_str()),
        (Some(1), "pen: relay: no relays\n")
    );

    assert_recorded_files(&expected["join_no_relay"], r2b.path(), &url, normalize);

    let deny = denying_service();
    let r3 = scratch("p2g-r3-");
    seed_home(&expected, "denied", r3.path());
    let args = [
        "login",
        "--login-url",
        &deny,
        "--name",
        "node",
        "--no-service",
    ];
    let rust = run(rust_pen(), r3.path(), &deny, &args, None);
    assert_eq!(
        rust.code,
        Some(expected["denied"]["code"].as_i64().unwrap() as i32)
    );
    assert_eq!(
        mask(&rust.out, r3.path(), &deny),
        expected["denied"]["stdout"].as_str().unwrap()
    );
    assert_eq!(
        rust.err,
        format!("{}\n", expected["denied"]["stderr"].as_str().unwrap())
    );
    assert_eq!(
        serde_json::to_value(files(r3.path())).unwrap(),
        expected["denied"]["file_shapes"]
    );

    assert_recorded_files(&expected["denied"], r3.path(), &deny, |s| s);

    let r4 = scratch("p2g-r4-");
    let rust = run(rust_pen(), r4.path(), &url, &["logout"], None);
    assert_eq!(
        rust.code,
        Some(expected["logout_empty"]["code"].as_i64().unwrap() as i32)
    );
    assert_eq!(
        rust.out,
        format!("{}\n", expected["logout_empty"]["stdout"].as_str().unwrap())
    );
    assert_eq!(
        rust.err,
        expected["logout_empty"]["stderr"].as_str().unwrap()
    );
    assert_eq!(
        serde_json::to_value(files(r4.path())).unwrap(),
        expected["logout_empty"]["file_shapes"]
    );
    assert_eq!(
        std::fs::read(r4.path().join("pen/signout.pending")).unwrap(),
        b"1\n"
    );
    assert_recorded_files(&expected["logout_empty"], r4.path(), &url, |s| s);

    let r5 = scratch("p2g-r5-");
    seed_home(&expected, "logout_saved", r5.path());
    assert_eq!(
        run(rust_pen(), r5.path(), &url, &["identity"], None).code,
        Some(0)
    );
    let saved = format!(
        "{{\n  \"loginUrl\": \"{url}\",\n  \"sub\": \"{SUB}\",\n  \"email\": \"{EMAIL}\",\n  \"meshId\": \"m-x\"\n}}\n"
    );
    std::fs::write(r5.path().join("pen/login.json"), saved).unwrap();
    let rust = run(rust_pen(), r5.path(), &url, &["logout"], None);
    assert_eq!(
        rust.code,
        Some(expected["logout_saved"]["code"].as_i64().unwrap() as i32)
    );
    assert_eq!(
        rust.out,
        format!("{}\n", expected["logout_saved"]["stdout"].as_str().unwrap())
    );
    assert_eq!(
        rust.err,
        expected["logout_saved"]["stderr"].as_str().unwrap()
    );
    assert_eq!(
        serde_json::to_value(files(r5.path())).unwrap(),
        expected["logout_saved"]["file_shapes"]
    );

    assert_recorded_files(&expected["logout_saved"], r5.path(), &url, |s| s);

    let peer = RecordedPeer::start(&open(founder.path()), &expected["daemon_status"]);
    let before = files(founder.path());
    let rust = run(rust_pen(), founder.path(), &url, &["logout"], None);
    assert_eq!(rust.code, Some(1));
    assert!(rust.out.is_empty());
    assert!(rust.err.starts_with("pen: the daemon did not sign out: the daemon at ") && rust.err.ends_with("is Go goat2-pen (no \"impl\":\"rust\" in its status); goat2-pen-rust drives only a Rust daemon\n"), "{}", rust.err);
    assert_eq!(files(founder.path()), before);
    let rust = run(rust_pen(), founder.path(), &url, &login_args(&url), None);
    let ro = mask(&rust.out, founder.path(), &url);
    assert_eq!(rust.code, Some(1));
    assert_eq!(
        ro.lines().nth(4),
        Some("this machine is already a member of mesh <MESH>")
    );
    let errors: Vec<&str> = rust.err.lines().collect();
    assert!(
        errors[0].starts_with("pen: the daemon at ")
            && errors[0].ends_with("goat2-pen-rust drives only a Rust daemon")
    );
    assert_eq!(errors[1..], ["pen: goat2-pen up failed"]);
    let ops = peer.ops.lock().unwrap();
    assert!(!ops.is_empty());
    assert!(ops.iter().all(|op| op == "status"));
    assert_eq!(expected["account_running"]["code"], 0);
    assert!(
        expected["account_running"]["stdout"]
            .as_str()
            .unwrap()
            .starts_with(&format!("account  Google sub {SUB} via <URL>"))
    );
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
        let svc = service(); // per case: a mesh founded by one case would make the next one join it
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
