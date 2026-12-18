//! Store tests (`push_durability_test.go`, `push_internal_test.go`, the store cases of `push_test.go`): flush and
//! write failures injected into the journal and the dedupe file, then a second service started from a copy of the files
//! exactly as they are on disk; corruption; and the file formats Go writes and reads.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use super::testutil::{FakeProvider, ManualClock, b64};
use super::*;
use crate::extensions::push::provider::{PUSH_KIND_NEEDS_YOU, PUSH_PLATFORM_IOS, PushProvider};

const DURABLE_ACCOUNT: &str = "acct_durable";

fn injected() -> std::io::Error {
    std::io::Error::other("injected I/O failure")
}

fn durable_store(path: &Path, compact_every: usize, clock: Arc<ManualClock>) -> PushService {
    let mut cfg = PushConfig {
        store_path: Some(path.to_path_buf()),
        compact_every,
        clock,
        ..PushConfig::default()
    };
    cfg.providers.insert(
        PUSH_PLATFORM_IOS.into(),
        FakeProvider::new() as Arc<dyn PushProvider>,
    );
    PushService::new(cfg).expect("durable store")
}

/// Starts a second service on a copy of the store's files as they are on disk now.
fn restart_from_disk(path: &Path, tmp: &Path, clock: Arc<ManualClock>) -> PushService {
    let dst = tmp.join("push.json");
    for suffix in ["", ".journal", ".seen"] {
        let src = PathBuf::from(format!("{}{suffix}", path.display()));
        match std::fs::read(&src) {
            Ok(b) => std::fs::write(format!("{}{suffix}", dst.display()), b).unwrap(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("{e}"),
        }
    }
    durable_store(&dst, 1000, clock)
}

fn durable_register(p: &PushService, device: &str) -> Result<i64, RegistryError> {
    p.register(Registration {
        account: DURABLE_ACCOUNT.into(),
        device: device.into(),
        platform: "ios".into(),
        env: "production".into(),
        token: format!("tok-{device}"),
        owner: [0; 32],
        ts_ms: p.now_ms(),
    })
}

fn durable_notify(p: &PushService, event: &str) -> Result<PushNotifyResult, NotifyError> {
    p.notify(Notify {
        account: DURABLE_ACCOUNT.into(),
        event_id: event.into(),
        kind: PUSH_KIND_NEEDS_YOU.into(),
        ttl: DEFAULT_PUSH_NEEDS_YOU_TTL,
        host: [0; 32],
        ..Notify::default()
    })
}

#[track_caller]
fn want_notify(p: &PushService, event: &str, accepted: u64, duplicate: u64) {
    let res = durable_notify(p, event);
    match res {
        Ok(r) if r.accepted == accepted && r.duplicate == duplicate => {}
        other => {
            panic!("notify {event}: {other:?}; want accepted {accepted} duplicate {duplicate}")
        }
    }
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

/// Makes the next `n` flushes of the file at `path` fail.
fn fail_syncs(p: &PushService, path: PathBuf, n: i32) {
    let left = Arc::new(AtomicI32::new(n));
    p.set_hooks(move |h| {
        h.sync = Some(Arc::new(move |at: &Path, f: &std::fs::File| {
            if at == path && left.fetch_sub(1, Ordering::SeqCst) > 0 {
                return Err(injected());
            }
            f.sync_all()
        }));
    });
}

/// A journal append whose flush fails is refused and cut back to the last good record; the store keeps working and
/// the next change lands right after that record.
#[tokio::test]
async fn p3d_journal_flush_failure_rolls_back_to_the_last_good_record() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1000, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    let good = file_size(&p.journal_path());
    fail_syncs(&p, p.journal_path(), 1);
    assert_eq!(durable_register(&p, "dev-2"), Err(RegistryError::Store));
    assert_eq!(p.journal_state(), (good, false), "after the rollback");
    assert_eq!(file_size(&p.journal_path()), good);
    durable_register(&p, "dev-3").expect("register after the rollback");
    let (size, _) = p.journal_state();
    assert!(
        size > good && size == file_size(&p.journal_path()),
        "after the next append"
    );
    assert_eq!(p.stats().save_failures, 1);
    let q = restart_from_disk(&path, tmp.path(), clock);
    let has = |d| q.has_device(DURABLE_ACCOUNT, d);
    assert_eq!(
        (has("dev-1"), has("dev-2"), has("dev-3")),
        (true, false, true)
    );
}

/// When the rollback's flush fails too, the store refuses every later change until a restart, and the restart replays
/// every acknowledged change.
#[tokio::test]
async fn p3d_journal_rollback_failure_refuses_changes_until_restart() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1000, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    fail_syncs(&p, p.journal_path(), 2);
    assert_eq!(durable_register(&p, "dev-2"), Err(RegistryError::Store));
    assert!(
        p.journal_state().1,
        "a journal whose rollback flush failed is not marked broken"
    );
    assert_eq!(durable_register(&p, "dev-3"), Err(RegistryError::Store));
    let q = restart_from_disk(&path, tmp.path(), clock);
    assert!(q.has_device(DURABLE_ACCOUNT, "dev-1") && !q.has_device(DURABLE_ACCOUNT, "dev-3"));
}

