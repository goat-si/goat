//! T1 for lane P1-B: Go and Rust share a data home. Go-written homes are loaded and saved by Rust and stay
//! byte-for-byte what Go writes (and Go's `identity --json` and offline `ls --json` do not change); Rust-written homes
//! are loaded and saved by Go unchanged and read by Go's CLI; `state.lock` and `daemon.lock` exclude each other both
//! ways; and opening a home repairs, refuses and claims exactly where Go does.
//!
//! The Go side is built from this checkout: `goat2-pen` (`go build`) and the vector package's test binary, whose
//! `TestStateHelper` holds locks and loads and saves homes with Go's own code. Children run with a cleared
//! environment and a scratch home.

mod lock_peer;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::bound::Subject;
use goat2_pen_proto::mesh::record::{Card, RecordFields, TYPE_ADMIT, TYPE_HOST_KEYS, TYPE_NAME};
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_store::config::Config;
use goat2_pen_store::forgets::{Forgets, PendingForget};
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::offers::{Invite, Offers};
use goat2_pen_store::pending::PendingBook;
use goat2_pen_store::{ChannelTag, Home, StoreError};

/// Keeps Go's answer when the test records (`PEN_RECORD_GO=1`).
fn record(section: &str, name: &str, value: serde_json::Value) {
    static FILE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if std::env::var_os("PEN_RECORD_GO").is_none() {
        return;
    }
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/state_go_interop.json");
    let mut all: serde_json::Value = fs::read(&path).map_or(serde_json::json!({}), |b| {
        serde_json::from_slice(&b).unwrap()
    });
    all[section][name] = value;
    fs::write(path, serde_json::to_string_pretty(&all).unwrap() + "\n").unwrap();
}

/// The home Rust wrote once, for Go to read in every recording.
fn rust_written(version: i64, dir: &Path) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/rust_homes.json");
    let mut all: serde_json::Value = fs::read(&path).map_or(serde_json::json!({}), |b| {
        serde_json::from_slice(&b).unwrap()
    });
    let key = format!("v{version}");
    if all.get(&key).is_none() {
        rust_home(dir, version);
        let texts: BTreeMap<String, String> = files(dir)
            .into_iter()
            .map(|(n, b)| (n, String::from_utf8(b).unwrap()))
            .collect();
        all[&key] = serde_json::json!(texts);
        fs::write(path, serde_json::to_string_pretty(&all).unwrap() + "\n").unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    drop(Home::open_dir_with(ChannelTag::Release, dir, None).unwrap());
    for (name, text) in all[&key].as_object().unwrap() {
        fs::write(dir.join(name), text.as_str().unwrap()).unwrap();
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("p1b-state")
        .join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).expect("scratch");
    d
}

struct GoTools {
    pen: PathBuf,
    helper: PathBuf,
}

/// Builds `goat2-pen` and the host vector test binary from this checkout, once per test binary.
fn go() -> &'static GoTools {
    static TOOLS: OnceLock<GoTools> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p1b-go");
        fs::create_dir_all(&out).expect("go out");
        let exe = std::env::consts::EXE_SUFFIX;
        let pen = out.join(format!("goat2-pen{exe}"));
        let helper = out.join(format!("p1b-hosttest{exe}"));
        let ok = Command::new("go")
            .current_dir(repo().join("pen"))
            .args(["build", "-o"])
            .arg(&pen)
            .arg(".")
            .status();
        assert!(
            ok.expect("run go build").success(),
            "go build goat2-pen failed"
        );
        let ok = Command::new("go")
            .current_dir(repo().join("pen"))
            .args(["test", "-c", "-o"])
            .arg(&helper)
            .arg("./conformance-vectors/host")
            .status();
        assert!(ok.expect("run go test -c").success(), "go test -c failed");
        GoTools { pen, helper }
    })
}

