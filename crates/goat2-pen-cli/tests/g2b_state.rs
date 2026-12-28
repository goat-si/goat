//! Account homes and Go → Rust → Go reports recorded from pen/ at 2b747c0bf5.
//! Rust loads each synthetic Go home and compares reports and files with the recorded Go runs.
#![cfg(unix)]

mod g2_support;

use g2_support::account::*;
use g2_support::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

fn shift_expiry_times(files: &mut BTreeMap<String, Vec<u8>>, delta: i64, mask: bool) {
    for name in ["pending.json", "offers.json", "temp-web-revocations.json"] {
        let Some(raw) = files.get_mut(name) else {
            continue;
        };
        let value: Value = serde_json::from_slice(raw).unwrap();
        let mut times = std::collections::BTreeSet::new();
        let mut add = |v: &Value| {
            if let Some(n) = v.as_i64().filter(|n| *n > 0) {
                times.insert(n);
            }
        };
        if name == "pending.json" {
            for item in value["pending"].as_array().into_iter().flatten() {
                add(&item["at"]);
                add(&item["qrExpiresAt"]);
            }
            for until in value["denied"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.values())
            {
                add(until);
            }
            for item in value["denyMeta"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.values())
            {
                add(&item["lastDeniedAt"]);
                add(&item["until"]);
            }
        } else if name == "offers.json" {
            for item in value.as_array().into_iter().flatten() {
                add(&item["boundExpiresAt"]);
                add(&item["at"]);
            }
        } else {
            for at in value["revokedGrants"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.values())
            {
                add(at);
            }
        }
        let mut text = String::from_utf8(raw.clone()).unwrap();
        for n in times {
            text = text.replace(
                &n.to_string(),
                &if mask { 0 } else { n + delta }.to_string(),
            );
        }
        *raw = text.into_bytes();
    }
}

fn masked_files(mut files: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    shift_expiry_times(&mut files, 0, true);
    files
}