/// Compaction writes the snapshot, then empties the journal. When flushing the emptied journal fails, the store must
/// not append at the old length: it refuses changes until a restart, which starts from the snapshot.
#[tokio::test]
async fn p3d_compaction_flush_failure_refuses_changes_until_restart() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1, clock.clone());
    let armed = Arc::new(AtomicBool::new(false));
    let (a1, a2) = (armed.clone(), armed);
    let (store, journal) = (path.clone(), p.journal_path());
    p.set_hooks(move |h| {
        h.write_atomic = Some(Arc::new(move |at: &Path, b: &[u8]| {
            let r = store::write_file_atomic(at, b);
            if r.is_ok() && at == store {
                a1.store(true, Ordering::SeqCst);
            }
            r
        }));
        h.sync = Some(Arc::new(move |at: &Path, f: &std::fs::File| {
            if at == journal && a2.swap(false, Ordering::SeqCst) {
                return Err(injected());
            }
            f.sync_all()
        }));
    });
    // The change itself is durable and applied before the compaction it triggers fails.
    durable_register(&p, "dev-1").unwrap();
    assert_eq!(p.journal_state(), (0, true), "after the failed flush");
    assert_eq!(file_size(&p.journal_path()), 0);
    assert_eq!(durable_register(&p, "dev-2"), Err(RegistryError::Store));
    let q = restart_from_disk(&path, tmp.path(), clock);
    assert!(q.has_device(DURABLE_ACCOUNT, "dev-1") && !q.has_device(DURABLE_ACCOUNT, "dev-2"));
}

/// A dedupe write whose flush fails refuses the notify and cuts the file back; the next notify is remembered, and after
/// a restart exactly the acknowledged events are duplicates.
#[tokio::test]
async fn p3d_seen_flush_failure_rolls_back_to_the_last_good_record() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1000, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    want_notify(&p, "ev-1", 1, 0);
    let good = file_size(&p.seen_path());
    fail_syncs(&p, p.seen_path(), 1);
    assert_eq!(
        durable_notify(&p, "ev-2").map(|_| ()),
        Err(NotifyError::Store)
    );
    assert_eq!(p.seen_state(), (good, false), "after the rollback");
    assert_eq!(file_size(&p.seen_path()), good);
    want_notify(&p, "ev-3", 1, 0);
    assert_eq!(file_size(&p.seen_path()), good + 24);
    let q = restart_from_disk(&path, tmp.path(), clock);
    want_notify(&q, "ev-1", 0, 1);
    want_notify(&q, "ev-3", 0, 1);
    want_notify(&q, "ev-2", 1, 0);
}

