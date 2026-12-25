use super::*;
use goat2_client_core::notifications::sealed_push::PushSealKey;
use goat2_contracts::sealed_push::{SealedPushOp, thread_structural_key};
use std::sync::atomic::{AtomicI64, Ordering};

const ACCOUNT: &str = "account";
const ENV: &str = "env_1";
const NOW: i64 = 1_800_000_000_000;

struct Fx {
    dir: tempfile::TempDir,
    phones: Arc<Phones>,
    now: Arc<AtomicI64>,
}

impl Fx {
    fn new() -> Self {
        let phones = Arc::new(Phones::in_memory());
        phones.add_phone_for_test("phone-a", "noise-a");
        phones.add_phone_for_test("phone-b", "noise-b");
        Self {
            dir: tempfile::tempdir().unwrap(),
            phones,
            now: Arc::new(AtomicI64::new(NOW)),
        }
    }
    fn open(&self) -> SealStore {
        let now = self.now.clone();
        SealStore::open_with_clock(
            self.dir.path(),
            self.phones.clone(),
            Box::new(move || now.load(Ordering::SeqCst)),
        )
    }
    fn file(&self) -> PathBuf {
        self.dir.path().join(FILE_NAME)
    }
}

const A: SealPhone<'static> = SealPhone {
    id: "phone-a",
    noise_pub: "noise-a",
};
const B: SealPhone<'static> = SealPhone {
    id: "phone-b",
    noise_pub: "noise-b",
};

fn ask<'a>(device_id: &'a str, known_kid: Option<&'a str>) -> SealRequest<'a> {
    SealRequest {
        environment_id: ENV,
        account_id: ACCOUNT,
        device_id,
        known_kid,
        disable: false,
    }
}

/// Asks for a key and names it back, as a phone does.
fn confirm(store: &SealStore, phone: SealPhone<'_>, device: &str) -> PushSealKey {
    let given = store.provision(phone, ask(device, None)).unwrap();
    assert!(!given.confirmed);
    let root = given.push_seal_key.expect("a key to store");
    let key = PushSealKey::new(ACCOUNT, device, ENV, given.key_epoch, root.expose()).unwrap();
    assert_eq!(key.kid(), given.kid);
    let done = store
        .provision(phone, ask(device, Some(&given.kid)))
        .unwrap();
    assert!(done.confirmed && done.push_seal_key.is_none());
    key
}

fn payload(environment: &str) -> SealedPushPayload {
    SealedPushPayload {
        v: 1,
        op: SealedPushOp::Alert,
        event_id: "ev".into(),
        kind: "needs_you".into(),
        structural_key: thread_structural_key(environment, "thr"),
        environment_id: environment.into(),
        thread_id: "thr".into(),
        bot_id: None,
        request_id: None,
        title: Some("Title".into()),
        subtitle: None,
        body: Some("Body".into()),
        detail: None,
        body_cut: false,
        badge_count: Some(1),
        ts_ms: NOW,
        ttl_sec: 60,
    }
}

fn seqs(store: &SealStore) -> Vec<u64> {
    let batch = store.seal(ACCOUNT, payload).unwrap();
    batch.envelopes.iter().map(|e| e.seq).collect()
}

#[test]
fn sealed_push_key_is_used_only_after_the_phone_names_it() {
    let fx = Fx::new();
    let store = fx.open();
    assert!(!store.active(ACCOUNT));
    let given = store.provision(A, ask("dev-a", None)).unwrap();
    assert!(!store.active(ACCOUNT), "an unconfirmed key seals nothing");
    assert!(store.seal(ACCOUNT, payload).unwrap().envelopes.is_empty());
    // Asked again before the answer was stored: the same key, not a new one.
    assert_eq!(store.provision(A, ask("dev-a", None)).unwrap(), given);
    let key = confirm(&store, A, "dev-a");
    assert!(store.active(ACCOUNT));
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(key.open(&batch.envelopes[0]).unwrap(), payload(ENV));
    assert!(batch.withheld.is_empty());
    assert!(!store.active("other-account"));
}

#[test]
fn sealed_push_sequence_never_repeats_across_a_crash_or_a_restored_file() {
    let fx = Fx::new();
    let store = fx.open();
    confirm(&store, A, "dev-a");
    assert_eq!(seqs(&store), [1]);
    let backup = std::fs::read(fx.file()).unwrap();
    let mut last = 1;
    for _ in 0..100 {
        let next = seqs(&store)[0];
        assert!(next > last);
        last = next;
    }
    // A crash: nothing runs at the end, the next process reads what is on disk.
    std::mem::forget(store);
    let store = fx.open();
    let after = seqs(&store)[0];
    assert!(after > last, "{after} after {last}");
    // Even a clock that says 1970 does not go back below the reserved block.
    fx.now.store(0, Ordering::SeqCst);
    let early = seqs(&fx.open())[0];
    assert!(early > after, "{early} after {after}");
    // An older copy of the file: its mark is behind, the clock is not.
    fx.now.store(NOW + 60_000, Ordering::SeqCst);
    let last = seqs(&store)[0];
    std::fs::write(fx.file(), backup).unwrap();
    let restored = seqs(&fx.open())[0];
    assert!(restored > last, "{restored} after {last}");
}

