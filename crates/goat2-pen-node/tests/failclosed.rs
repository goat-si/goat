//! D7a: the start refusal before any lock, write or socket, the transition check of the single mesh writer, Go's rule
//! for a save that fails, the admission gate, and the fail-closed state (only `status` with the reason, `stop` and
//! `impl.yield`).
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use goat2_pen_node::runtime::{AdmitError, CloseWhy, CommitError, Live};
use goat2_pen_node::{Daemon, StopReason, preflight};
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_LOCK, TYPE_NAME};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::account_state::{ACCOUNT_STATE_FILE, PRESENCE_FILES};

fn listing(dir: &std::path::Path) -> Vec<(String, Vec<u8>, u32)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let p = e.path();
            let body = if p.is_file() {
                std::fs::read(&p).unwrap()
            } else {
                Vec::new()
            };
            (
                e.file_name().to_string_lossy().into_owned(),
                body,
                e.metadata().unwrap().permissions().mode(),
            )
        })
        .collect();
    v.sort();
    v
}

#[test]
fn unsupported_homes_are_refused_before_anything_is_touched() {
    let mut cases: Vec<(&str, &[u8])> = PRESENCE_FILES
        .iter()
        .map(|f| (*f, b"x".as_slice()))
        .collect();
    cases.push((ACCOUNT_STATE_FILE, b"{\"accountId\":\"acct-1\"}"));
    for (file, body) in cases {
        let s = scratch(&[]);
        std::fs::write(s.path(file), body).unwrap();
        let before = listing(s.home.dir());
        let e = preflight(ChannelTag::Release, s.home.dir()).unwrap_err();
        assert!(
            e.starts_with(&format!("{file}: ")) && e.contains("run the Go goat2-pen on this home"),
            "{e}"
        );
        let e = Daemon::new(s.options()).unwrap_err().to_string();
        assert!(e.starts_with(&format!("{file}: ")), "{e}");
        assert_eq!(
            listing(s.home.dir()),
            before,
            "{file}: nothing created, written or restricted"
        );
        assert!(!s.path("daemon.lock").exists() && !s.sock().exists());
    }
    // a signed-out account file is honoured
    let s = scratch(&[]);
    std::fs::write(s.path(ACCOUNT_STATE_FILE), b"{\"accountId\":\"\"}").unwrap();
    preflight(ChannelTag::Release, s.home.dir()).unwrap();
}