/// Compacting the dedupe file replaces it while the store holds it open; the rewritten file is reopened, the counters
/// match it, and the next record lands after it.
#[tokio::test]
async fn p3d_seen_compaction_replaces_the_open_dedupe_file() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1000, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    want_notify(&p, "ev-1", 1, 0);
    want_notify(&p, "ev-2", 1, 0);
    p.compact_seen_now().expect("compaction with the file open");
    assert_eq!(p.seen_detail(), (true, 48, 2));
    assert_eq!(file_size(&p.seen_path()), 48);
    want_notify(&p, "ev-3", 1, 0);
    assert_eq!(file_size(&p.seen_path()), 72);
    let q = restart_from_disk(&path, tmp.path(), clock);
    for ev in ["ev-1", "ev-2", "ev-3"] {
        want_notify(&q, ev, 0, 1);
    }
}

/// A dedupe compaction whose write fails before the replace leaves the old file intact; the next notify reopens it,
/// and a restart still remembers every acknowledged event.
#[tokio::test]
async fn p3d_seen_compaction_write_failure_keeps_the_old_file() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1000, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    want_notify(&p, "ev-1", 1, 0);
    let before = std::fs::read(p.seen_path()).unwrap();
    let seen = p.seen_path();
    p.set_hooks(move |h| {
        h.write_atomic = Some(Arc::new(move |at: &Path, b: &[u8]| {
            if at == seen {
                return Err(injected());
            }
            store::write_file_atomic(at, b)
        }));
    });
    let err = p
        .compact_seen_now()
        .expect_err("compaction whose write failed");
    assert_eq!(err.to_string(), "injected I/O failure");
    assert_eq!(
        std::fs::read(p.seen_path()).unwrap(),
        before,
        "the dedupe file changed after a failed compaction"
    );
    want_notify(&p, "ev-2", 1, 0);
    let q = restart_from_disk(&path, tmp.path(), clock);
    want_notify(&q, "ev-1", 0, 1);
    want_notify(&q, "ev-2", 0, 1);
}

/// P1-2 (1): after a reopen failure leaves no dedupe file open, notify reopens it lazily instead of refusing forever,
/// and the events it then remembers survive a restart.
#[tokio::test]
async fn p3d_seen_reopen_failure_recovers_lazily() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let p = durable_store(&path, 1, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    let left = Arc::new(AtomicI32::new(2));
    p.set_hooks(move |h| {
        h.open_seen = Some(Arc::new(move |at: &Path| {
            if left.fetch_sub(1, Ordering::SeqCst) > 0 {
                return Err(std::io::Error::other("simulated transient EMFILE"));
            }
            store::open_store_file(at)
        }));
    });
    assert!(
        p.compact_seen_now().is_err(),
        "the reopen inside compaction fails"
    );
    assert!(
        !p.seen_detail().0,
        "no dedupe file open after the failed reopen"
    );
    assert_eq!(
        durable_notify(&p, "ev-during-outage").map(|_| ()),
        Err(NotifyError::Store)
    );
    want_notify(&p, "ev-recovered-1", 1, 0);
    p.close().await.unwrap();
    let q = durable_store(&path, 1000, clock);
    want_notify(&q, "ev-recovered-1", 0, 1);
}