/// A command with a cleared environment: only what Go needs to run, and a scratch home folder.
fn clean<'a>(cmd: &'a mut Command, user_home: &Path) -> &'a mut Command {
    cmd.env_clear();
    for keep in [
        "PATH",
        "SYSTEMROOT",
        "SystemRoot",
        "TEMP",
        "TMP",
        "TMPDIR",
        "WINDIR",
    ] {
        if let Some(v) = std::env::var_os(keep) {
            cmd.env(keep, v);
        }
    }
    cmd.env("HOME", user_home).env("USERPROFILE", user_home)
}

fn helper(mode: &str, user_home: &Path) -> Command {
    let mut c = Command::new(&go().helper);
    clean(&mut c, user_home)
        .args(["-test.run=^TestStateHelper$"])
        .env("P1B_STATE_HELPER", mode);
    c
}

/// Runs a one-shot helper verb and returns its first output line.
fn helper_line(mode: &str, user_home: &Path) -> String {
    let out = helper(mode, user_home)
        .stdin(Stdio::null())
        .output()
        .expect("run Go helper");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "Go helper {mode}: {text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines().next().unwrap_or_default().to_owned()
}

/// `goat2-pen <args>` on the home `dir`: whether it succeeded, stdout and stderr.
fn pen_outcome(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let user_home = dir.parent().expect("parent");
    let out = clean(&mut Command::new(&go().pen), user_home)
        .env("GOAT2_PEN_HOME", dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run goat2-pen");
    let text = |b: Vec<u8>| String::from_utf8(b).expect("utf8");
    (out.status.success(), text(out.stdout), text(out.stderr))
}

/// `goat2-pen <args>` that must succeed; stdout.
fn pen(dir: &Path, args: &[&str]) -> String {
    let (ok, out, err) = pen_outcome(dir, args);
    assert!(ok, "goat2-pen {args:?}: {err}");
    out
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("mkdir");
    for e in fs::read_dir(src).expect("read_dir") {
        let e = e.expect("entry");
        let to = dst.join(e.file_name());
        if e.file_type().expect("type").is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            fs::copy(e.path(), &to).expect("copy");
        }
    }
}

/// Every state file of a home (lock files are not state).
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| e.expect("entry"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).expect("read"),
            )
        })
        .filter(|(n, _)| n != "state.lock" && n != "daemon.lock")
        .collect()
}

/// The stored entries of an offers file as written (each entry's own bytes), sorted: only their order may differ.
fn offers_entries(b: &[u8]) -> Vec<Vec<u8>> {
    let v = strictjson::parse(b).expect("offers");
    let Value::Array(items) = &v else {
        panic!("offers is not a list")
    };
    let mut out: Vec<Vec<u8>> = items.iter().map(strictjson::encode).collect();
    out.sort();
    out
}

/// The files of two homes are the same; offers.json is compared as a set of entries when Go wrote it from its map.
fn assert_same_files(
    a: &BTreeMap<String, Vec<u8>>,
    b: &BTreeMap<String, Vec<u8>>,
    what: &str,
    offers_as_set: bool,
) {
    assert_eq!(
        a.keys().collect::<Vec<_>>(),
        b.keys().collect::<Vec<_>>(),
        "{what}: file names"
    );
    for (name, bytes) in a {
        if name == "offers.json" && offers_as_set {
            assert_eq!(
                offers_entries(bytes),
                offers_entries(&b[name]),
                "{what}: {name} entries"
            );
            continue;
        }
        assert_eq!(
            String::from_utf8_lossy(bytes),
            String::from_utf8_lossy(&b[name]),
            "{what}: {name} is not byte-equal"
        );
    }
}

/// Loads every state file Rust knows in the home and saves it back.
fn rust_rewrite(dir: &Path) {
    let home = Home::open_dir_with(ChannelTag::Release, dir, None).expect("open");
    home.load_identity().expect("identity");
    if let (c, true) = home.load_config_found().expect("config") {
        home.save_config(&c).expect("save config");
    }
    if let Some(mut m) = MeshFile::load(&home).expect("mesh") {
        m.save(&home).expect("save mesh");
    }
    if home.has("offers.json").expect("stat") {
        let mut o = home.load_offers().expect("offers");
        home.save_offers(&mut o, 0).expect("save offers");
    }
    if home.has("pending.json").expect("stat") {
        let b = home.load_pending().expect("pending");
        home.save_pending(&b).expect("save pending");
    }
    if home.has("forgets.json").expect("stat") {
        let f = home.load_forgets().expect("forgets");
        home.save_forgets(&f).expect("save forgets");
    }
    if home.has("versions.json").expect("stat") {
        let v = home.load_versions().expect("versions");
        home.save_versions(&v).expect("save versions");
    }
}