fn rename<'a>(
    s: &'a Scratch,
    name: &'static str,
) -> impl FnOnce(&mut goat2_pen_store::mesh_file::MeshFile) -> Result<(), String> + 'a {
    move |m| {
        let f = RecordFields {
            name: name.into(),
            subject: s.id.sign_pub_b64(),
            ..RecordFields::default()
        };
        m.set
            .append(&s.id, TYPE_NAME, 1_700_000_000_001, &f)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// The names in mesh.json as a fresh load sees them.
fn names_on_disk(s: &Scratch) -> Vec<String> {
    let m = goat2_pen_store::mesh_file::MeshFile::load(&s.home)
        .unwrap()
        .unwrap();
    m.set
        .compute_view()
        .members
        .values()
        .map(|m| m.name.clone())
        .collect()
}

#[tokio::test]
async fn the_mesh_writer_checks_d7a_and_keeps_unsaved_changes() {
    let s = scratch(&[]);
    let mut o = s.options();
    o.housekeeping_every = Duration::from_millis(50);
    let d = start(&s, o, &[]).await;
    let mut w = Client::connect(&s.sock()).await;
    w.send(b"{\"op\":\"watch\"}\n").await;
    assert_eq!(w.json().await["members"][0]["name"], "node-a");
    // an admitted handle the next view no longer keeps is closed before the commit returns
    let closed = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&closed);
    d.core
        .admit(Live {
            keep: Box::new(|v| v.members.values().all(|m| m.name != "node-b")),
            close: Box::new(move |why| sink.lock().unwrap().push(why)),
        })
        .unwrap();
    let c = d.core.commit_mesh(rename(&s, "node-b")).unwrap();
    assert_eq!(c.save_error, None);
    assert_eq!(*closed.lock().unwrap(), vec![CloseWhy::NotMember]);
    assert_eq!(w.json().await["members"][0]["name"], "node-b");
    assert_eq!(names_on_disk(&s), vec!["node-b".to_owned()]);
    // a refused writer change changes nothing
    assert_eq!(
        d.core
            .commit_mesh(|_| Err::<(), _>("no".into()))
            .unwrap_err(),
        CommitError::Rejected("no".into())
    );
    // a save that fails keeps the change in memory, published, and says so; the retry writes it later
    let dir = s.home.dir().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let c = d.core.commit_mesh(rename(&s, "node-c")).unwrap();
    assert!(c.save_error.is_some());
    assert_eq!(
        names_on_disk(&s),
        vec!["node-b".to_owned()],
        "not on disk yet"
    );
    assert_eq!(w.json().await["members"][0]["name"], "node-c");
    let ls: serde_json::Value =
        serde_json::from_slice(&call(&s.sock(), b"{\"op\":\"ls\"}\n").await).unwrap();
    assert!(ls["saveError"].as_str().is_some_and(|e| !e.is_empty()));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    until(|| d.core.save_error().is_empty()).await;
    assert_eq!(names_on_disk(&s), vec!["node-c".to_owned()]);
    // a transition that locks the mesh is not committed and fails the node closed
    let before = std::fs::read(s.path("mesh.json")).unwrap();
    let lock = |m: &mut goat2_pen_store::mesh_file::MeshFile| {
        let f = RecordFields {
            on: true,
            ..RecordFields::default()
        };
        m.set
            .append(&s.id, TYPE_LOCK, 1_700_000_000_002, &f)
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    match d.core.commit_mesh(lock) {
        Err(CommitError::Refused(r)) => assert_eq!(r.reason, "the mesh is locked"),
        other => panic!("{other:?}"),
    }
    assert_eq!(std::fs::read(s.path("mesh.json")).unwrap(), before);
    assert!(!d.core.view().explicit_lock);
    assert!(d.core.fail_closed().is_some());
    assert!(matches!(
        d.core.commit_mesh(rename(&s, "node-d")),
        Err(CommitError::FailedClosed(_))
    ));
    assert!(
        w.line().await.is_empty(),
        "watch streams end in the fail-closed state"
    );
}

#[tokio::test]
async fn a_signout_request_fails_the_node_closed() {
    let s = scratch(&["https://relay.example"]);
    let mut o = s.options();
    o.signout_every = Duration::from_millis(20);
    let d = start(&s, o, &[]).await;
    let mut snap = Client::connect(&s.sock()).await;
    snap.send(b"{\"op\":\"watch.snapshot\"}\n").await;
    assert!(!snap.line().await.is_empty());
    let closed = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&closed);
    d.core
        .admit(Live {
            keep: Box::new(|_| true),
            close: Box::new(move |why| {
                assert!(matches!(why, CloseWhy::FailClosed(_)));
                n.fetch_add(1, Ordering::SeqCst);
            }),
        })
        .unwrap();
    std::fs::write(s.path("signout.pending"), b"1\n").unwrap();
    until(|| d.core.fail_closed().is_some()).await;
    assert_eq!(
        closed.load(Ordering::SeqCst),
        1,
        "admitted handles are closed"
    );
    loop {
        if snap.line().await.is_empty() {
            break;
        }
    }
    let admit = d.core.admit(Live {
        keep: Box::new(|_| true),
        close: Box::new(|_| {}),
    });
    assert!(matches!(admit, Err(AdmitError::FailClosed(_))));
    let st: serde_json::Value =
        serde_json::from_slice(&call(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert_eq!(st["uplink"], "fail-closed");
    assert!(
        st["failClosed"]
            .as_str()
            .unwrap()
            .starts_with("signout.pending")
    );
    assert_eq!(
        st["relays"],
        serde_json::json!([]),
        "a fail-closed node lists no relay (as Go's non-gate halts)"
    );
    let refused = call(&s.sock(), b"{\"op\":\"ls\"}\n").await;
    assert!(
        refused.starts_with(b"{\"error\":\"this node failed closed: signout.pending"),
        "{}",
        String::from_utf8_lossy(&refused)
    );
    assert!(
        call_verified(&s.sock(), b"{\"op\":\"bogus\"}\n")
            .await
            .starts_with(b"{\"error\":\"this node failed closed")
    );
    assert_eq!(call(&s.sock(), b"{\"op\":\"bogus\"}\n").await, UNVERIFIED);
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"impl.yield\"}\n").await,
        b"{\"t\":\"yielding\"}\n"
    );
    assert_eq!(
        tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap(),
        Ok(StopReason::Yielded)
    );
    assert!(!s.path("down").exists());
}

#[tokio::test]
async fn shutdown_closes_admitted_handles() {
    let s = scratch(&[]);
    let d = start(&s, s.options(), &[]).await;
    let why = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&why);
    d.core
        .admit(Live {
            keep: Box::new(|_| true),
            close: Box::new(move |w| *sink.lock().unwrap() = Some(w)),
        })
        .unwrap();
    assert!(matches!(
        d.core.admit(Live {
            keep: Box::new(|_| false),
            close: Box::new(|_| {})
        }),
        Err(AdmitError::NotMember)
    ));
    d.core.stop(StopReason::Signal);
    assert_eq!(
        tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap(),
        Ok(StopReason::Signal)
    );
    assert_eq!(*why.lock().unwrap(), Some(CloseWhy::Shutdown));
}