/// R2 P1: a corrupt journal line followed by more entries is refused; a torn last line (a crash mid-append) is not.
#[tokio::test]
async fn p3d_journal_interior_corruption_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let journal = dir.path().join("push.json.journal");
    let good = r#"{"op":"del","accountId":"acct_push_1","deviceId":"d1","lastTsMs":5,"untilMs":1}"#;
    std::fs::write(&journal, format!("{{\"op\":\"put\",\"acc\n{good}\n")).unwrap();
    let err = PushService::new(PushConfig {
        store_path: Some(path.clone()),
        ..PushConfig::default()
    })
    .expect_err("journal with a corrupt interior line accepted");
    assert_eq!(
        err.to_string(),
        format!("relayserver: push journal {} is corrupt", journal.display())
    );
    std::fs::write(&journal, format!("{good}\n{{\"op\":\"pu")).unwrap();
    let p = PushService::new(PushConfig {
        store_path: Some(path),
        ..PushConfig::default()
    })
    .expect("torn tail refused");
    p.close().await.unwrap();
    assert_eq!(
        file_size(&journal),
        0,
        "start-up folded the journal into the snapshot"
    );
}

#[tokio::test]
async fn p3d_store_start_errors_match_go() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    std::fs::write(&path, r#"{"v":2,"devices":[],"tombstones":[]}"#).unwrap();
    let err = PushService::new(PushConfig {
        store_path: Some(path.clone()),
        ..PushConfig::default()
    })
    .err()
    .unwrap();
    assert_eq!(
        err.to_string(),
        "relayserver: push store version 2 not supported"
    );
    std::fs::write(&path, r#"{"devices":[]}"#).unwrap();
    let err = PushService::new(PushConfig {
        store_path: Some(path.clone()),
        ..PushConfig::default()
    })
    .err()
    .unwrap();
    assert_eq!(
        err.to_string(),
        "relayserver: push store version 0 not supported"
    );
    std::fs::write(&path, r#"{"v":1,"devices":{}}"#).unwrap();
    let err = PushService::new(PushConfig {
        store_path: Some(path.clone()),
        ..PushConfig::default()
    })
    .err()
    .unwrap();
    assert_eq!(
        err.to_string(),
        format!(
            "relayserver: push store {} is not valid JSON",
            path.display()
        )
    );
    std::fs::remove_file(&path).unwrap();
    // A sparse file one byte past the bound: nothing written, but start-up still reads it to the limit.
    std::fs::File::create(dir.path().join("push.json.seen"))
        .unwrap()
        .set_len((256 << 20) + 1)
        .unwrap();
    let err = PushService::new(PushConfig {
        store_path: Some(path.clone()),
        ..PushConfig::default()
    })
    .err()
    .unwrap();
    assert_eq!(
        err.to_string(),
        format!(
            "relayserver: push store {}: relayserver: push dedupe file: file too large",
            path.display()
        )
    );
}

/// The snapshot, journal and dedupe records are byte for byte what Go writes, and Go's files load.
#[tokio::test]
async fn p3d_store_files_match_gos_formats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let clock = ManualClock::new();
    let now = clock.now_ms();
    let p = durable_store(&path, 1000, clock.clone());
    durable_register(&p, "dev-1").unwrap();
    durable_register(&p, "dev-2").unwrap();
    p.unregister(DURABLE_ACCOUNT, "dev-2", &[0; 32], now + 1)
        .unwrap();
    let owner = b64(&[0; 32]);
    let journal = std::fs::read_to_string(p.journal_path()).unwrap();
    let until = now + 660_000;
    assert_eq!(
        journal,
        format!(
            "{{\"op\":\"put\",\"accountId\":\"acct_durable\",\"deviceId\":\"dev-1\",\"platform\":\"ios\",\"environment\":\"production\",\"pushToken\":\"tok-dev-1\",\"signPub\":\"{owner}\",\"lastTsMs\":{now},\"registeredAtMs\":{now}}}\n\
             {{\"op\":\"put\",\"accountId\":\"acct_durable\",\"deviceId\":\"dev-2\",\"platform\":\"ios\",\"environment\":\"production\",\"pushToken\":\"tok-dev-2\",\"signPub\":\"{owner}\",\"lastTsMs\":{now},\"registeredAtMs\":{now}}}\n\
             {{\"op\":\"del\",\"accountId\":\"acct_durable\",\"deviceId\":\"dev-2\",\"lastTsMs\":{},\"untilMs\":{until}}}\n",
            now + 1
        )
    );
    want_notify(&p, "ev-1", 1, 0);
    let seen = std::fs::read(p.seen_path()).unwrap();
    assert_eq!(seen.len(), 24);
    assert_eq!(
        seen[..16],
        notify::dedupe_key(DURABLE_ACCOUNT, "ev-1", "dev-1")
    );
    assert_eq!(
        seen[16..],
        (until as u64).to_be_bytes(),
        "expiry in Unix ms, big-endian"
    );
    p.close().await.unwrap();
    let snap = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        snap,
        format!(
            "{{\"v\":1,\"devices\":[{{\"accountId\":\"acct_durable\",\"deviceId\":\"dev-1\",\"platform\":\"ios\",\"environment\":\"production\",\"pushToken\":\"tok-dev-1\",\"signPub\":\"{owner}\",\"lastTsMs\":{now},\"registeredAtMs\":{now}}}],\"tombstones\":[{{\"accountId\":\"acct_durable\",\"deviceId\":\"dev-2\",\"lastTsMs\":{},\"untilMs\":{until}}}]}}",
            now + 1
        )
    );

    // Go's decoder reads member names case-insensitively, ignores unknown members, and skips entries that fail
    // validation; a journal line replays over the snapshot.
    let dir2 = tempfile::tempdir().unwrap();
    let path2 = dir2.path().join("push.json");
    let snap = format!(
        "{{\"v\":1,\"extra\":true,\"Devices\":[{{\"AccountID\":\"acct_durable\",\"deviceId\":\"dev-1\",\"platform\":\"ios\",\"environment\":\"production\",\"pushToken\":\"tok\",\"signPub\":\"{owner}\",\"lastTsMs\":{now}}},\
         {{\"accountId\":\"acct_durable\",\"deviceId\":\"bad id\",\"platform\":\"ios\",\"environment\":\"production\",\"pushToken\":\"tok\",\"signPub\":\"{owner}\"}},\
         {{\"accountId\":\"acct_durable\",\"deviceId\":\"dev-3\",\"platform\":\"ios\",\"environment\":\"production\",\"pushToken\":\"tok\",\"signPub\":\"short\"}}],\
         \"tombstones\":[{{\"accountId\":\"acct_durable\",\"deviceId\":\"dev-9\",\"lastTsMs\":{now},\"untilMs\":{until}}},{{\"accountId\":\"acct_durable\",\"deviceId\":\"dev-8\",\"lastTsMs\":1,\"untilMs\":1}}]}}"
    );
    std::fs::write(&path2, snap).unwrap();
    std::fs::write(
        dir2.path().join("push.json.journal"),
        format!("{{\"op\":\"put\",\"accountId\":\"acct_durable\",\"deviceId\":\"dev-4\",\"platform\":\"android\",\"environment\":\"sandbox\",\"pushToken\":\"fcm:x\",\"signPub\":\"{owner}\",\"lastTsMs\":{now}}}\n{{\"op\":\"noop\"}}\n"),
    )
    .unwrap();
    let q = durable_store(&path2, 1000, clock);
    let has = |d| q.has_device(DURABLE_ACCOUNT, d);
    assert_eq!(
        (has("dev-1"), has("bad id"), has("dev-3"), has("dev-4")),
        (true, false, false, true)
    );
    assert_eq!(q.stats().registered, 2);
    // The live tombstone refuses an old register; the expired one was dropped.
    let old = |d: &str| Registration {
        account: DURABLE_ACCOUNT.into(),
        device: d.into(),
        platform: "ios".into(),
        env: "production".into(),
        token: "tok".into(),
        owner: [1; 32],
        ts_ms: now,
    };
    assert_eq!(q.register(old("dev-9")), Err(RegistryError::Stale));
    q.register(old("dev-8"))
        .expect("an expired tombstone was kept");
}