fn fixtures() -> PathBuf {
    repo().join("pen/conformance-vectors/host/testdata/state")
}

#[test]
fn go_homes_load_and_save_through_rust_unchanged() {
    let root = scratch("go-homes");
    let mut homes: Vec<String> = fs::read_dir(fixtures())
        .expect("fixtures")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    homes.sort();
    assert!(homes.len() >= 20, "{homes:?}");
    for name in homes {
        let src = fixtures().join(&name);
        let rust = root.join(&name).join("rust");
        let gohome = root.join(&name).join("go");
        copy_dir(&src, &rust);
        copy_dir(&src, &gohome);
        let identity = pen(&rust, &["identity", "--json"]);
        // A home without a mesh makes Go's ls fail; that failure must stay the same too.
        let ls = pen_outcome(&rust, &["ls", "--json"]);
        rust_rewrite(&rust);
        assert_eq!(
            helper_line(&format!("rewrite {}", gohome.display()), &root),
            "done",
            "{name}"
        );
        // Rust writes what Go writes from the same input.
        let legacy = name == "legacy";
        assert_same_files(
            &files(&rust),
            &files(&gohome),
            &format!("{name}: Rust vs Go rewrite"),
            legacy,
        );
        let mut texts = serde_json::Map::new();
        for (file, bytes) in files(&gohome) {
            let same = files(&src).get(&file) == Some(&bytes);
            if name == "legacy" && file == "offers.json" {
                // Go writes this book from a map: its entries, sorted.
                let entries = offers_entries(&bytes).into_iter();
                let entries: Vec<_> = entries.map(|e| String::from_utf8(e).unwrap()).collect();
                texts.insert(file, entries.into());
                continue;
            }
            let text = String::from_utf8(bytes).unwrap();
            texts.insert(file, if same { true.into() } else { text.into() });
        }
        assert_eq!(pen(&gohome, &["identity", "--json"]), identity);
        let masked = |t: &str| t.replace(&*root.to_string_lossy(), "ROOT");
        record(
            "goHomes",
            &name,
            serde_json::json!({"rewritten": texts, "identity": identity,
                "ls": {"ok": ls.0, "stdout": masked(&ls.1), "stderr": masked(&ls.2)}}),
        );
        // Where Go's own load and save leaves a file as it was, Rust's does too; the two full homes stay unchanged
        // whole. (Go itself rewrites some inputs: an empty pending list as null, an earlier-form offers book.)
        let (fixture, rewritten) = (files(&src), files(&rust));
        let gone = files(&gohome);
        for (file, bytes) in &fixture {
            if gone.get(file) == Some(bytes) {
                assert_eq!(
                    rewritten.get(file),
                    Some(bytes),
                    "{name}: {file} changed under Rust only"
                );
            }
        }
        if name == "solo-v1" || name == "shared-v2" {
            assert_same_files(
                &rewritten,
                &fixture,
                &format!("{name}: rewrite vs fixture"),
                false,
            );
        }
        assert_eq!(
            pen(&rust, &["identity", "--json"]),
            identity,
            "{name}: identity --json"
        );
        assert_eq!(
            pen_outcome(&rust, &["ls", "--json"]),
            ls,
            "{name}: offline ls --json"
        );
    }
}

fn id(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(1); 32]).expect("identity")
}

