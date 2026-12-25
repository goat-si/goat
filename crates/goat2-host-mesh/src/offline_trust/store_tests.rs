//! The offline trust store: caps, expiry, leases, first reply wins, revocation and key loss.

use std::path::Path;
use std::sync::Arc;

use ring::agreement::{ECDH_P256, EphemeralPrivateKey};
use ring::rand::SystemRandom;
use zeroize::Zeroizing;

use super::envelope::{EnvelopeHeader, EnvelopeKind, EnvelopeSigner, seal_uplink, verify_downlink};
use super::{
    ApprovalOutcome, Dek, Direction, Limits, MAX_PAYLOAD_BYTES, MAX_QUEUE_ENTRIES,
    OfflineTrustError, OfflineTrustStore, TombstoneReason, db_path, revoke_devices,
};

const T0: u64 = 1_800_000_000_000;
const HOST: &str = "host-1";
const DEVICE: &str = "phone-a";
const HOUR: u64 = 3_600_000;

fn dek(b: u8) -> Dek {
    Dek::Present(Zeroizing::new([b; 32]))
}

fn phone() -> EnvelopeSigner {
    EnvelopeSigner::from_seed(&[7u8; 32]).unwrap()
}

fn host_signer() -> EnvelopeSigner {
    EnvelopeSigner::from_seed(&[9u8; 32]).unwrap()
}

fn p256_pub() -> Vec<u8> {
    let eph = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
    eph.compute_public_key().unwrap().as_ref().to_vec()
}

fn open(path: &Path, key: Dek, limits: Limits) -> super::Result<OfflineTrustStore> {
    OfflineTrustStore::open(path, HOST, host_signer(), key, limits, T0)
}

struct Phone {
    recipient: Vec<u8>,
    epoch: u32,
    key: Zeroizing<[u8; 32]>,
    seq: u64,
}

impl Phone {
    /// Pairs: the host issues an uplink key; the phone takes it from the grant.
    fn pair(store: &OfflineTrustStore) -> Self {
        let recipient = p256_pub();
        let grant = store
            .issue_uplink_key(DEVICE, &recipient, HOUR, T0)
            .unwrap();
        let header =
            verify_downlink(&store.host_public_key(), &recipient, &grant.envelope).unwrap();
        assert_eq!(header.kind, EnvelopeKind::UplinkKeyGrant);
        let (epoch, key) = store.uplink_key_for_test(DEVICE).unwrap();
        assert_eq!(header.key_epoch, epoch);
        Self {
            recipient,
            epoch,
            key,
            seq: 0,
        }
    }

    fn approval(&mut self, request_id: &str, payload: &[u8], issued_ms: u64) -> Vec<u8> {
        self.seq += 1;
        let header = EnvelopeHeader {
            kind: EnvelopeKind::Approval,
            sequence: self.seq,
            issued_ms,
            expires_ms: issued_ms + HOUR,
            key_epoch: self.epoch,
            device_id: DEVICE.into(),
            host_node_id: HOST.into(),
            request_id: request_id.into(),
        };
        seal_uplink(&phone(), &self.key, &header, payload).unwrap()
    }
}

#[test]
fn approval_round_trip_lease_apply_ack() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("o.sqlite"), dek(1), Limits::default()).unwrap();
    let mut p = Phone::pair(&store);
    let env = p.approval("req-1", b"tool-call-secret-7", T0);
    let accepted = store
        .accept_uplink(DEVICE, &phone().public_key(), &env, T0 + 1)
        .unwrap();
    assert_eq!(accepted.request_id, "req-1");

    let lease = store
        .lease(Direction::Uplink, None, 10, 30_000, T0 + 2)
        .unwrap();
    assert_eq!(lease.entries.len(), 1);
    let entry = &lease.entries[0];
    assert_eq!(
        entry.plaintext.as_ref().unwrap().as_slice(),
        b"tool-call-secret-7"
    );
    assert_eq!(
        store
            .decide_approval(DEVICE, &entry.request_id, "accept", T0 + 3)
            .unwrap(),
        ApprovalOutcome::Applied
    );
    assert_eq!(
        store.ack(&lease.token, &[entry.entry_id], T0 + 4).unwrap(),
        1
    );
    assert_eq!(store.pending(DEVICE, Direction::Uplink).unwrap(), 0);

    // the payload never touched the disk in the clear (database and its WAL)
    let mut p2 = p;
    let env = p2.approval("req-2", b"tool-call-secret-8", T0 + 5);
    store
        .accept_uplink(DEVICE, &phone().public_key(), &env, T0 + 5)
        .unwrap();
    drop(store);
    for file in ["o.sqlite", "o.sqlite-wal"] {
        let raw = std::fs::read(dir.path().join(file)).unwrap_or_default();
        assert!(!raw.windows(16).any(|w| w == b"tool-call-secret"), "{file}");
    }
}

