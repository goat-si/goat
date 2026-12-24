//! Erasing a deleted account's push registrations (Go's `push_erase_internal_test.go`): failed writes, crashes, registers
//! in flight and alerts already queued.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use super::testutil::{
    ACCT, BlockingProvider, Env, FakeProvider, IOS_TOKEN, ManualClock, ident, signed_reg, wait_for,
};
use super::*;
use crate::extensions::push::provider::{
    PUSH_KIND_BOT_REPLY, PUSH_KIND_NEEDS_YOU, PUSH_PLATFORM_IOS, PushProvider,
};

const OTHER: &str = "acct_other";

fn service(store: Option<&Path>, provider: Arc<dyn PushProvider>) -> PushService {
    let mut cfg = PushConfig {
        store_path: store.map(Path::to_path_buf),
        workers: 1,
        save_every: Duration::from_millis(1),
        clock: ManualClock::new(),
        ..PushConfig::default()
    };
    cfg.providers.insert(PUSH_PLATFORM_IOS.into(), provider);
    PushService::new(cfg).expect("push service")
}

fn stored(path: &Path) -> PushService {
    service(Some(path), FakeProvider::new())
}

fn reg(p: &PushService, account: &str, device: &str) -> Registration {
    Registration {
        account: account.into(),
        device: device.into(),
        platform: "ios".into(),
        env: "production".into(),
        token: format!("tok-{account}-{device}"),
        owner: [0; 32],
        ts_ms: p.now_ms(),
        erasures: p.erasures(),
    }
}

fn register(p: &PushService, account: &str, device: &str) {
    p.register(reg(p, account, device)).expect("register");
}

fn notify(p: &PushService, account: &str, event: &str, kind: &str) -> PushNotifyResult {
    p.notify(Notify {
        account: account.into(),
        event_id: event.into(),
        kind: kind.into(),
        ttl: DEFAULT_PUSH_NEEDS_YOU_TTL,
        host: [0; 32],
        ..Notify::default()
    })
    .expect("notify")
}

fn disk(path: &Path) -> String {
    let journal = PathBuf::from(format!("{}.journal", path.display()));
    std::fs::read_to_string(path).unwrap() + &std::fs::read_to_string(journal).unwrap()
}

/// Makes the next `n` flushes of the journal fail.
fn fail_syncs(p: &PushService, n: i32) {
    let (left, journal) = (AtomicI32::new(n), p.journal_path());
    p.set_hooks(move |h| {
        h.sync = Some(Arc::new(move |at: &Path, f: &std::fs::File| {
            if at == journal && left.fetch_sub(1, Ordering::SeqCst) > 0 {
                return Err(std::io::Error::other("injected I/O failure"));
            }
            f.sync_all()
        }));
    });
}

/// A second service on a copy of the store's files as they are on disk now.
fn restart(path: &Path, tmp: &Path) -> PushService {
    let dst = tmp.join("push.json");
    for suffix in ["", ".journal"] {
        std::fs::copy(
            format!("{}{suffix}", path.display()),
            format!("{}{suffix}", dst.display()),
        )
        .unwrap();
    }
    stored(&dst)
}

/// An unregistered device's token stays in the files until they are rewritten, so the erase rewrites them even though
/// memory holds nothing for the account.
#[tokio::test]
async fn erase_removes_tokens_of_earlier_unregisters() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let p = stored(&path);
    register(&p, ACCT, "dev-1");
    register(&p, OTHER, "dev-1");
    p.unregister(ACCT, "dev-1", &[0; 32], p.now_ms() + 1)
        .unwrap();
    assert!(disk(&path).contains("tok-acct_push_1-dev-1"), "test setup");
    p.erase_account(ACCT).unwrap();
    let left = disk(&path);
    assert!(!left.contains("tok-acct_push_1"), "token still on disk");
    assert!(
        left.contains("tok-acct_other-dev-1"),
        "other account's token"
    );
    assert!(p.has_device(OTHER, "dev-1"));
}

