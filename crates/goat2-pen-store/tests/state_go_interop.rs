//! T1 for lane P1-B: Go and Rust share a data home. Go-written homes are loaded and saved by Rust and stay
//! byte-for-byte what Go writes, and Rust reads from them what Go's `identity --json` and offline `ls --json` said;
//! Rust-written homes were loaded and saved by Go unchanged and read by Go's CLI; `state.lock` and `daemon.lock`
//! exclude another process both ways; and opening a home repairs, refuses and claims exactly where Go does.
//!
//! Go's side is recorded in `go_recorded/` (Go built at goat2 2b747c0bf5): `state_go_interop.json` holds what it wrote,
//! read and answered, and `rust_homes.json` the Rust-written homes it was given. The other process of the lock test makes
//! Go's system calls (`lock_peer`); it and Go excluded each other both ways when this was recorded.

mod lock_peer;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::bound::Subject;
use goat2_pen_proto::mesh::record::{Card, RecordFields, TYPE_ADMIT, TYPE_HOST_KEYS, TYPE_NAME};
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_store::config::Config;
use goat2_pen_store::forgets::{Forgets, PendingForget};
use goat2_pen_store::identity::IdentityFile;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::offers::{Invite, Offers};
use goat2_pen_store::pending::PendingBook;
use goat2_pen_store::{ChannelTag, Home, StoreError};
use serde_json::Value as Json;
use sha2::{Digest as _, Sha256};

fn recorded(file: &str) -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/go_recorded")
        .join(file);
    serde_json::from_slice(&fs::read(path).expect("read a recording")).expect("a recording")
}