#[test]
fn replays_are_refused_and_duplicates_never_apply_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    let store = open(&path, dek(1), Limits::default()).unwrap();
    let mut p = Phone::pair(&store);
    let first = p.approval("req-1", b"accept", T0);
    store
        .accept_uplink(DEVICE, &phone().public_key(), &first, T0)
        .unwrap();
    // the same bytes again
    assert!(matches!(
        store.accept_uplink(DEVICE, &phone().public_key(), &first, T0),
        Err(OfflineTrustError::Replay)
    ));
    // a new envelope reusing the sequence
    p.seq -= 1;
    let same_seq = p.approval("req-9", b"deny", T0);
    assert!(matches!(
        store.accept_uplink(DEVICE, &phone().public_key(), &same_seq, T0),
        Err(OfflineTrustError::Replay)
    ));
    // the phone re-queued the same request (a new sequence): accepted, but the arbiter decides once
    let again = p.approval("req-1", b"deny", T0 + 5);
    store
        .accept_uplink(DEVICE, &phone().public_key(), &again, T0 + 5)
        .unwrap();

    let mut executed = Vec::new();
    let lease = store
        .lease(Direction::Uplink, None, 10, 30_000, T0 + 6)
        .unwrap();
    assert_eq!(lease.entries.len(), 2);
    for e in &lease.entries {
        let decision = String::from_utf8(e.plaintext.as_ref().unwrap().to_vec()).unwrap();
        if store
            .decide_approval(DEVICE, &e.request_id, &decision, T0 + 7)
            .unwrap()
            == ApprovalOutcome::Applied
        {
            executed.push(decision);
        }
    }
    assert_eq!(executed, vec!["accept".to_owned()]);
    drop(store);

    // durable across a restart: a second phone answering later loses too
    let store = open(&path, dek(1), Limits::default()).unwrap();
    assert_eq!(
        store
            .decide_approval("phone-b", "req-1", "deny", T0 + 8)
            .unwrap(),
        ApprovalOutcome::AlreadyDecided {
            device_id: DEVICE.into(),
            decision: "accept".into(),
            decided_ms: T0 + 7
        }
    );
}

#[test]
fn queue_caps_entries_and_payload() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(
        &dir.path().join("o.sqlite"),
        dek(1),
        Limits {
            max_entries: 10_000,
            max_payload: 1 << 30,
        },
    )
    .unwrap();
    let recipient = p256_pub();
    for i in 0..MAX_QUEUE_ENTRIES {
        store
            .enqueue_downlink(DEVICE, &recipient, &format!("m{i}"), b"x", HOUR, T0)
            .unwrap();
    }
    assert!(matches!(
        store.enqueue_downlink(DEVICE, &recipient, "one-more", b"x", HOUR, T0),
        Err(OfflineTrustError::QueueFull {
            max: MAX_QUEUE_ENTRIES
        })
    ));
    // another device has its own queue; payloads stop at 64 KiB
    assert!(
        store
            .enqueue_downlink(
                "phone-b",
                &recipient,
                "big",
                &vec![0u8; MAX_PAYLOAD_BYTES],
                HOUR,
                T0
            )
            .is_ok()
    );
    assert!(matches!(
        store.enqueue_downlink(
            "phone-b",
            &recipient,
            "bigger",
            &vec![0u8; MAX_PAYLOAD_BYTES + 1],
            HOUR,
            T0
        ),
        Err(OfflineTrustError::PayloadTooLarge {
            max: MAX_PAYLOAD_BYTES
        })
    ));

    // the uplink cap
    let small = open(
        &dir.path().join("s.sqlite"),
        dek(1),
        Limits {
            max_entries: 2,
            max_payload: 4,
        },
    )
    .unwrap();
    let mut p = Phone::pair(&small);
    for i in 0..2 {
        let env = p.approval(&format!("r{i}"), b"ok", T0);
        small
            .accept_uplink(DEVICE, &phone().public_key(), &env, T0)
            .unwrap();
    }
    let env = p.approval("r2", b"ok", T0);
    assert!(matches!(
        small.accept_uplink(DEVICE, &phone().public_key(), &env, T0),
        Err(OfflineTrustError::QueueFull { max: 2 })
    ));
    let env = p.approval("r3", b"toolong", T0);
    assert!(matches!(
        small.accept_uplink(DEVICE, &phone().public_key(), &env, T0),
        Err(OfflineTrustError::PayloadTooLarge { max: 4 })
    ));
}