/// A home written by Rust only: identity, config, a mesh grown by appends, offers, pending, forgets, versions.
fn rust_home(dir: &Path, version: i64) -> (PenIdentity, String) {
    let home = Home::open_dir_with(ChannelTag::Release, dir, None).expect("open");
    let (me, created) = home.ensure_identity().expect("identity");
    assert!(created);
    home.save_config(&Config {
        relays: Some(vec!["https://r.example".into()]),
        name: "rusty".into(),
        ..Config::default()
    })
    .expect("config");
    let mut m = if version == 1 {
        MeshFile::found(&home, 1, &me, "rusty", 1_700_000_000_000).expect("found")
    } else {
        MeshFile::found_with_owner(
            &home,
            &me,
            "rusty",
            "Owner <x>",
            "acct-1",
            "\u{1F410}",
            1_700_000_000_000,
        )
        .expect("found")
    };
    m.set.self_key = me.sign_pub_b64();
    let peer = id(44);
    let card = Card::make(
        &peer,
        ChannelTag::Release,
        &m.set.mesh_id.clone(),
        &me.node_id(),
        &goat2_pen_proto::mesh::b64::encode(&[9; 16]),
        "peer",
    )
    .expect("card");
    m.set
        .append(
            &me,
            TYPE_ADMIT,
            1_700_000_000_100,
            &RecordFields {
                card: Some(card),
                ..RecordFields::default()
            },
        )
        .expect("admit");
    m.set
        .append(
            &me,
            TYPE_HOST_KEYS,
            1_700_000_000_200,
            &RecordFields {
                keys: Some(vec!["ssh-ed25519 AAAA k".into()]),
                ..RecordFields::default()
            },
        )
        .expect("hostkeys");
    m.set
        .append(
            &me,
            TYPE_NAME,
            1_700_000_000_300,
            &RecordFields {
                subject: peer.sign_pub_b64(),
                name: "peer2".into(),
                ..RecordFields::default()
            },
        )
        .expect("name");
    m.save(&home).expect("save mesh");
    let sub = Subject {
        sign_pub: peer.sign_pub_b64(),
        noise_pub: peer.noise_pub_b64(),
        name: "peer".into(),
    };
    let mut inv_a = Invite::default();
    inv_a.id = "a".into();
    inv_a.secret = Some(vec![1; 32]);
    inv_a.expires_at = 1_900_000_000_000;
    let mut inv_b = Invite::default();
    inv_b.id = "b".into();
    inv_b.secret = Some(vec![2; 32]);
    inv_b.expires_at = 1_900_000_000_000;
    inv_b.subject = Some(sub);
    inv_b.mint_id = "m".into();
    let mut fence = Invite::default();
    fence.mint_id = "f".into();
    fence.state = "cancelled".into();
    fence.at = 5;
    let mut offers = Offers {
        by_id: vec![inv_a, inv_b],
        fences: vec![fence],
        rewrite: false,
    };
    home.save_offers(&mut offers, 0).expect("offers");
    home.save_pending(&PendingBook::default()).expect("pending");
    let f = PendingForget {
        node_id: "n".into(),
        login_url: "https://l.example".into(),
    };
    home.save_forgets(&Forgets {
        list: vec![f.clone(), f.clone()],
        refused: vec![f],
    })
    .expect("forgets");
    home.save_versions(&vec![
        ("a".into(), "1.1".into()),
        ("b".into(), "2.0".into()),
    ])
    .expect("versions");
    let mesh_id = m.set.mesh_id.clone();
    (me, mesh_id)
}

fn get<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Object(m) => {
            &m.iter()
                .find(|(n, _)| n == k)
                .unwrap_or_else(|| panic!("missing {k}"))
                .1
        }
        _ => panic!("not an object"),
    }
}