fn text(v: &Json) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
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
    let go = &recorded("state_go_interop.json")["goHomes"];
    assert_eq!(go.as_object().expect("homes").len(), homes.len());
    for name in homes {
        let src = fixtures().join(&name);
        let rust = root.join(&name);
        copy_dir(&src, &rust);
        rust_rewrite(&rust);
        let (fixture, rewritten) = (files(&src), files(&rust));
        let go = &go[&name];
        let gohome: BTreeMap<String, Vec<u8>> = go["rewritten"]
            .as_object()
            .expect("Go's files")
            .iter()
            .map(|(file, wrote)| {
                let bytes = match wrote {
                    Json::Bool(true) => fixture[file].clone(),
                    Json::Array(entries) => {
                        let entries: Vec<&str> = entries.iter().map(text).collect();
                        format!("[{}]", entries.join(",")).into_bytes()
                    }
                    other => text(other).as_bytes().to_vec(),
                };
                (file.clone(), bytes)
            })
            .collect();
        // Rust writes what Go writes from the same input.
        let legacy = name == "legacy";
        assert_same_files(
            &rewritten,
            &gohome,
            &format!("{name}: Rust vs Go rewrite"),
            legacy,
        );
        // Where Go's own load and save leaves a file as it was, Rust's does too; the two full homes stay unchanged
        // whole. (Go itself rewrites some inputs: an empty pending list as null, an earlier-form offers book.)
        for (file, bytes) in &fixture {
            if gohome.get(file) == Some(bytes) {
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
        // Go said the same of the home before and after its rewrite; Rust reads that from its own.
        assert_reads_as_go(&name, &rust, text(&go["identity"]), {
            let ls = &go["ls"];
            if ls["ok"] == true {
                Some(text(&ls["stdout"]))
            } else {
                assert!(text(&ls["stderr"]).starts_with("pen: no mesh here yet;"));
                None
            }
        });
    }
}

/// Rust reads from the home what Go's `identity --json` and offline `ls --json` (None: no mesh) said of it.
fn assert_reads_as_go(name: &str, dir: &Path, identity: &str, ls: Option<&str>) {
    let home = Home::open_dir_with(ChannelTag::Release, dir, None).expect("open");
    let me = home.load_identity().expect("load").expect("identity");
    let ident = strictjson::parse(identity.as_bytes()).expect("identity json");
    assert_eq!(*get(&ident, "nodeId"), Value::str(me.node_id()), "{name}");
    assert_eq!(*get(&ident, "signPub"), Value::str(me.sign_pub_b64()));
    assert_eq!(*get(&ident, "noisePub"), Value::str(me.noise_pub_b64()));
    let mesh = MeshFile::load(&home).expect("load");
    let Some(ls) = ls else {
        assert!(mesh.is_none(), "{name}: Go saw no mesh");
        return;
    };
    let mut m = mesh.expect("mesh");
    let ls = strictjson::parse(ls.as_bytes()).expect("ls json");
    assert_eq!(*get(&ls, "meshId"), Value::str(&m.set.mesh_id), "{name}");
    assert_eq!(*get(&ls, "self"), Value::str(me.node_id()));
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
    assert_eq!(got, want, "{name}: Go's offline ls lists Rust's members");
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

/// A mesh.json with its signed bodies opened and every value that a new identity changes named by its first place, so
/// two homes made by the same steps read the same.
fn mesh_shape(mesh: &str) -> Json {
    fn open(v: &mut Json, names: &mut Vec<String>) {
        match v {
            Json::Object(m) => {
                for (k, v) in m {
                    open(v, names);
                    if k == "prev" {
                        // sorted by hash in the file
                        v.as_array_mut()
                            .expect("hashes")
                            .sort_by_key(ToString::to_string);
                    }
                }
            }
            Json::Array(a) => a.iter_mut().for_each(|v| open(v, names)),
            Json::String(s) => {
                let inner = goat2_pen_proto::mesh::b64::decode(s)
                    .and_then(|b| serde_json::from_slice::<Json>(&b).ok())
                    .filter(Json::is_object);
                if let Some(mut inner) = inner {
                    open(&mut inner, names);
                    *v = inner;
                } else if s.len() >= 22 && !s.contains(' ') {
                    let at = names.iter().position(|n| n == s).unwrap_or_else(|| {
                        names.push(s.clone());
                        names.len() - 1
                    });
                    *v = format!("value {at}").into();
                }
            }
            _ => {}
        }
    }
    let mut v: Json = serde_json::from_str(mesh).expect("mesh");
    let mut names: Vec<String> = v["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|r| {
            let body = goat2_pen_proto::mesh::b64::decode(text(&r["body"])).expect("body");
            goat2_pen_proto::mesh::record::hash_of(&body)
        })
        .collect();
    open(&mut v, &mut names);
    v
}

/// Go's load of a mesh.json checks the signature of every record and of every card in one; so does this, with the
/// signature library alone and none of the store's or the protocol crate's own checking. How many it checked.
fn verify_signatures(mesh: &str) -> Result<usize, String> {
    use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
    fn field(v: &Json, name: &str) -> Vec<u8> {
        goat2_pen_proto::mesh::b64::decode(text(&v[name])).expect("base64")
    }
    fn check(prefix: &str, signed: &Json, key: &str) -> Result<Json, String> {
        let raw = field(signed, "body");
        let body: Json = serde_json::from_slice(&raw).expect("a body");
        let key = VerifyingKey::from_bytes(&field(&body, key).try_into().expect("a key"))
            .map_err(|e| e.to_string())?;
        let message = [prefix.as_bytes(), &Sha256::digest(&raw)].concat();
        let sig = Signature::from_slice(&field(signed, "sig")).map_err(|e| e.to_string())?;
        key.verify(&message, &sig)
            .map_err(|e| format!("{body}: {e}"))?;
        Ok(body)
    }
    let mesh: Json = serde_json::from_str(mesh).expect("mesh");
    let mut checked = 0;
    for record in mesh["records"].as_array().expect("records") {
        let body = check("goat2-pen-mesh/1", record, "by")?;
        checked += 1;
        if body["card"].is_object() {
            check("goat2-pen-mesh/1 card", &body["card"], "signPub")?;
            checked += 1;
        }
    }
    Ok(checked)
}

/// mesh.json with one bit of its last signature changed.
fn forged(mesh: &str) -> String {
    let mut v: Json = serde_json::from_str(mesh).expect("mesh");
    let last = v["records"].as_array_mut().expect("records").last_mut();
    let sig = &mut last.expect("a record")["sig"];
    let mut bytes = goat2_pen_proto::mesh::b64::decode(text(sig)).expect("base64");
    bytes[0] ^= 1;
    *sig = goat2_pen_proto::mesh::b64::encode(&bytes).into();
    v.to_string()
}

#[test]
fn rust_homes_load_and_save_through_go_unchanged() {
    let root = scratch("rust-homes");
    let (homes, go) = (
        recorded("rust_homes.json"),
        &recorded("state_go_interop.json")["rustHomes"],
    );
    for version in [1, 2] {
        let name = format!("v{version}");
        // The Rust-written home Go loaded, saved unchanged and read: Rust still writes it so and reads what Go read.
        let given: BTreeMap<String, Vec<u8>> = homes[&name]
            .as_object()
            .expect("files")
            .iter()
            .map(|(file, t)| (file.clone(), text(t).as_bytes().to_vec()))
            .collect();
        let dir = root.join(format!("{name}-go"));
        drop(Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open"));
        for (file, bytes) in &given {
            fs::write(dir.join(file), bytes).expect("write");
        }
        rust_rewrite(&dir);
        assert_eq!(go[&name]["rewritten"], "unchanged");
        assert_same_files(&files(&dir), &given, &format!("{name}: rewrite"), false);
        let ls = text(&go[&name]["ls"]);
        assert_reads_as_go(&name, &dir, text(&go[&name]["identity"]), Some(ls));
        let members: Json = serde_json::from_str(ls).expect("ls json");
        assert!(members["members"].as_array().expect("members").len() >= 2);

        // A home Rust writes now is that home but for its keys, its nonce and what is made from them.
        let dir = root.join(&name);
        let (me, mesh_id) = rust_home(&dir, version);
        let mut fresh = files(&dir);
        let mut given = given;
        let mut take = |file: &str| {
            let one = |m: &mut BTreeMap<_, _>| String::from_utf8(m.remove(file).unwrap()).unwrap();
            (one(&mut fresh), one(&mut given))
        };
        let (mesh, go_mesh) = take("mesh.json");
        assert_eq!(mesh_shape(&mesh), mesh_shape(&go_mesh), "{name}: mesh.json");
        // The shape names signatures without checking them. A founding record and an admission each carry a card.
        let signatures = verify_signatures(&go_mesh).expect("the home Go loaded");
        let records = if version == 1 { 4 } else { 5 };
        assert_eq!(signatures, records + 2);
        assert_eq!(verify_signatures(&mesh), Ok(signatures), "{name}");
        assert!(verify_signatures(&forged(&mesh)).is_err());
        let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
        let loaded = MeshFile::load(&home).expect("load").expect("mesh");
        assert_eq!(loaded.set.len(), records, "{name}: every record loads");
        assert!(mesh.contains(&mesh_id));
        let (identity, go_identity) = take("identity.json");
        let seeds = |t: &str| {
            let v = strictjson::parse(t.as_bytes()).expect("identity.json");
            IdentityFile::from_value(&v).expect("seeds")
        };
        let new = seeds(&identity).identity().expect("identity");
        assert_eq!(new.node_id(), me.node_id());
        assert_eq!(
            identity
                .replace(&seeds(&identity).sign_seed, "S")
                .replace(&seeds(&identity).noise_priv, "N"),
            go_identity
                .replace(&seeds(&go_identity).sign_seed, "S")
                .replace(&seeds(&go_identity).noise_priv, "N"),
            "{name}: identity.json"
        );
        assert_same_files(&fresh, &given, &format!("{name}: a new Rust home"), false);
    }
}

#[test]
fn locks_exclude_another_process_both_ways() {
    if lock_peer::serve() {
        return;
    }
    let root = scratch("locks");
    const ME: &str = "locks_exclude_another_process_both_ways";
    let home = Home::open_dir_with(ChannelTag::Release, &root.join("home"), None).expect("open");
    for name in ["state.lock", "daemon.lock"] {
        let path = home.path(name);
        let peer_holds = lock_peer::Holder::hold(ME, &path);
        assert!(
            matches!(
                goat2_pen_store::lock::try_lock(&path),
                Err(StoreError::Locked)
            ),
            "{name}: the peer holds it"
        );
        peer_holds.release();
        let rust_holds =
            goat2_pen_store::lock::try_lock(&path).expect("free after the peer released");
        assert_eq!(
            lock_peer::try_lock(ME, &path),
            "busy",
            "{name}: Rust holds it"
        );
        drop(rust_holds);
        assert_eq!(
            lock_peer::try_lock(ME, &path),
            "got",
            "{name}: free after Rust released"
        );
    }
    let held = home.lock().expect("state lock");
    assert_eq!(lock_peer::try_lock(ME, &home.path("state.lock")), "busy");
    drop(held);
    let d = home.try_lock_daemon().expect("daemon lock");
    assert_eq!(lock_peer::try_lock(ME, &home.path("daemon.lock")), "busy");
    drop(d);
}

#[test]
fn opening_a_home_repairs_and_refuses_as_go_does() {
    let root = scratch("open");
    let go = &recorded("state_go_interop.json")["open"];
    // Opens `dir` (under the scratch folder) with Rust; the answer must be Go's, word for word.
    let opens = |channel: ChannelTag, dir: &str, users: Option<&Path>| {
        let asked = if channel == ChannelTag::Dev {
            format!("open dev:ROOT/{dir}")
        } else {
            format!("open ROOT/{dir}")
        };
        let said = match Home::open_dir_with(channel, &root.join(dir), users) {
            Ok(_) => "opened".to_owned(),
            Err(e) => format!("error: {e}")
                .replace(&*root.to_string_lossy(), "ROOT")
                .replace('\\', "/"),
        };
        assert_eq!(said, text(&go[&asked]), "{asked}");
        said == "opened"
    };
    // The other channel's default folder is refused before anything exists there.
    let users = root.join("user");
    fs::create_dir_all(&users).expect("user home");
    assert!(!opens(
        ChannelTag::Release,
        "user/.goat2-dev/pen",
        Some(&users)
    ));
    assert!(
        text(&go["open ROOT/user/.goat2-dev/pen"]).contains("other Pen 2 channel's default folder")
    );
    assert!(!users.join(".goat2-dev").exists(), "nothing was created");
    assert!(!opens(ChannelTag::Dev, "user/.goat2/pen", Some(&users)));
    assert!(!users.join(".goat2").exists());

    // A home of the other channel is refused; its own channel opens it.
    let dev_home = root.join("dev-home");
    assert!(opens(ChannelTag::Dev, "dev-home", None));
    assert_eq!(
        fs::read(dev_home.join("channel")).expect("marker"),
        b"dev\n"
    );
    assert!(!opens(ChannelTag::Release, "dev-home", None));
    assert!(opens(ChannelTag::Dev, "dev-home", None));

    // A node without a channel record outside the default folder is refused until marked.
    let unmarked = root.join("unmarked");
    fs::create_dir_all(&unmarked).expect("mkdir");
    fs::write(unmarked.join("identity.json"), b"{}").expect("identity");
    assert!(!opens(ChannelTag::Release, "unmarked", None));
    assert!(!unmarked.join("channel").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // An existing home open to others is repaired to 0700, as Go repaired this one.
        let dir = root.join("wide-go");
        fs::create_dir_all(&dir).expect("mkdir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(opens(ChannelTag::Release, "wide-go", None));
        assert_eq!(
            fs::metadata(&dir).expect("stat").permissions().mode() & 0o777,
            0o700
        );
        // A home that cannot be restricted (not ours to chmod) is an error, before anything is written.
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            let root_owned = Path::new("/");
            assert!(Home::open_dir_with(ChannelTag::Release, root_owned, None).is_err());
            assert!(text(&go["open /"]).starts_with("error:"));
            assert!(!root_owned.join("channel").exists());
        } else {
            eprintln!("NOT RUN: the cannot-restrict case needs a non-root user (running as root)");
        }
    }
}