#[test]
fn expiry_evicts_and_leases_run_out() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("o.sqlite"), dek(1), Limits::default()).unwrap();
    let recipient = p256_pub();
    store
        .enqueue_downlink(DEVICE, &recipient, "short", b"x", 1_000, T0)
        .unwrap();
    store
        .enqueue_downlink(DEVICE, &recipient, "long", b"x", HOUR, T0)
        .unwrap();
    assert_eq!(store.purge_expired(T0 + 1_000).unwrap(), 1);
    let lease = store
        .lease(Direction::Downlink, Some(DEVICE), 10, 5_000, T0 + 1_000)
        .unwrap();
    assert_eq!(
        lease
            .entries
            .iter()
            .map(|e| e.request_id.as_str())
            .collect::<Vec<_>>(),
        ["long"]
    );
    // leased: not handed out again until the lease runs out, then under a new token
    assert!(
        store
            .lease(Direction::Downlink, Some(DEVICE), 10, 5_000, T0 + 2_000)
            .unwrap()
            .entries
            .is_empty()
    );
    let again = store
        .lease(Direction::Downlink, Some(DEVICE), 10, 5_000, T0 + 6_000)
        .unwrap();
    assert_eq!(again.entries.len(), 1);
    let id = again.entries[0].entry_id;
    assert!(matches!(
        store.ack(&lease.token, &[id], T0 + 6_001),
        Err(OfflineTrustError::UnknownLease)
    ));
    assert_eq!(store.release(&again.token).unwrap(), 1);
    let third = store
        .lease(Direction::Downlink, Some(DEVICE), 10, 5_000, T0 + 6_002)
        .unwrap();
    assert_eq!(store.ack(&third.token, &[id], T0 + 6_003).unwrap(), 1);

    // an expired uplink is refused at the door
    let mut p = Phone::pair(&store);
    let env = p.approval("late", b"ok", T0);
    assert!(matches!(
        store.accept_uplink(DEVICE, &phone().public_key(), &env, T0 + HOUR),
        Err(OfflineTrustError::Expired)
    ));
    let future = p.approval("future", b"ok", T0 + HOUR);
    assert!(matches!(
        store.accept_uplink(DEVICE, &phone().public_key(), &future, T0),
        Err(OfflineTrustError::Malformed(_))
    ));
}

#[test]
fn misaddressed_and_untrusted_uplinks_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("o.sqlite"), dek(1), Limits::default()).unwrap();
    let mut p = Phone::pair(&store);
    let env = p.approval("req-1", b"ok", T0);
    assert!(matches!(
        store.accept_uplink("phone-b", &phone().public_key(), &env, T0),
        Err(OfflineTrustError::Misaddressed)
    ));
    let stranger = EnvelopeSigner::from_seed(&[1u8; 32]).unwrap();
    assert!(matches!(
        store.accept_uplink(DEVICE, &stranger.public_key(), &env, T0),
        Err(OfflineTrustError::Untrusted)
    ));
    // nothing was recorded by the refusals: the real one still goes in once
    store
        .accept_uplink(DEVICE, &phone().public_key(), &env, T0)
        .unwrap();
}