struct OfflineLogin {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl OfflineLogin {
    fn bind(addr: &str) -> Self {
        use std::sync::atomic::Ordering;
        // The address is in signed records, so it cannot move; another process's connection may hold the port for a while.
        let give_up = std::time::Instant::now() + Duration::from_secs(60);
        let listener = loop {
            match std::net::TcpListener::bind(addr) {
                Ok(l) => break l,
                // discipline-allow: test-wall-clock bound of the retries for a port another process holds
                Err(e) if std::time::Instant::now() < give_up => {
                    eprintln!("{addr}: {e}");
                    // discipline-allow: test-fixed-sleep bounded retry of a bind, never a sleep then read
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => panic!("the recorded login address {addr} stayed in use: {e}"),
            }
        };
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let worker = std::thread::spawn(move || {
            while !flag.load(Ordering::Acquire) {
                if let Ok((stream, _)) = listener.accept() {
                    drop(stream);
                } else {
                    // discipline-allow: test-fixed-sleep bounded nonblocking accept poll
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        Self {
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for OfflineLogin {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn report(n: &Node, m: &Masker, mint: Option<&str>) -> Vec<String> {
    let mut t = vec![m.json(
        "account.status",
        &account_view(&n.op(&json!({"op": "account.status"})), false),
    )];
    let p = n.op(&json!({"op": "pending"}));
    let list: Vec<Value> = p["pending"]
        .as_array()
        .map(|a| a.iter().map(pending_view).collect())
        .unwrap_or_default();
    t.push(m.json("pending", &json!(list)));
    let ls = ls_view(&n.ls());
    for k in ["account", "locked", "pending", "revoked", "forgets"] {
        t.push(m.json(&format!("ls {k}"), &ls[k]));
    }
    if let Some(mint) = mint {
        let mut s = n.op(&json!({"op": "invite.status", "mintId": mint}));
        if let Some(o) = s.as_object_mut() {
            for k in ["inviteId", "expiresAt"] {
                if o.contains_key(k) {
                    o.insert(k.into(), json!(format!("<{k}>")));
                }
            }
        }
        t.push(m.json("invite.status", &s));
    }
    t.push(m.json("temp_web.list", &n.op(&json!({"op": "temp_web.list"}))));
    t
}

fn now_ms() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    i64::try_from(now.unwrap().as_millis()).unwrap()
}

fn recording() -> Value {
    serde_json::from_str(include_str!("go_recorded/g2b_state.json")).unwrap()
}

fn home_snapshot(n: &Node) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(n.pen())
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn saved_files(v: &Value) -> BTreeMap<String, Vec<u8>> {
    serde_json::from_value(v.clone()).unwrap()
}

fn write_home(node: &Node, files: &BTreeMap<String, Vec<u8>>) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(node.pen()).unwrap();
    for (name, bytes) in files {
        let path = node.pen().join(name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn restored_case(name: &str) {
    let recorded = recording();
    let case = &recorded[name];
    let original = saved_files(&case["home"]);
    let mut after_go = saved_files(&case["go_files"]);
    // Restore the original values for the narrowly masked expiry fields. Everything else stays byte-for-byte Go.
    for file in ["pending.json", "offers.json", "temp-web-revocations.json"] {
        if let (Some(input), Some(recorded)) = (original.get(file), after_go.get(file)) {
            let mut check = BTreeMap::from([(file.to_owned(), input.clone())]);
            shift_expiry_times(&mut check, 0, true);
            assert_eq!(
                &check[file], recorded,
                "Go's {file} changed beyond expiry timestamps"
            );
            after_go.insert(file.to_owned(), input.clone());
        }
    }
    let mut seed = original.clone();
    if let Some(pending) = original.get("pending.json") {
        let pending: Value = serde_json::from_slice(pending).unwrap();
        let at = pending["pending"][0]["at"]
            .as_i64()
            .expect("a queued request");
        let delta = now_ms() - at;
        shift_expiry_times(&mut seed, delta, false);
        shift_expiry_times(&mut after_go, delta, false);
    }
    // The recorded relay's port may be taken now, so the homes name this run's relay; what they answer and leave is
    // compared with the recorded address put back.
    let relay = Relay::start();
    let config: Value = serde_json::from_slice(&original["config.json"]).unwrap();
    let recorded_url = config["relay"].as_str().unwrap().to_owned();
    let moved = |files: &BTreeMap<String, Vec<u8>>, from: &str, to: &str| {
        let text = |b: &Vec<u8>| String::from_utf8(b.clone()).unwrap().replace(from, to);
        files
            .iter()
            .map(|(name, b)| (name.clone(), text(b).into_bytes()))
            .collect::<BTreeMap<_, _>>()
    };
    let seed = moved(&seed, &recorded_url, &relay.url);
    let after_go = moved(&after_go, &recorded_url, &relay.url);
    let left = |n: &Node| moved(&home_snapshot(n), &relay.url, &recorded_url);
    let told = |t: Vec<String>| {
        let back = |line: String| line.replace(&relay.url, &recorded_url);
        json!(t.into_iter().map(back).collect::<Vec<_>>())
    };
    let first = Node::new("nodea");
    write_home(&first, &seed);
    let home = goat2_pen_store::Home::open_dir_with(
        goat2_pen_store::ChannelTag::Release,
        &first.pen(),
        Some(first.path()),
    )
    .unwrap();
    let login_url = goat2_pen_store::mesh_file::MeshFile::load(&home)
        .unwrap()
        .unwrap()
        .set
        .compute_view()
        .account
        .map(|a| a.login_url);
    let _offline = login_url.as_deref().map(|url| {
        let port = url
            .strip_prefix("http://127.0.0.1:")
            .expect("synthetic loopback login");
        OfflineLogin::bind(&format!("127.0.0.1:{port}"))
    });
    if name == "joined" {
        let mut node = first;
        node.up(&[]);
        let m = Masker::new();
        let mut t = vec![m.json("adopt", &node.op(&json!({"op":"adopt"})))];
        t.push(m.json("adopt again", &node.op(&json!({"op":"adopt"}))));
        t.push(m.json("ls", &ls_view(&node.ls())));
        node.down();
        t.push(format!("files {:?}", home_files(&node)));
        assert_eq!(told(t), case["go_report"], "joined report");
        assert_eq!(json!(left(&node)), case["go_files"], "joined files");
        return;
    }
    let mint = case["mint"].as_str();
    let rewrites = case["rewrites"].as_array().unwrap();
    for (input, report_key, files_key) in [
        (seed, "go_report", "go_files"),
        (after_go, "go_after_rust_report", "go_after_rust_files"),
    ] {
        let started = now_ms();
        let mut node = Node::new("nodea");
        write_home(&node, &input);
        node.up(&[]);
        let m = Masker::new();
        let mut t = report(&node, &m, mint);
        for op in rewrites {
            t.push(m.json(&format!("{op}"), &account_view(&node.op(op), false)));
        }
        node.down();
        t.push(format!("files {:?}", account_files(&node)));
        assert_eq!(told(t), case[report_key], "{name}: {report_key}");
        let left = left(&node);
        assert_eq!(
            json!(masked_files(left.clone())),
            case[files_key],
            "{name}: {files_key}"
        );
        if files_key == "go_files" {
            // Go then opened these files of Rust's, and gave the "go_after_rust" answers from them.
            assert_eq!(
                json!(masked_files(left.clone())),
                case["rust_files"],
                "{name}"
            );
        }
        // The recorded files have no times in them. Rust keeps the times of requests and invites, and a grant
        // revoked again stays refused for four hours from then.
        let given = moved(&input, &relay.url, &recorded_url);
        for file in ["pending.json", "offers.json"] {
            let text = |files: &BTreeMap<String, Vec<u8>>| {
                files
                    .get(file)
                    .map(|b| String::from_utf8(b.clone()).unwrap())
            };
            assert_eq!(text(&left), text(&given), "{name}: {file} with its times");
        }
        if let Some(raw) = left.get("temp-web-revocations.json") {
            let v: Value = serde_json::from_slice(raw).unwrap();
            let grants = v["revokedGrants"].as_object().unwrap();
            assert!(!grants.is_empty());
            for until in grants.values() {
                let revoked = until.as_i64().unwrap() - 4 * 3_600_000;
                assert!((started..=now_ms()).contains(&revoked), "{name}: {until}");
            }
        }
    }
}

const FILES: [&str; 14] = [
    "account_state.json",
    "entitlement.token",
    "delete_intent.json",
    "account-signed-out",
    "account-deleted.hold",
    "pending.json",
    "forgets.json",
    "account-room-state.json",
    "temp-web-revocations.json",
    "offers.json",
    "joined.json",
    "signout.pending",
    "login-starts.json",
    "vouches.json",
];
fn account_files(n: &Node) -> Vec<String> {
    FILES
        .iter()
        .filter(|f| n.pen().join(f).is_file())
        .map(|f| (*f).to_owned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[test]
fn signed_in_founder_files() {
    restored_case("a signed-in founder");
}
#[test]
fn signed_out_files() {
    restored_case("a signed-out node");
}
#[test]
fn deleted_and_deleting_files() {
    restored_case("a deleted account");
    restored_case("a deletion the service did not answer");
}
#[test]
fn joined_mesh_is_adopted() {
    restored_case("joined");
}