#[test]
fn rust_homes_load_and_save_through_go_unchanged() {
    let root = scratch("rust-homes");
    for version in [1, 2] {
        let dir = root.join(format!("v{version}"));
        rust_written(version, &dir);
        let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
        let me = home.load_identity().expect("load").expect("identity");
        let mesh_id = MeshFile::load(&home).unwrap().unwrap().set.mesh_id.clone();
        let copy = root.join(format!("v{version}-go"));
        copy_dir(&dir, &copy);
        assert_eq!(
            helper_line(&format!("rewrite {}", copy.display()), &root),
            "done"
        );
        assert_same_files(
            &files(&copy),
            &files(&dir),
            &format!("v{version}: Go rewrite of a Rust home"),
            false,
        );

        record(
            "rustHomes",
            &format!("v{version}"),
            serde_json::json!({"rewritten": "unchanged", "identity": pen(&dir, &["identity", "--json"]),
                "ls": pen(&dir, &["ls", "--json"])}),
        );
        let ident = strictjson::parse(pen(&dir, &["identity", "--json"]).as_bytes())
            .expect("identity json");
        assert_eq!(*get(&ident, "nodeId"), Value::str(me.node_id()));
        assert_eq!(*get(&ident, "signPub"), Value::str(me.sign_pub_b64()));
        assert_eq!(*get(&ident, "noisePub"), Value::str(me.noise_pub_b64()));

        let ls = strictjson::parse(pen(&dir, &["ls", "--json"]).as_bytes()).expect("ls json");
        assert_eq!(*get(&ls, "meshId"), Value::str(&mesh_id));
        assert_eq!(*get(&ls, "self"), Value::str(me.node_id()));
        let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
        let mut m = MeshFile::load(&home).expect("load").expect("mesh");
        let want: Vec<(Value, Value)> = m
            .set
            .view()
            .sorted_members()
            .iter()
            .map(|x| (Value::str(&x.node_id), Value::str(&x.name)))
            .collect();
        let Value::Array(members) = get(&ls, "members") else {
            panic!("members")
        };
        let got: Vec<(Value, Value)> = members
            .iter()
            .map(|x| (get(x, "nodeId").clone(), get(x, "name").clone()))
            .collect();
        assert_eq!(
            got, want,
            "v{version}: Go's offline ls lists Rust's members"
        );
        assert!(got.len() >= 2);
    }
}

/// A Go child holding a lock until its stdin closes.
struct GoHolder(Child);

impl GoHolder {
    fn hold(path: &Path, user_home: &Path) -> GoHolder {
        let mut child = helper(&format!("hold {}", path.display()), user_home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Go holder");
        // The holder proves it holds the lock before the test goes on; a holder that never says so fails the test
        // after a bounded wait instead of hanging it.
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = tx.send(line);
            // Keep draining, so the holder's last output never meets a closed pipe.
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });
        let line = rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_default();
        if line.trim() != "locked" {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(
            line.trim(),
            "locked",
            "the Go holder did not report holding the lock"
        );
        GoHolder(child)
    }

    fn release(mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().expect("wait Go holder").success());
    }
}

#[test]
fn locks_exclude_go_and_rust_both_ways() {
    if lock_peer::serve() {
        return;
    }
    let root = scratch("locks");
    const ME: &str = "locks_exclude_go_and_rust_both_ways";
    let shared = root.join("peer.lock");
    let go_holds = GoHolder::hold(&shared, &root);
    assert_eq!(lock_peer::try_lock(ME, &shared), "busy", "Go holds it");
    go_holds.release();
    let peer_holds = lock_peer::Holder::hold(ME, &shared);
    let go_tries = || helper_line(&format!("try {}", shared.display()), &root);
    assert_eq!(go_tries(), "busy", "the peer holds it");
    peer_holds.release();
    assert_eq!(go_tries(), "got", "free after the peer released");
    assert_eq!(lock_peer::try_lock(ME, &shared), "got");
    let home = Home::open_dir_with(ChannelTag::Release, &root.join("home"), None).expect("open");
    for name in ["state.lock", "daemon.lock"] {
        let path = home.path(name);
        let go_holds = GoHolder::hold(&path, &root);
        assert!(
            matches!(
                goat2_pen_store::lock::try_lock(&path),
                Err(StoreError::Locked)
            ),
            "{name}: Go holds it"
        );
        go_holds.release();
        let rust_holds = goat2_pen_store::lock::try_lock(&path).expect("free after Go released");
        assert_eq!(
            helper_line(&format!("try {}", path.display()), &root),
            "busy",
            "{name}: Rust holds it"
        );
        drop(rust_holds);
        assert_eq!(
            helper_line(&format!("try {}", path.display()), &root),
            "got",
            "{name}: free after Rust released"
        );
    }
    let held = home.lock().expect("state lock");
    assert_eq!(
        helper_line(&format!("try {}", home.path("state.lock").display()), &root),
        "busy"
    );
    drop(held);
    let d = home.try_lock_daemon().expect("daemon lock");
    assert_eq!(
        helper_line(
            &format!("try {}", home.path("daemon.lock").display()),
            &root
        ),
        "busy"
    );
    drop(d);
}