#[test]
fn revocation_fails_closed_and_survives_reinstatement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    let store = open(&path, dek(1), Limits::default()).unwrap();
    let mut p = Phone::pair(&store);
    let queued = p.approval("req-1", b"ok", T0);
    store
        .accept_uplink(DEVICE, &phone().public_key(), &queued, T0)
        .unwrap();
    let stale = p.approval("req-2", b"ok", T0);
    store
        .enqueue_downlink(DEVICE, &p.recipient, "m", b"x", HOUR, T0)
        .unwrap();

    // revoked through the path (as phone removal does), seen by the open store at once
    assert_eq!(
        revoke_devices(&path, &[DEVICE.to_owned()], T0 + 10).unwrap(),
        3
    );
    assert_eq!(store.pending(DEVICE, Direction::Uplink).unwrap(), 0);
    assert_eq!(store.pending(DEVICE, Direction::Downlink).unwrap(), 0);
    let t = store.tombstone(DEVICE).unwrap().unwrap();
    assert!(t.active && t.reason == TombstoneReason::Revoked && t.epoch_floor == p.epoch);
    for refused in [
        store
            .accept_uplink(DEVICE, &phone().public_key(), &stale, T0 + 11)
            .err(),
        store
            .enqueue_downlink(DEVICE, &p.recipient, "m2", b"x", HOUR, T0 + 11)
            .err(),
        store.decide_approval(DEVICE, "req-1", "ok", T0 + 11).err(),
        store
            .issue_uplink_key(DEVICE, &p.recipient, HOUR, T0 + 11)
            .err(),
    ] {
        assert!(
            matches!(refused, Some(OfflineTrustError::Revoked(_))),
            "{refused:?}"
        );
    }

    // paired again: a new key works, the envelope sealed before the revocation never does
    assert!(store.reinstate_device(DEVICE).unwrap());
    let old_epoch = p.epoch;
    let mut fresh = Phone::pair(&store);
    assert!(fresh.epoch > old_epoch);
    assert!(matches!(
        store.accept_uplink(DEVICE, &phone().public_key(), &stale, T0 + 12),
        Err(OfflineTrustError::StaleKey)
    ));
    let env = fresh.approval("req-3", b"ok", T0 + 12);
    store
        .accept_uplink(DEVICE, &phone().public_key(), &env, T0 + 12)
        .unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| !t.active));
}

#[test]
fn a_lost_or_wrong_data_key_wipes_and_tombstones() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    let store = open(&path, dek(1), Limits::default()).unwrap();
    let mut p = Phone::pair(&store);
    let first = p.approval("req-1", b"ok", T0);
    store
        .accept_uplink(DEVICE, &phone().public_key(), &first, T0)
        .unwrap();
    let requeued = p.approval("req-2", b"ok", T0);
    drop(store);

    let report = match open(&path, Dek::Lost, Limits::default()) {
        Err(OfflineTrustError::SealedKeyLost(r)) => r,
        other => panic!("expected SealedKeyLost, got {:?}", other.err()),
    };
    // the grant downlink and the accepted approval
    assert_eq!(report.wiped_entries, 2);
    assert_eq!(report.tombstoned_devices, vec![DEVICE.to_owned()]);

    // a fresh key opens a clean store; the old epoch stays refused and the device can be re-keyed
    let store = open(&path, dek(2), Limits::default()).unwrap();
    let t = store.tombstone(DEVICE).unwrap().unwrap();
    assert!(!t.active && t.reason == TombstoneReason::KeyLost && t.epoch_floor == p.epoch);
    assert!(matches!(
        store.accept_uplink(DEVICE, &phone().public_key(), &requeued, T0 + 1),
        Err(OfflineTrustError::StaleKey)
    ));
    let fresh = Phone::pair(&store);
    assert!(fresh.epoch > p.epoch);
    drop(store);

    // the wrong key is a lost key too
    assert!(matches!(
        open(&path, dek(3), Limits::default()),
        Err(OfflineTrustError::SealedKeyLost(_))
    ));
}

