//! D7a for lane P1-B: a home that holds account or deletion state the Rust daemon cannot honour yet is refused by a
//! read-only probe (nothing created, locked or written), naming the file; negative controls start; and a transition
//! (a merge, or a save whose disk union brings in another process's records) that would bind an account or lock the
//! mesh is refused before it is committed or written. Also the saved `pq-require` marker.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use goat2_pen_proto::login::login_kid;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{
    self, Account, Card, LoginKey, Record, RecordFields, TYPE_ACCOUNT, TYPE_LOCK, TYPE_REVOKE,
};
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_store::account_state::{check_home, check_merge, check_view};
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_store::pq_marker::marker_applies;
use goat2_pen_store::{ChannelTag, Home};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn fixture(name: &str) -> PathBuf {
    repo()
        .join("pen/conformance-vectors/host/testdata/state")
        .join(name)
}

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("p1b-d7a")
        .join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).expect("scratch");
    d
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("mkdir");
    for e in fs::read_dir(src).expect("read_dir") {
        let e = e.expect("entry");
        fs::copy(e.path(), dst.join(e.file_name())).expect("copy");
    }
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .expect("read_dir")
        .map(|e| e.expect("entry"))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn every_d7a_fixture_is_refused_naming_its_file_and_controls_start() {
    let cases: &[(&str, Option<&str>)] = &[
        ("d7a-account-state", Some("account_state.json")),
        ("d7a-entitlement-token", Some("entitlement.token")),
        ("d7a-login-json", Some("login.json")),
        ("d7a-account-signed-out", Some("account-signed-out")),
        ("d7a-signout-pending", Some("signout.pending")),
        ("d7a-delete_intent-json", Some("delete_intent.json")),
        ("d7a-account-deleted-hold", Some("account-deleted.hold")),
        (
            "d7a-account-room-state-json",
            Some("account-room-state.json"),
        ),
        ("d7a-account-room-key-json", Some("account-room-key.json")),
        (
            "d7a-temp-web-revocations-json",
            Some("temp-web-revocations.json"),
        ),
        ("d7a-pending", Some("pending.json")),
        ("d7a-joined-bound", Some("joined.json")),
        ("d7a-mesh-bound", Some("mesh.json")),
        ("d7a-mesh-locked", Some("mesh.json")),
        ("d7a-ok-account-state-empty", None),
        ("d7a-ok-pending-empty", None),
        ("d7a-ok-mesh-unbound", None),
        ("d7a-ok-mesh-unlocked", None),
        ("d7a-ok-owner-account-id", None),
        ("solo-v1", None),
        ("shared-v2", None),
    ];
    let root = scratch("fixtures");
    for (name, want) in cases {
        let dir = root.join(name);
        copy_dir(&fixture(name), &dir);
        let before = snapshot(&dir);
        let got = check_home(&dir, ChannelTag::Release);
        assert_eq!(
            got.as_ref().err().map(|r| r.file.as_str()),
            *want,
            "{name}: {got:?}"
        );
        assert_eq!(
            snapshot(&dir),
            before,
            "{name}: the probe changed the folder (it must not lock, create or write)"
        );
    }
    // An unreadable hold counts as held, as Go fails closed (a folder in its place cannot be read as a file).
    let dir = root.join("hold-unreadable");
    copy_dir(&fixture("solo-v1"), &dir);
    fs::create_dir(dir.join("account-deleted.hold")).expect("mkdir");
    assert_eq!(
        check_home(&dir, ChannelTag::Release).err().map(|r| r.file),
        Some("account-deleted.hold".to_owned())
    );
    // A malformed conditional file is refused by name rather than read as absent.
    let dir = root.join("pending-malformed");
    copy_dir(&fixture("solo-v1"), &dir);
    fs::write(dir.join("pending.json"), b"{\"pending\": 7}").expect("write");
    assert_eq!(
        check_home(&dir, ChannelTag::Release).err().map(|r| r.file),
        Some("pending.json".to_owned())
    );
    // A probe of a folder that does not exist creates nothing.
    let missing = root.join("missing");
    assert!(check_home(&missing, ChannelTag::Release).is_ok());
    assert!(!missing.exists());
}