#[test]
fn opening_a_home_repairs_and_refuses_as_go_does() {
    let root = scratch("open");
    let helper_line = |mode: &str, user_home: &Path| {
        let line = helper_line(mode, user_home);
        let masked = |t: &str| t.replace(&*root.to_string_lossy(), "ROOT");
        record("open", &masked(mode), masked(&line).into());
        line
    };
    // The other channel's default folder is refused before anything exists there.
    let users = root.join("user");
    fs::create_dir_all(&users).expect("user home");
    let dev_default = users.join(".goat2-dev").join("pen");
    let err =
        Home::open_dir_with(ChannelTag::Release, &dev_default, Some(&users)).expect_err("refused");
    assert!(
        err.to_string()
            .contains("other Pen 2 channel's default folder"),
        "{err}"
    );
    let go = helper_line(&format!("open {}", dev_default.display()), &users);
    assert!(
        go.starts_with("error:") && go.contains("other Pen 2 channel's default folder"),
        "{go}"
    );
    assert!(
        !users.join(".goat2-dev").exists(),
        "nothing was created by either side"
    );
    let rel_default = users.join(".goat2").join("pen");
    assert!(Home::open_dir_with(ChannelTag::Dev, &rel_default, Some(&users)).is_err());
    assert!(
        helper_line(&format!("open dev:{}", rel_default.display()), &users).starts_with("error:")
    );
    assert!(!users.join(".goat2").exists());

    // A home of the other channel is refused by both; its own channel opens it.
    let dev_home = root.join("dev-home");
    Home::open_dir_with(ChannelTag::Dev, &dev_home, None).expect("dev opens");
    assert_eq!(
        fs::read(dev_home.join("channel")).expect("marker"),
        b"dev\n"
    );
    assert!(Home::open_dir_with(ChannelTag::Release, &dev_home, None).is_err());
    assert!(helper_line(&format!("open {}", dev_home.display()), &root).starts_with("error:"));
    assert_eq!(
        helper_line(&format!("open dev:{}", dev_home.display()), &root),
        "opened"
    );

    // A node without a channel record outside the default folder is refused by both until marked.
    let unmarked = root.join("unmarked");
    fs::create_dir_all(&unmarked).expect("mkdir");
    fs::write(unmarked.join("identity.json"), b"{}").expect("identity");
    assert!(Home::open_dir_with(ChannelTag::Release, &unmarked, None).is_err());
    assert!(helper_line(&format!("open {}", unmarked.display()), &root).starts_with("error:"));
    assert!(!unmarked.join("channel").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // An existing home open to others is repaired to 0700, by Rust and by Go.
        for (who, dir) in [
            ("rust", root.join("wide-rust")),
            ("go", root.join("wide-go")),
        ] {
            fs::create_dir_all(&dir).expect("mkdir");
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("chmod");
            if who == "rust" {
                Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open repairs");
            } else {
                assert_eq!(
                    helper_line(&format!("open {}", dir.display()), &root),
                    "opened"
                );
            }
            assert_eq!(
                fs::metadata(&dir).expect("stat").permissions().mode() & 0o777,
                0o700,
                "{who}"
            );
        }
        // A home that cannot be restricted (not ours to chmod) is an error for both, before anything is written.
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            let root_owned = Path::new("/");
            assert!(Home::open_dir_with(ChannelTag::Release, root_owned, None).is_err());
            assert!(helper_line("open /", &root).starts_with("error:"));
            assert!(!root_owned.join("channel").exists());
        } else {
            eprintln!("NOT RUN: the cannot-restrict case needs a non-root user (running as root)");
        }
    }
}
