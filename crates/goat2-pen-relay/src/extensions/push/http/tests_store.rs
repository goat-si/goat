//! Handler tests over a store and a log (`push_test.go`): ownership and replay state across restarts and crashes,
//! compaction, tombstone capacity, and log lines that carry aggregates only.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::extensions::push::provider::PUSH_KIND_BOT_REPLY;
use crate::extensions::push::provider::PUSH_KIND_NEEDS_YOU;
use crate::extensions::push::service::PushConfig;
use crate::extensions::push::service::testutil::{
    ACCT, Env, IOS_TOKEN, ident, signed_notify, signed_reg, wait_for,
};

#[tokio::test]
async fn p3d_store_persists_ownership_and_replay_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let mut e = Env::new(
        PushConfig {
            store_path: Some(path.clone()),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, thief) = (ident(), ident());
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let ts = e.now_ms();
    assert_eq!(
        e.put(
            &signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts),
            &ent
        )
        .await
        .0,
        200
    );
    e.push.close().await.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "store mode");
        let jmode = std::fs::metadata(dir.path().join("push.json.journal"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(jmode, 0o600, "journal mode");
    }
    for de in std::fs::read_dir(dir.path()).unwrap() {
        let name = de.unwrap().file_name().into_string().unwrap();
        assert!(!name.contains(".tmp-"), "leftover temp file {name}");
    }
    assert!(dir.path().join("push.json.journal").exists());

    // A restarted service keeps the registration, its owner and its last timestamp.
    e.restart(Some(&path));
    assert_eq!(e.push.stats().registered, 1, "restored registrations");
    let thief_ent = e.gate.ent(ACCT, "", &["client"]);
    assert_eq!(
        e.put(
            &signed_reg(
                &thief,
                ACCT,
                "dev-1",
                "ios",
                IOS_TOKEN,
                "production",
                ts + 1
            ),
            &thief_ent
        )
        .await
        .0,
        403
    );
    assert_eq!(
        e.put(
            &signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts),
            &ent
        )
        .await
        .0,
        409
    );
    let host = ident();
    let q = signed_notify(
        &host,
        ACCT,
        "n-1",
        PUSH_KIND_BOT_REPLY,
        None,
        None,
        None,
        e.now_ms(),
    );
    let (code, res) = e
        .notify(&q, &e.gate.ent(ACCT, &host.node_id(), &["uplink"]))
        .await;
    assert!(
        code == 202 && res.accepted == 1,
        "notify after restart: {code} {res:?}"
    );
    e.ios.next().await;

    // A corrupt store stops the service rather than starting empty.
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, "{not json").unwrap();
    let err = crate::extensions::push::service::PushService::new(PushConfig {
        store_path: Some(bad.clone()),
        ..PushConfig::default()
    })
    .expect_err("corrupt store accepted");
    assert_eq!(
        err.to_string(),
        format!(
            "relayserver: push store {} is not valid JSON",
            bad.display()
        )
    );
}

/// A goroutine-safe log sink (Go's `syncBuf`).
fn log_sink() -> (crate::serve::LogSink, Arc<Mutex<String>>) {
    let buf = Arc::new(Mutex::new(String::new()));
    let b = buf.clone();
    let sink: crate::serve::LogSink = Arc::new(move |line: &str| {
        let mut s = b.lock().unwrap();
        s.push_str(line);
        s.push('\n');
    });
    (sink, buf)
}