fn bind() -> Account {
    let pub_key = [7u8; 32];
    Account {
        login_url: "https://login.example".into(),
        login_key: LoginKey {
            kid: login_kid(&pub_key),
            pub_key: b64::encode(&pub_key),
        },
        sub: "sub-1".into(),
        ..Account::default()
    }
}

#[test]
fn transitions_that_bind_or_lock_are_refused_before_commit() {
    let root = scratch("transitions");
    let dir = root.join("home");
    copy_dir(&fixture("solo-v1"), &dir);
    let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
    let me = home.load_identity().expect("identity").expect("present");
    let mut m = MeshFile::load(&home).expect("load").expect("mesh");
    m.set.self_key = me.sign_pub_b64();
    check_view(m.set.view()).expect("the fixture mesh is clean");

    // A sync batch carrying a binding and a revoke: refused whole, and the set is untouched.
    let mut other = m.set.clone();
    let binding = other
        .append(
            &me,
            TYPE_ACCOUNT,
            1_800_000_000_000,
            &RecordFields {
                bind: Some(bind()),
                ..RecordFields::default()
            },
        )
        .expect("bind");
    let peer = m
        .set
        .view()
        .sorted_members()
        .iter()
        .find(|x| x.sign_pub != me.sign_pub_b64())
        .expect("peer")
        .sign_pub
        .clone();
    let revoke = other
        .append(
            &me,
            TYPE_REVOKE,
            1_800_000_000_001,
            &RecordFields {
                subjects: Some(vec![peer]),
                compromised: false,
                ..RecordFields::default()
            },
        )
        .expect("revoke");
    let before: Vec<Record> = m.set.records();
    let refusal = check_merge(&m.set, &[binding.clone(), revoke]).expect_err("refused");
    assert_eq!(refusal.file, "mesh");
    assert_eq!(m.set.records(), before, "nothing was merged");

    // A lock that another process wrote to mesh.json meanwhile: this clean set's save sees the union and refuses.
    let mut writer = MeshFile::load(&home).expect("load").expect("mesh");
    writer.set.self_key = me.sign_pub_b64();
    writer
        .set
        .append(
            &me,
            TYPE_LOCK,
            1_800_000_000_002,
            &RecordFields {
                on: true,
                ..RecordFields::default()
            },
        )
        .expect("lock");
    writer.save(&home).expect("the other writer saves");
    let on_disk = fs::read(dir.join("mesh.json")).expect("read");
    let guard = |v: &goat2_pen_proto::mesh::View| check_view(v).map_err(|r| r.to_string());
    let err = m
        .save_file(&home, "mesh.json", Some(&guard))
        .expect_err("the union locks the mesh");
    assert!(err.to_string().contains("locked"), "{err}");
    assert_eq!(
        fs::read(dir.join("mesh.json")).expect("read"),
        on_disk,
        "a refused save writes nothing"
    );
    // Without another writer, the same guard lets a clean save through.
    let fresh = root.join("fresh");
    copy_dir(&fixture("solo-v1"), &fresh);
    let fresh_home = Home::open_dir_with(ChannelTag::Release, &fresh, None).expect("open");
    let mut clean = MeshFile::load(&fresh_home).expect("load").expect("mesh");
    // The guard judges exactly what the next load of the file gives (its admission checks included).
    let seen = std::cell::RefCell::new(None);
    let capture = |v: &goat2_pen_proto::mesh::View| {
        *seen.borrow_mut() = Some(v.clone());
        check_view(v).map_err(|r| r.to_string())
    };
    clean
        .save_file(&fresh_home, "mesh.json", Some(&capture))
        .expect("clean save passes");
    let mut reloaded = MeshFile::load(&fresh_home).expect("load").expect("mesh");
    assert_eq!(
        seen.borrow().as_ref(),
        Some(reloaded.set.view()),
        "the guard saw the reloaded view"
    );
}