#[cfg(unix)]
#[test]
fn sealed_push_without_a_reservation_on_disk_seals_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::new();
    let store = fx.open();
    confirm(&store, A, "dev-a");
    let mode = std::fs::metadata(fx.file()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let dir = |mode| {
        std::fs::set_permissions(fx.dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    dir(0o500);
    let refused = store.seal(ACCOUNT, payload).map(|b| b.envelopes);
    let provision = store.provision(B, ask("dev-b", None));
    dir(0o700);
    assert_eq!(refused, Err(SealStoreError::Store));
    assert_eq!(provision, Err(SealStoreError::Store));
    assert_eq!(seqs(&store), [1], "the refused try used no number");
}

#[test]
fn sealed_push_stops_with_the_pairing_or_its_read_scope() {
    let fx = Fx::new();
    let store = fx.open();
    confirm(&store, A, "dev-a");
    confirm(&store, B, "dev-b");
    assert_eq!(store.seal(ACCOUNT, payload).unwrap().envelopes.len(), 2);
    fx.phones.add_phone_with_grant_for_test(
        "phone-a",
        "noise-a",
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["settings:write".into()],
    );
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(batch.envelopes.len(), 1);
    assert_eq!(batch.envelopes[0].device_id, "dev-b");
    assert_eq!(batch.withheld, ["dev-a"]);
    assert!(
        batch.keyless.is_empty(),
        "a phone without the scope gets nothing"
    );
    // Paired anew with another key: the old pairing is gone, its device id stays withheld.
    fx.phones.add_phone_for_test("phone-a", "noise-new");
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(batch.withheld, ["dev-a"]);
    let anew = SealPhone {
        id: "phone-a",
        noise_pub: "noise-new",
    };
    let first = store.provision(anew, ask("dev-a", None)).unwrap();
    assert_eq!(first.key_epoch, 1);
    assert_eq!(store.seal(ACCOUNT, payload).unwrap().withheld, ["dev-a"]);
    store
        .provision(anew, ask("dev-a", Some(&first.kid)))
        .unwrap();
    assert!(store.seal(ACCOUNT, payload).unwrap().withheld.is_empty());
}

#[test]
fn sealed_push_device_id_belongs_to_one_live_pairing() {
    let fx = Fx::new();
    let store = fx.open();
    confirm(&store, A, "dev-a");
    assert_eq!(
        store.provision(B, ask("dev-a", None)),
        Err(SealStoreError::Taken)
    );
    for bad in ["", "a/b", "a..b", "a b"] {
        assert_eq!(
            store.provision(B, ask(bad, None)),
            Err(SealStoreError::BadDevice)
        );
    }
    // The phone registers under a new id: one record, and the old id is not rung with ids.
    confirm(&store, A, "dev-a2");
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(batch.envelopes.len(), 1);
    assert_eq!(batch.envelopes[0].device_id, "dev-a2");
    assert_eq!(batch.withheld, ["dev-a"]);
}

#[test]
fn sealed_push_records_are_bounded() {
    let fx = Fx::new();
    let store = fx.open();
    for i in 0..=MAX_SEALED_PUSH_ENVELOPES {
        let (id, noise) = (format!("p{i}"), format!("n{i}"));
        fx.phones.add_phone_for_test(&id, &noise);
        let phone = SealPhone {
            id: &id,
            noise_pub: &noise,
        };
        let got = store.provision(phone, ask(&format!("d{i}"), None));
        assert_eq!(got.is_ok(), i < MAX_SEALED_PUSH_ENVELOPES, "{i}");
    }
}

#[test]
fn sealed_push_phone_that_lost_its_key_gets_another_and_the_old_one_stops() {
    let fx = Fx::new();
    let store = fx.open();
    let old = confirm(&store, A, "dev-a");
    for known in [None, Some("AAAAAAAAAAAAAAAAAAAAAA")] {
        let given = store.provision(A, ask("dev-a", known)).unwrap();
        assert!(!given.confirmed);
        assert_ne!(given.kid, old.kid());
        assert_eq!(given.key_epoch, 2);
        let batch = store.seal(ACCOUNT, payload).unwrap();
        assert!(batch.envelopes.is_empty());
        assert_eq!(
            (batch.withheld, batch.keyless),
            (vec!["dev-a".into()], vec!["dev-a".into()])
        );
    }
}

#[test]
fn sealed_push_key_rotates_after_thirty_days_and_the_old_one_seals_until_then() {
    let fx = Fx::new();
    let store = fx.open();
    let old = confirm(&store, A, "dev-a");
    let kid = old.kid();
    assert!(
        store
            .provision(A, ask("dev-a", Some(&kid)))
            .unwrap()
            .confirmed
    );
    fx.now.fetch_add(KEY_MAX_AGE_MS + 1, Ordering::SeqCst);
    let next = store.provision(A, ask("dev-a", Some(&kid))).unwrap();
    assert!(!next.confirmed && next.push_seal_key.is_some());
    assert_eq!(next.key_epoch, 2);
    let sealed = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(
        sealed.envelopes[0].kid, kid,
        "the phone has not confirmed the new key"
    );
    assert!(
        store
            .provision(A, ask("dev-a", Some(&next.kid)))
            .unwrap()
            .confirmed
    );
    let sealed = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(
        (sealed.envelopes[0].kid.as_str(), sealed.envelopes[0].ep),
        (next.kid.as_str(), 2)
    );
}

#[test]
fn sealed_push_can_be_turned_off_by_the_phone() {
    let fx = Fx::new();
    let store = fx.open();
    confirm(&store, A, "dev-a");
    let off = SealRequest {
        disable: true,
        ..ask("dev-a", None)
    };
    let answer = store.provision(A, off).unwrap();
    assert_eq!((answer.key_epoch, answer.kid.as_str()), (0, ""));
    assert!(!store.active(ACCOUNT));
    assert!(!fx.open().active(ACCOUNT), "also after a restart");
}

#[test]
fn sealed_push_registration_the_relay_lost_is_not_rung_with_ids() {
    let fx = Fx::new();
    let store = fx.open();
    confirm(&store, A, "dev-a");
    store.note_gone(ACCOUNT, &["dev-a".into(), "dev-x".into()]);
    assert!(store.active(ACCOUNT));
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert!(batch.envelopes.is_empty() && batch.withheld.contains(&"dev-a".to_owned()));
    confirm(&store, A, "dev-a");
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert_eq!(batch.envelopes.len(), 1);
    assert!(!batch.withheld.contains(&"dev-a".to_owned()));
}

#[test]
fn sealed_push_damaged_file_is_set_aside_and_an_unreadable_one_blocks() {
    let fx = Fx::new();
    std::fs::write(fx.file(), b"{").unwrap();
    let store = fx.open();
    assert!(store.active(ACCOUNT) && store.history_lost());
    confirm(&store, A, "dev-a");
    let batch = store.seal(ACCOUNT, payload).unwrap();
    assert!(
        batch.envelopes.len() == 1 && batch.history_lost,
        "dev-b may have had a key"
    );
    assert!(fx.dir.path().join("push-seal.json.damaged").exists());
    // A folder in its place cannot be read as a file.
    let fx = Fx::new();
    std::fs::create_dir(fx.file()).unwrap();
    let store = fx.open();
    assert!(store.active(ACCOUNT), "nobody is rung with ids by mistake");
    assert_eq!(
        store.seal(ACCOUNT, payload).map(|b| b.envelopes),
        Err(SealStoreError::Store)
    );
}

#[test]
fn sealed_push_missing_file_is_a_loss_only_after_the_first_key() {
    let fx = Fx::new();
    assert!(!fx.open().active(ACCOUNT), "a host that never sealed");
    confirm(&fx.open(), A, "dev-a");
    assert!(!fx.open().history_lost());
    std::fs::remove_file(fx.file()).unwrap();
    assert!(fx.open().active(ACCOUNT));
    // It stays known across restarts, whether or not the file could be written again, and ends.
    assert!(fx.open().history_lost());
    fx.now.fetch_add(LOST_FOR_MS, Ordering::SeqCst);
    let store = fx.open();
    assert!(!store.history_lost() && !store.active(ACCOUNT));
}

#[test]
fn sealed_push_text_that_does_not_fit_is_dropped_before_the_alert() {
    let mut big = payload(ENV);
    big.request_id = Some("r".repeat(256));
    big.thread_id = "\"".repeat(256);
    big.event_id = "\"".repeat(256);
    big.kind = "\"".repeat(256);
    big.body = Some("\"".repeat(240));
    big.title = Some("\"".repeat(120));
    let sealed = encode(big).unwrap();
    assert!(sealed.json.len() <= MAX_SEALED_PUSH_PLAINTEXT_BYTES);
    let read: SealedPushPayload = serde_json::from_slice(&sealed.json).unwrap();
    assert_eq!((read.title, read.body), (None, None));
}

#[test]
fn sealed_push_older_relay_is_remembered_until_it_takes_one() {
    let fx = Fx::new();
    let store = fx.open();
    assert!(!store.relay_is_older("https://r"));
    store.note_relay_refused("https://r");
    assert!(store.relay_is_older("https://r"));
    assert!(!store.relay_is_older("https://other"));
    store.note_relay_seals("https://r");
    assert!(!store.relay_is_older("https://r"));
    assert!(fx.open().relay_seals("https://r"), "kept across a restart");
}