#[tokio::test]
async fn removing_a_phone_tombstones_it_in_the_offline_store() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));
    phones.add_phone_for_test(DEVICE, &"A".repeat(43));
    // the node may not take the list (no Pen here); the revocation is local and must still land
    let _ = phones.remove(&[DEVICE.to_owned()]).await;
    let store = open(&db_path(dir.path()), dek(1), Limits::default()).unwrap();
    let t = store
        .tombstone(DEVICE)
        .unwrap()
        .expect("removal writes a tombstone");
    assert!(t.active && t.reason == TombstoneReason::Revoked);
    assert!(matches!(
        store.issue_uplink_key(DEVICE, &p256_pub(), HOUR, T0),
        Err(OfflineTrustError::Revoked(_))
    ));
}

#[test]
fn a_revocation_the_database_could_not_take_is_committed_by_the_next_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    let store = open(&path, dek(1), Limits::default()).unwrap();
    let p = Phone::pair(&store);
    drop(store);
    // the database cannot be opened (a directory stands at its path); the journal still takes it
    let db_backup = dir.path().join("o.sqlite.real");
    std::fs::rename(&path, &db_backup).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(revoke_devices(&path, &[DEVICE.to_owned()], T0 + 10).is_err());
    let journal = dir.path().join("offline-trust.pending-revocations.json");
    assert!(journal.exists());
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&db_backup, &path).unwrap();

    let store = open(&path, dek(1), Limits::default()).unwrap();
    let t = store.tombstone(DEVICE).unwrap().unwrap();
    assert!(t.active && t.at_ms == T0 + 10 && t.epoch_floor == p.epoch);
    assert!(!journal.exists());
    assert_eq!(store.pending(DEVICE, Direction::Downlink).unwrap(), 0);
}

#[test]
fn a_journal_that_does_not_read_keeps_the_store_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    std::fs::write(
        dir.path().join("offline-trust.pending-revocations.json"),
        b"{not json",
    )
    .unwrap();
    assert!(open(&path, dek(1), Limits::default()).is_err());
}

#[tokio::test]
async fn phone_removal_retries_a_revocation_neither_file_took() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));
    phones.add_phone_for_test(DEVICE, &"A".repeat(43));
    let db = db_path(dir.path());
    let journal = db.with_file_name("offline-trust.pending-revocations.json");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::create_dir_all(&journal).unwrap();
    assert!(phones.remove(&[DEVICE.to_owned()]).await.is_err());
    std::fs::remove_dir(&db).unwrap();
    std::fs::remove_dir(&journal).unwrap();
    // the phone is no longer listed; the next removal (of anything) still lands the revocation
    let _ = phones.remove(&[]).await;
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| t.active));
}

#[test]
fn a_replay_forgets_only_what_it_committed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.sqlite");
    let journal = dir.path().join("offline-trust.pending-revocations.json");
    std::fs::write(&journal, br#"{"phone-a":1800000000010}"#).unwrap();
    // another caller journals phone-b between the replay's read and its commit, then fails
    super::tombstone::replay_pending_with_for_test(&path, || {
        std::fs::write(
            &journal,
            br#"{"phone-a":1800000000010,"phone-b":1800000000020}"#,
        )
        .unwrap();
    })
    .unwrap();
    let left: std::collections::BTreeMap<String, u64> =
        serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    assert_eq!(
        left.into_iter().collect::<Vec<_>>(),
        vec![("phone-b".to_owned(), T0 + 20)]
    );
    let store = open(&path, dek(1), Limits::default()).unwrap();
    for device in [DEVICE, "phone-b"] {
        assert!(
            store.tombstone(device).unwrap().is_some_and(|t| t.active),
            "{device}"
        );
    }
    assert!(!journal.exists());
}

#[tokio::test]
async fn a_revocation_no_file_took_is_saved_with_the_removal_and_retried_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));
    phones.add_phone_for_test(DEVICE, &"A".repeat(43));
    let db = db_path(dir.path());
    let journal = db.with_file_name("offline-trust.pending-revocations.json");
    std::fs::create_dir_all(&db).unwrap();
    std::fs::create_dir_all(&journal).unwrap();
    assert!(phones.remove(&[DEVICE.to_owned()]).await.is_err());
    // still failing: a retry says so instead of reporting success
    assert!(phones.remove(&[]).await.is_err());
    drop(phones);
    let saved = std::fs::read_to_string(dir.path().join("mesh").join("phones.json")).unwrap();
    assert!(
        saved.contains("offline_unrevoked") && saved.contains(DEVICE),
        "{saved}"
    );
    std::fs::remove_dir(&db).unwrap();
    std::fs::remove_dir(&journal).unwrap();

    // a restart lands it
    let _phones = crate::phones::Phones::load(dir.path());
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| t.active));
    let saved = std::fs::read_to_string(dir.path().join("mesh").join("phones.json")).unwrap();
    assert!(!saved.contains("offline_unrevoked"), "{saved}");
}