#[test]
fn a_home_is_private_to_its_owner() {
    // Unix: 0700 folder, 0600 files. Windows: one protected ACE for this user, inherited by the files.
    let dir = scratch("private").join("home");
    let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
    home.ensure_identity().expect("identity");
    home.save_pq_require().expect("marker");
    for p in [
        dir.clone(),
        dir.join("identity.json"),
        dir.join("pq-require"),
        dir.join("channel"),
    ] {
        assert!(
            goat2_pen_store::dirs::owner_only(&p).expect("inspect"),
            "{} grants others access",
            p.display()
        );
    }
}

/// A shared-epoch founder mesh with 15 lock-on records and a later lock-off whose hash sorts last among the 16 lock
/// records, so a resent lock takes a share place again and pushes the unlock out.
fn locked_by_replay() -> (RecordSet, Record) {
    let ch = ChannelTag::Release;
    for attempt in 0..2000i64 {
        let me =
            goat2_pen_proto::identity::PenIdentity::from_seeds([5; 32], [6; 32]).expect("identity");
        let card = Card::make(&me, ch, "-", "-", &b64::encode(&[1; 16]), "founder").expect("card");
        let f = RecordFields {
            card: Some(card),
            ..RecordFields::default()
        };
        let found = record::sign_v(
            record::EPOCH_SHARED,
            &me,
            ch,
            "-",
            "found",
            1,
            None,
            1_000,
            &f,
        )
        .expect("found");
        let mut set = RecordSet::new(ch, &record::mesh_id_of(&found));
        set.self_key = me.sign_pub_b64();
        set.merge(std::slice::from_ref(&found));
        let mut locks = Vec::new();
        for k in 0..15 {
            let on = RecordFields {
                on: true,
                ..RecordFields::default()
            };
            locks.push(set.append(&me, TYPE_LOCK, 2_000 + k, &on).expect("lock"));
        }
        let off = set
            .append(&me, TYPE_LOCK, 10_000 + attempt, &RecordFields::default())
            .expect("unlock");
        if locks.iter().all(|l| l.sum < off.sum) {
            let smallest = locks.iter().min_by_key(|l| l.sum).expect("locks").clone();
            return (set, Record::new(smallest.body, smallest.sig));
        }
    }
    panic!("no unlock sorted last in 2000 attempts");
}

#[test]
fn a_replay_that_only_drops_records_is_judged_on_the_replayed_view() {
    let (mut set, resent) = locked_by_replay();
    assert!(!set.view().locked, "the unlock is in force");
    // Warm cache: the set's cached view stays unlocked after the replay, as Go's does; the guard must not trust it.
    assert!(
        check_merge(&set, std::slice::from_ref(&resent)).is_err(),
        "the replay re-locks the mesh"
    );
    let mut warm = set.clone();
    let merged = warm.merge(std::slice::from_ref(&resent));
    assert!(merged.added.is_empty());
    assert!(
        !warm.view().locked,
        "Go keeps the cached view after a drop-only merge (kept as Go does it)"
    );
    assert!(
        warm.compute_view().locked,
        "the replayed records are locked"
    );
    // Cold cache: the same answer.
    let mut cold = set.clone();
    cold.invalidate();
    assert!(check_merge(&cold, std::slice::from_ref(&resent)).is_err());
}

#[test]
fn pq_require_marker_as_go() {
    let dir = scratch("pq").join("home");
    let home = Home::open_dir_with(ChannelTag::Release, &dir, None).expect("open");
    assert!(!home.saved_pq_require());
    home.save_pq_require().expect("save");
    assert_eq!(
        fs::read(dir.join("pq-require")).expect("read"),
        b"require\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(dir.join("pq-require"))
                .expect("stat")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    assert!(home.saved_pq_require());
    fs::write(dir.join("pq-require"), b"  require \r\n").expect("write");
    assert!(home.saved_pq_require(), "trimmed");
    fs::write(dir.join("pq-require"), b"requires\n").expect("write");
    assert!(!home.saved_pq_require());
    // An explicit GOAT2_PEN_PQ wins, off included; only an empty one lets the marker apply.
    assert!(marker_applies("", true));
    assert!(!marker_applies("off", true));
    assert!(!marker_applies("prefer", true));
    assert!(!marker_applies("", false));
}