#[tokio::test]
async fn p3d_logs_aggregates_only() {
    let (sink, log) = log_sink();
    let e = Env::new(
        PushConfig {
            log: Some(sink),
            save_every: Duration::from_millis(5),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-secret-id", "ios", IOS_TOKEN)
        .await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let q = signed_notify(
        &host,
        ACCT,
        "event-secret-id",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    assert_eq!(e.notify(&q, &host_ent).await.0, 202);
    e.ios.next().await;
    let push = e.push.clone();
    wait_for("delivery counted", || push.stats().delivered == 1).await;
    // A line goes out at most once a minute of the service's clock, and only when a counter changed.
    e.clock.advance(Duration::from_secs(61));
    let want = "goat2-pen relay: push registered=1 delivered=1 failed=0 pruned=0 disabled=0 coalesced=0 duplicate=0 rate_limited=0 dropped=0 host_limited=0\n";
    let l = log.clone();
    wait_for("aggregate log line", || l.lock().unwrap().contains(want)).await;
    let out = log.lock().unwrap().clone();
    for secret in [
        IOS_TOKEN,
        "dev-secret-id",
        "event-secret-id",
        ACCT,
        &phone.sign_pub_b64(),
    ] {
        assert!(!out.contains(secret), "log names a private value");
    }
    // Unchanged counters are not logged again.
    let lines = out.lines().count();
    e.clock.advance(Duration::from_secs(61));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(log.lock().unwrap().lines().count(), lines);
}

/// R1 P1: a notify captured before a restart must not ring again after it, even with a fresh timestamp.
#[tokio::test]
async fn p3d_notify_replay_after_restart_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let mut e = Env::new(
        PushConfig {
            store_path: Some(path.clone()),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let q = signed_notify(
        &host,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(code == 202 && res.accepted == 1, "notify: {code} {res:?}");
    e.ios.next().await;
    e.push.close().await.unwrap();
    e.clock.advance(Duration::from_millis(5)); // the restart happens strictly after q was signed
    e.restart(Some(&path));
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(
        code == 202 && res.duplicate == 1 && res.accepted == 0,
        "replayed notify after restart: {code} {res:?}"
    );
    e.ios.none();
    let fresh = signed_notify(
        &host,
        ACCT,
        "ev-2",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms(),
    );
    let (code, res) = e.notify(&fresh, &host_ent).await;
    assert!(
        code == 202 && res.accepted == 1,
        "fresh notify after restart: {code} {res:?}"
    );
}

/// Without a store, a request signed before the service started is refused (the start fence).
#[tokio::test]
async fn p3d_without_a_store_requests_signed_before_start_are_fenced() {
    let mut e = Env::new(PushConfig::default(), false);
    let (phone, host) = (ident(), ident());
    let before = e.now_ms();
    e.clock.advance(Duration::from_millis(10));
    e.restart(None);
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-1",
        "ios",
        IOS_TOKEN,
        "production",
        before,
    );
    assert_eq!(
        e.put(&r, &ent).await,
        (401, "timestamp outside allowed skew\n".into())
    );
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let q = signed_notify(
        &host,
        ACCT,
        "ev-1",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        before,
    );
    assert_eq!(e.notify_raw(q.to_json(), &host_ent).await.0, 401);
    // With a store the fence is off: the state on disk covers replays.
    let dir = tempfile::tempdir().unwrap();
    e.restart(Some(&dir.path().join("push.json")));
    let r = signed_reg(
        &phone,
        ACCT,
        "dev-9",
        "ios",
        IOS_TOKEN,
        "production",
        before,
    );
    assert_eq!(e.put(&r, &ent).await.0, 200);
}

/// R1 P1: an acknowledged register or unregister survives a crash (no close, no periodic save).
#[tokio::test]
async fn p3d_store_durable_before_ack() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let mut e = Env::new(
        PushConfig {
            store_path: Some(path.clone()),
            save_every: Duration::from_secs(3600),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, thief) = (ident(), ident());
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let ts = e.now_ms();
    assert_eq!(
        e.put(
            &signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts),
            &ent
        )
        .await
        .0,
        200
    );
    let old_reg = signed_reg(&phone, ACCT, "dev-2", "ios", IOS_TOKEN, "production", ts);
    assert_eq!(e.put(&old_reg, &ent).await.0, 200);
    assert_eq!(e.del(&phone, ACCT, "dev-2", ts + 1, &ent).await.0, 204);
    // "Crash": a new service reads the files the old one never compacted; its files are closed, as the operating
    // system closes a dead process's.
    e.push.crash();
    e.restart(Some(&path));
    assert_eq!(e.push.stats().registered, 1, "after crash");
    let thief_ent = e.gate.ent(ACCT, "", &["client"]);
    assert_eq!(
        e.put(
            &signed_reg(
                &thief,
                ACCT,
                "dev-1",
                "ios",
                IOS_TOKEN,
                "production",
                ts + 5
            ),
            &thief_ent
        )
        .await
        .0,
        403
    );
    assert_eq!(
        e.put(&old_reg, &ent).await.0,
        409,
        "replayed register of a deleted device after crash"
    );
}

/// R1 P1: a full tombstone table refuses unregister rather than forgetting an unexpired tombstone.
#[tokio::test]
async fn p3d_tombstones_full_refuse_unregister() {
    let e = Env::new(
        PushConfig {
            max_devices: 1,
            ..PushConfig::default()
        },
        false,
    );
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let ts = e.now_ms();
    let old = signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts);
    assert_eq!(e.put(&old, &ent).await.0, 200);
    assert_eq!(e.del(&phone, ACCT, "dev-1", ts + 1, &ent).await.0, 204);
    assert_eq!(
        e.put(
            &signed_reg(&phone, ACCT, "dev-2", "ios", IOS_TOKEN, "production", ts),
            &ent
        )
        .await
        .0,
        200
    );
    assert_eq!(
        e.del(&phone, ACCT, "dev-2", ts + 1, &ent).await,
        (503, "push registry unavailable\n".into())
    );
    assert_eq!(
        e.put(&old, &ent).await.0,
        409,
        "dev-1 tombstone was evicted"
    );
    // Once the tombstone expires, the background sweep or the next unregister frees its slot.
    e.clock.advance(Duration::from_secs(11 * 60 + 1));
    assert_eq!(e.del(&phone, ACCT, "dev-2", e.now_ms(), &ent).await.0, 204);
}

/// R2 P1: the change that triggers compaction must be in the snapshot or the journal.
#[tokio::test]
async fn p3d_compaction_keeps_triggering_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let mut e = Env::new(
        PushConfig {
            store_path: Some(path.clone()),
            compact_every: 1,
            ..PushConfig::default()
        },
        false,
    );
    let phone = ident();
    let ent = e.gate.ent(ACCT, "", &["client"]);
    let ts = e.now_ms();
    assert_eq!(
        e.put(
            &signed_reg(&phone, ACCT, "dev-1", "ios", IOS_TOKEN, "production", ts),
            &ent
        )
        .await
        .0,
        200
    );
    let old = signed_reg(&phone, ACCT, "dev-2", "ios", IOS_TOKEN, "production", ts);
    assert_eq!(e.put(&old, &ent).await.0, 200);
    assert_eq!(e.del(&phone, ACCT, "dev-2", ts + 1, &ent).await.0, 204);
    assert_eq!(
        std::fs::metadata(dir.path().join("push.json.journal"))
            .unwrap()
            .len(),
        0,
        "compacted"
    );
    e.push.crash();
    e.restart(Some(&path));
    assert_eq!(e.push.stats().registered, 1, "after crash");
    assert_eq!(e.put(&old, &ent).await.0, 409, "deleted device came back");
}

/// R2 P1: a future-dated notify (inside the skew) replayed after a restart is still a duplicate.
#[tokio::test]
async fn p3d_future_dated_notify_replay_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let mut e = Env::new(
        PushConfig {
            store_path: Some(path.clone()),
            ..PushConfig::default()
        },
        false,
    );
    let (phone, host) = (ident(), ident());
    e.register_device(&phone, "dev-1", "ios", IOS_TOKEN).await;
    let host_ent = e.gate.ent(ACCT, &host.node_id(), &["uplink"]);
    let q = signed_notify(
        &host,
        ACCT,
        "ev-future",
        PUSH_KIND_NEEDS_YOU,
        None,
        None,
        None,
        e.now_ms() + 2 * 60 * 1000,
    );
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(code == 202 && res.accepted == 1, "notify: {code} {res:?}");
    e.ios.next().await;
    e.push.crash();
    e.clock.advance(Duration::from_secs(4 * 60));
    e.restart(Some(&path));
    let (code, res) = e.notify(&q, &host_ent).await;
    assert!(
        code == 202 && res.accepted == 0 && res.duplicate == 1,
        "future-dated replay after restart: {code} {res:?}"
    );
    e.ios.none();
}