/// While the files cannot be rewritten every erase reports it, memory is already empty, and the background sweep
/// removes the token once writes work again.
#[tokio::test]
async fn erase_is_retried_until_the_store_is_rewritten() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let p = stored(&path);
    register(&p, ACCT, "dev-1");
    let failing = Arc::new(AtomicBool::new(true));
    let (flag, at_path) = (Arc::clone(&failing), path.clone());
    p.set_hooks(move |h| {
        h.write_atomic = Some(Arc::new(move |at: &Path, b: &[u8]| {
            if at == at_path && flag.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("injected I/O failure"));
            }
            store::write_file_atomic(at, b)
        }));
    });
    assert_eq!(p.erase_account(ACCT), Err(EraseUnsaved));
    assert_eq!(
        p.erase_account(ACCT),
        Err(EraseUnsaved),
        "a repeated event must not claim success"
    );
    assert!(!p.has_device(ACCT, "dev-1"));
    let q = restart(&path, tmp.path());
    assert!(!q.has_device(ACCT, "dev-1"), "restart before the retry");
    failing.store(false, Ordering::SeqCst);
    wait_for("the sweep retries the erase", || !p.shared.erase_pending()).await;
    assert!(!disk(&path).contains("tok-"), "token still on disk");
    p.close().await.unwrap();
}

/// A journal that refuses appends does not stop the erase: the rewrite alone removes the registration.
#[tokio::test]
async fn erase_works_with_a_broken_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let p = stored(&path);
    register(&p, ACCT, "dev-1");
    fail_syncs(&p, 2);
    let refused = p.register(reg(&p, ACCT, "dev-2"));
    assert_eq!(refused, Err(RegistryError::Store));
    p.erase_account(ACCT).unwrap();
    assert!(!disk(&path).contains("tok-"), "token still on disk");
}

/// The refused register's record could not be cut from the journal again, and memory holds nothing: the erase must
/// still rewrite the files, or a restart loads that record.
#[tokio::test]
async fn erase_rewrites_after_a_refused_register_stayed_in_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let p = stored(&path);
    fail_syncs(&p, 2);
    let refused = p.register(reg(&p, ACCT, "dev-1"));
    assert_eq!(refused, Err(RegistryError::Store));
    // Whether the record is still in the file after a failed cut is up to the disk; here it is.
    let record = "{\"op\":\"put\",\"pushToken\":\"tok-1\"}\n";
    std::fs::write(p.journal_path(), record).unwrap();
    p.erase_account(ACCT).unwrap();
    assert!(!disk(&path).contains("tok-"), "token still on disk");
}

/// Append and rewrite both fail with an empty journal: a repeated event must not claim success either.
#[tokio::test]
async fn erase_repeated_after_every_write_failed() {
    let dir = tempfile::tempdir().unwrap();
    let p = stored(&dir.path().join("push.json"));
    register(&p, ACCT, "dev-1");
    p.shared
        .compact_store(&mut lock(&p.shared.journal))
        .unwrap();
    fail_syncs(&p, 1);
    p.set_hooks(|h| {
        h.write_atomic = Some(Arc::new(|_: &Path, _: &[u8]| {
            Err(std::io::Error::other("injected I/O failure"))
        }));
    });
    assert_eq!(p.erase_account(ACCT), Err(EraseUnsaved));
    assert_eq!(p.erase_account(ACCT), Err(EraseUnsaved));
}

/// An erased registration leaves the usual tombstone, so an older signed register stays refused.
#[tokio::test]
async fn erase_leaves_replay_tombstones() {
    let p = service(None, FakeProvider::new());
    register(&p, ACCT, "dev-1");
    p.erase_account(ACCT).unwrap();
    let replayed = p.register(reg(&p, ACCT, "dev-1"));
    assert_eq!(replayed, Err(RegistryError::Stale));
}