#[tokio::test]
async fn the_store_does_not_open_past_a_revocation_still_pending_in_the_phone_list() {
    let dir = tempfile::tempdir().unwrap();
    let db = db_path(dir.path());
    // paired with an uplink key and a queued envelope before the removal
    let store = open(&db, dek(1), Limits::default()).unwrap();
    let p = Phone::pair(&store);
    drop(store);
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));
    phones.add_phone_for_test(DEVICE, &"A".repeat(43));
    // neither the database nor the journal can take the revocation
    let db_backup = dir.path().join("db.real");
    std::fs::rename(&db, &db_backup).unwrap();
    std::fs::create_dir_all(&db).unwrap();
    let journal = db.with_file_name("offline-trust.pending-revocations.json");
    std::fs::create_dir_all(&journal).unwrap();
    assert!(phones.remove(&[DEVICE.to_owned()]).await.is_err());
    drop(phones);
    // a restart while storage is still broken: the retry at load fails too
    let phones = crate::phones::Phones::load(dir.path());
    drop(phones);
    // storage repaired; the store opens only with the revocation committed
    std::fs::remove_dir(&db).unwrap();
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&db_backup, &db).unwrap();
    let store = open(&db, dek(1), Limits::default()).unwrap();
    let t = store
        .tombstone(DEVICE)
        .unwrap()
        .expect("pending phone-list revocation committed at open");
    assert!(t.active && t.epoch_floor == p.epoch);
    assert_eq!(store.pending(DEVICE, Direction::Downlink).unwrap(), 0);
}

/// Removes DEVICE while neither the offline database nor its journal can take the revocation, then
/// runs `between` before storage is repaired; returns the epoch the phone had.
async fn remove_with_storage_broken(dir: &Path, between: impl FnOnce()) -> u32 {
    let db = db_path(dir);
    let store = open(&db, dek(1), Limits::default()).unwrap();
    let p = Phone::pair(&store);
    drop(store);
    let phones = Arc::new(crate::phones::Phones::load(dir));
    phones.add_phone_for_test(DEVICE, &"A".repeat(43));
    let db_backup = dir.join("db.real");
    std::fs::rename(&db, &db_backup).unwrap();
    std::fs::create_dir_all(&db).unwrap();
    let journal = db.with_file_name("offline-trust.pending-revocations.json");
    std::fs::create_dir_all(&journal).unwrap();
    assert!(phones.remove(&[DEVICE.to_owned()]).await.is_err());
    drop(phones);
    between();
    std::fs::remove_dir(&db).unwrap();
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&db_backup, &db).unwrap();
    p.epoch
}

#[tokio::test]
async fn a_truncated_phone_list_cannot_hide_a_pending_revocation() {
    for cut in [r#"{"phones":[],"offline_unrevo"#, r#"{"phones":["#, ""] {
        let dir = tempfile::tempdir().unwrap();
        let mesh = dir.path().join("mesh");
        let epoch = remove_with_storage_broken(dir.path(), || {
            // phones.json is cut short (before or inside the pending field), then the host restarts
            // and moves it aside
            std::fs::write(mesh.join("phones.json"), cut).unwrap();
            let _phones = crate::phones::Phones::load(dir.path());
        })
        .await;
        let store = open(&db_path(dir.path()), dek(1), Limits::default()).unwrap();
        let t = store
            .tombstone(DEVICE)
            .unwrap()
            .expect("the marker carries the revocation");
        assert!(t.active && t.epoch_floor == epoch, "{cut}");
    }
}

#[tokio::test]
async fn an_unreadable_marker_keeps_the_store_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mesh = dir.path().join("mesh");
    remove_with_storage_broken(dir.path(), || {
        std::fs::write(mesh.join(super::PHONE_LIST_PENDING_FILE), b"{\"phone-").unwrap();
    })
    .await;
    assert!(open(&db_path(dir.path()), dek(1), Limits::default()).is_err());
}

#[tokio::test]
async fn a_committed_phone_list_revocation_is_not_replayed_after_re_pairing() {
    let dir = tempfile::tempdir().unwrap();
    remove_with_storage_broken(dir.path(), || {}).await;
    let db = db_path(dir.path());
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| t.active));
    // the marker and phones.json still name it (the phone list has not retried yet); re-paired here
    assert!(store.reinstate_device(DEVICE).unwrap());
    let fresh = Phone::pair(&store);
    drop(store);
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| !t.active));
    assert_eq!(store.uplink_key_for_test(DEVICE).unwrap().0, fresh.epoch);
}

#[tokio::test]
async fn the_phone_list_clears_its_marker_once_the_revocation_lands() {
    let dir = tempfile::tempdir().unwrap();
    remove_with_storage_broken(dir.path(), || {}).await;
    let marker = dir.path().join("mesh").join(super::PHONE_LIST_PENDING_FILE);
    assert!(marker.exists());
    let _phones = crate::phones::Phones::load(dir.path());
    assert!(!marker.exists());
    let store = open(&db_path(dir.path()), dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| t.active));
}

#[test]
fn an_unreadable_phone_list_without_pending_revocations_does_not_block() {
    let dir = tempfile::tempdir().unwrap();
    let db = db_path(dir.path());
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(db.with_file_name("phones.json"), b"{not json").unwrap();
    let _phones = crate::phones::Phones::load(dir.path());
    assert!(open(&db, dek(1), Limits::default()).is_ok());
}

#[tokio::test]
async fn a_removal_is_not_saved_while_not_even_the_marker_takes_its_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let phones = Arc::new(crate::phones::Phones::load(dir.path()));
    phones.add_phone_for_test(DEVICE, &"A".repeat(43));
    let db = db_path(dir.path());
    let journal = db.with_file_name("offline-trust.pending-revocations.json");
    let marker_tmp = db.with_file_name("offline-trust.phone-list-pending.json.tmp");
    for broken in [&db, &journal, &marker_tmp] {
        std::fs::create_dir_all(broken).unwrap();
    }
    assert!(phones.remove(&[DEVICE.to_owned()]).await.is_err());
    // nothing durable forgets the phone without a durable revocation behind it
    let list = dir.path().join("mesh").join("phones.json");
    assert!(
        !std::fs::read_to_string(&list)
            .unwrap_or_default()
            .contains(DEVICE)
    );
    assert!(!db.with_file_name(super::PHONE_LIST_PENDING_FILE).exists());
    // still broken: a retry saves nothing either
    assert!(phones.remove(&[]).await.is_err());
    assert!(
        !std::fs::read_to_string(&list)
            .unwrap_or_default()
            .contains(DEVICE)
    );
    for broken in [&db, &journal, &marker_tmp] {
        std::fs::remove_dir(broken).unwrap();
    }
    let _ = phones.remove(&[]).await;
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| t.active));
}

#[tokio::test]
async fn the_phone_list_retry_does_not_undo_a_re_pairing_either() {
    let dir = tempfile::tempdir().unwrap();
    remove_with_storage_broken(dir.path(), || {}).await;
    let db = db_path(dir.path());
    // the store commits the marker's revocation, then the device is re-paired
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.reinstate_device(DEVICE).unwrap());
    let fresh = Phone::pair(&store);
    drop(store);
    // the phone list still holds the id (marker and phones.json) and retries it at load
    let _phones = crate::phones::Phones::load(dir.path());
    assert!(!db.with_file_name(super::PHONE_LIST_PENDING_FILE).exists());
    let store = open(&db, dek(1), Limits::default()).unwrap();
    assert!(store.tombstone(DEVICE).unwrap().is_some_and(|t| !t.active));
    assert_eq!(store.uplink_key_for_test(DEVICE).unwrap().0, fresh.epoch);
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::opens_in_rollback(dir.path(), "trust.sqlite", |dir| {
        super::store::open_connection(&dir.join("trust.sqlite")).unwrap();
    });
}