/// A crash after the snapshot is replaced and before the journal is emptied replays the whole journal: the erase's own
/// entries keep the registrations gone.
#[tokio::test]
async fn erase_survives_a_crash_before_the_journal_is_emptied() {
    let (dir, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = dir.path().join("push.json");
    let p = stored(&path);
    register(&p, ACCT, "dev-1");
    register(&p, ACCT, "dev-2");
    let kept = Arc::new(StdMutex::new(Vec::new()));
    let (sink, at_path, journal) = (Arc::clone(&kept), path.clone(), p.journal_path());
    p.set_hooks(move |h| {
        h.write_atomic = Some(Arc::new(move |at: &Path, b: &[u8]| {
            if at == at_path {
                *sink.lock().unwrap() = std::fs::read(&journal)?;
            }
            store::write_file_atomic(at, b)
        }));
    });
    p.erase_account(ACCT).unwrap();
    let replayed = kept.lock().unwrap().clone();
    assert!(
        String::from_utf8_lossy(&replayed).contains("tok-"),
        "test setup"
    );
    std::fs::write(p.journal_path(), replayed).unwrap();
    let q = restart(&path, tmp.path());
    assert!(!q.has_device(ACCT, "dev-1") && !q.has_device(ACCT, "dev-2"));
}

/// Alerts of the deleted account that wait in the queue or for their coalescing window never reach the provider.
#[tokio::test]
async fn erase_drops_queued_and_coalesced_alerts() {
    let provider = BlockingProvider::new();
    let p = service(None, provider.clone());
    register(&p, ACCT, "dev-1");
    register(&p, OTHER, "dev-1");
    assert_eq!(
        notify(&p, OTHER, "other-1", PUSH_KIND_NEEDS_YOU).accepted,
        1
    );
    assert_eq!(provider.started().await, "other-1"); // holds the only worker
    assert_eq!(notify(&p, ACCT, "queued", PUSH_KIND_BOT_REPLY).accepted, 1);
    assert_eq!(
        notify(&p, ACCT, "waiting", PUSH_KIND_BOT_REPLY).coalesced,
        1
    );
    let timer = p
        .shared
        .state()
        .device(ACCT, "dev-1")
        .and_then(|d| d.timer.as_ref().map(|t| t.handle.clone()))
        .expect("an armed coalescing timer");
    p.erase_account(ACCT).unwrap();
    wait_for("the coalescing timer stops", || timer.is_finished()).await;
    assert_eq!(
        notify(&p, OTHER, "other-2", PUSH_KIND_NEEDS_YOU).accepted,
        1
    );
    provider.release_one();
    assert_eq!(provider.started().await, "other-2");
    assert_eq!(p.stats().dropped, 1);
    provider.release_one();
}

/// A register whose entitlement was checked before the erase is refused, even when the account had nothing to erase.
#[tokio::test]
async fn a_register_checked_before_an_erase_is_refused() {
    let p = service(None, FakeProvider::new());
    let checked = reg(&p, ACCT, "dev-1");
    p.erase_account(ACCT).unwrap();
    assert_eq!(p.register(checked), Err(RegistryError::Erased));
    register(&p, ACCT, "dev-1"); // checked after the erase
}

/// The account is deleted while a register sits between its entitlement check and the registry.
#[tokio::test]
async fn an_erase_during_a_register_makes_the_handler_check_again() {
    let e = Env::new(PushConfig::default(), false);
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let (push, token) = (Arc::clone(&e.push), ent.clone());
    e.gate.after_next_verify(move |gate| {
        gate.revoke(&token);
        push.erase_account(ACCT).unwrap();
    });
    let r = signed_reg(
        &ident(),
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        e.now_ms(),
    );
    let (code, body) = e.put(&r, &ent).await;
    assert_eq!((code, body.trim()), (403, "relay entitlement revoked"));
    assert_eq!(e.push.stats().registered, 0);
}

/// An erase on a closed service cannot reach the files, and says so.
#[tokio::test]
async fn erase_after_close_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let p = stored(&dir.path().join("push.json"));
    register(&p, ACCT, "dev-1");
    p.close().await.unwrap();
    assert_eq!(p.erase_account(ACCT), Err(EraseUnsaved));
}

/// A snapshot a crash left half-way holds tokens; start-up removes it and leaves other files alone.
#[tokio::test]
async fn startup_removes_leftover_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let stale = dir.path().join(".push.json.tmp-123");
    let other = dir.path().join(".other.json.tmp-123");
    std::fs::write(&stale, "tok").unwrap();
    std::fs::write(&other, "tok").unwrap();
    // Not a file of ours: no reason to stop the relay from starting.
    std::fs::create_dir_all(dir.path().join(".push.json.tmp-dir/x")).unwrap();
    let _p = stored(&dir.path().join("push.json"));
    assert!(!stale.exists() && other.exists());
}
