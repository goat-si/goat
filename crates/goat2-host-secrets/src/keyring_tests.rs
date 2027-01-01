use std::sync::atomic::AtomicBool;

use super::*;

/// By key id.
type StoredKeys = HashMap<String, [u8; 32]>;

/// A keyring that survives reopening the vault, for tests. `tier` is what `store` reports.
#[derive(Clone, Default)]
pub(crate) struct FakeKeyring {
    pub keys: Arc<Mutex<StoredKeys>>,
    pub refuses: Arc<AtomicBool>,
    pub refuse_failure: Arc<Mutex<Option<KeychainProbeFailure>>>,
    pub tier: Arc<Mutex<Option<KeychainTier>>>,
    pub asked_tiers: Arc<Mutex<Vec<Option<KeychainTier>>>>,
    /// Which keychain took each key, by key id. A key is found only there.
    key_tiers: Arc<Mutex<HashMap<String, Option<KeychainTier>>>>,
    pub notes: Arc<Mutex<Vec<FakeNote>>>,
    /// Notes fail like this while keys still work.
    pub refuse_notes: Arc<Mutex<Option<KeychainProbeFailure>>>,
    /// Keys can be read this many more times.
    pub loads_left: Arc<Mutex<Option<usize>>>,
    /// Deleting a key fails.
    pub keeps_keys: Arc<AtomicBool>,
    /// Called with the name of each note before it is stored.
    pub on_store_note: Arc<Mutex<Option<OnStoreNote>>>,
}

pub(crate) type OnStoreNote = Box<dyn Fn(&str) + Send>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FakeNote {
    pub name: String,
    pub tier: Option<KeychainTier>,
    pub bytes: Vec<u8>,
}

impl FakeKeyring {
    /// Fresh keys over the same store, as after a restart.
    pub(crate) fn keys(&self) -> Option<Arc<VaultKeys>> {
        Some(Arc::new(VaultKeys::new(Box::new(self.clone()))))
    }

    fn ready(&self) -> Result<(), KeyStoreUnavailable> {
        if let Some(failure) = *self.refuse_failure.lock().unwrap() {
            return Err(KeyStoreUnavailable::new(failure));
        }
        if self.refuses.load(Ordering::SeqCst) {
            return Err(KeyStoreUnavailable::unavailable());
        }
        Ok(())
    }

    fn notes_ready(&self) -> Result<(), KeyStoreUnavailable> {
        self.ready()?;
        match *self.refuse_notes.lock().unwrap() {
            Some(failure) => Err(KeyStoreUnavailable::new(failure)),
            None => Ok(()),
        }
    }

    /// The keychains a note may be in, the first one to be written.
    fn keychains(&self, note: Note<'_>) -> Vec<Option<KeychainTier>> {
        match (note.keychain, *self.tier.lock().unwrap()) {
            (NoteKeychain::Of(tier), _) => vec![tier],
            (NoteKeychain::Usable, None) => vec![None],
            // Like a build without the entitlement, which reaches the login keychain only.
            (NoteKeychain::Usable, Some(KeychainTier::LoginKeychain)) => {
                vec![Some(KeychainTier::LoginKeychain)]
            }
            (NoteKeychain::Usable, tier) => vec![tier, Some(KeychainTier::LoginKeychain)],
        }
    }

    fn is_in(&self, slot: KeySlot<'_>, tier: Option<KeychainTier>) -> bool {
        self.key_tiers.lock().unwrap().get(slot.key_id) == Some(&tier)
    }
}

impl KeyStore for FakeKeyring {
    fn kind(&self) -> VaultBackendKind {
        VaultBackendKind::Keyring
    }

    fn load(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<Option<VaultMasterKey>, KeyStoreUnavailable> {
        self.ready()?;
        self.asked_tiers.lock().unwrap().push(tier);
        if let Some(left) = &mut *self.loads_left.lock().unwrap() {
            *left = left
                .checked_sub(1)
                .ok_or(KeyStoreUnavailable::unavailable())?;
        }
        if !self.is_in(slot, tier) {
            return Ok(None);
        }
        let keys = self.keys.lock().unwrap();
        Ok(keys
            .get(slot.key_id)
            .and_then(|key| VaultMasterKey::from_slice(key)))
    }

    fn store(
        &self,
        slot: KeySlot<'_>,
        key: &VaultMasterKey,
    ) -> Result<Option<KeychainTier>, KeyStoreUnavailable> {
        self.ready()?;
        self.keys
            .lock()
            .unwrap()
            .insert(slot.key_id.to_owned(), *key.expose_master_key());
        let tier = *self.tier.lock().unwrap();
        let mut tiers = self.key_tiers.lock().unwrap();
        tiers.insert(slot.key_id.to_owned(), tier);
        Ok(tier)
    }

    fn delete(
        &self,
        slot: KeySlot<'_>,
        tier: Option<KeychainTier>,
    ) -> Result<(), KeyStoreUnavailable> {
        self.ready()?;
        if self.keeps_keys.load(Ordering::SeqCst) {
            return Err(KeyStoreUnavailable::unavailable());
        }
        if self.is_in(slot, tier) {
            self.keys.lock().unwrap().remove(slot.key_id);
        }
        Ok(())
    }

    fn delete_everywhere(&self, slot: KeySlot<'_>) -> Result<(), KeyStoreUnavailable> {
        for tier in [
            None,
            Some(KeychainTier::DataProtection),
            Some(KeychainTier::LoginKeychain),
        ] {
            self.delete(slot, tier)?;
        }
        if *self.tier.lock().unwrap() == Some(KeychainTier::LoginKeychain) {
            return Err(KeyStoreUnavailable::new(
                KeychainProbeFailure::PermissionDenied,
            ));
        }
        Ok(())
    }

    fn load_note(&self, note: Note<'_>) -> Result<Option<Zeroizing<Vec<u8>>>, KeyStoreUnavailable> {
        self.notes_ready()?;
        let notes = self.notes.lock().unwrap();
        let found = self.keychains(note).into_iter().find_map(|tier| {
            let mut here = notes.iter().filter(|n| n.name == note.name);
            here.find(|n| n.tier == tier)
        });
        Ok(found.map(|note| Zeroizing::new(note.bytes.clone())))
    }

    fn store_note(&self, note: Note<'_>, bytes: &[u8]) -> Result<(), KeyStoreUnavailable> {
        self.notes_ready()?;
        if let Some(look) = &*self.on_store_note.lock().unwrap() {
            look(note.name);
        }
        let tier = self.keychains(note)[0];
        let mut notes = self.notes.lock().unwrap();
        notes.retain(|n| n.name != note.name || n.tier != tier);
        notes.push(FakeNote {
            name: note.name.to_owned(),
            tier,
            bytes: bytes.to_vec(),
        });
        Ok(())
    }

    fn delete_note(&self, note: Note<'_>) -> Result<(), KeyStoreUnavailable> {
        self.notes_ready()?;
        let keychains = self.keychains(note);
        let mut notes = self.notes.lock().unwrap();
        notes.retain(|n| n.name != note.name || !keychains.contains(&n.tier));
        Ok(())
    }
}

fn chosen(
    name: Option<&str>,
    key: Option<&str>,
    passphrase: Option<&str>,
    keyring: bool,
) -> String {
    let backend = VaultBackend::from_settings(BackendSettings {
        name: name.map(|n| Some(n.to_owned())),
        key: key.map(|k| Zeroizing::new(k.to_owned())),
        passphrase: passphrase.map(|p| Zeroizing::new(p.to_owned())),
        has_system_keyring: keyring,
    });
    format!("{backend:?}")
}

#[test]
fn a_backend_is_chosen_explicitly_or_from_a_system_keyring_and_never_guessed() {
    let hex = "ab".repeat(32);
    let (phrase, sealed) = ("a long passphrase", "PassphraseKdf(<redacted>)");
    assert_eq!(chosen(None, None, None, true), "Keyring");
    assert_eq!(chosen(Some("keyring"), None, None, false), "Keyring");
    for (name, key, passphrase, backend) in [
        ("external-provider-only", None, None, "ExternalProviderOnly"),
        ("ephemeral-memory-only", None, None, "EphemeralMemory"),
        ("env-key", Some(&*hex), None, "EnvKey(<redacted>)"),
        ("passphrase-kdf", None, Some(phrase), sealed),
    ] {
        assert_eq!(chosen(Some(name), key, passphrase, true), backend);
    }
    // Headless and unset, a name this build does not know, and missing or bad key material.
    for (name, key, passphrase, keyring) in [
        (None, None, None, false),
        (None, Some(hex.as_str()), Some(phrase), false),
        (Some(""), None, None, true),
        (Some("plaintext"), None, None, true),
        (Some("KEYRING"), None, None, true),
        (Some("env-key"), None, Some(phrase), true),
        (Some("env-key"), Some("abcd"), None, true),
        (Some("env-key"), Some(&*"zz".repeat(32)), None, true),
        (Some("passphrase-kdf"), Some(hex.as_str()), None, true),
        (Some("passphrase-kdf"), None, Some("short"), true),
    ] {
        let got = chosen(name, key, passphrase, keyring);
        assert_eq!(got, "Unconfigured", "{name:?}");
    }
    let not_text = VaultBackend::from_settings(BackendSettings {
        name: Some(None),
        has_system_keyring: true,
        ..Default::default()
    });
    assert!(matches!(not_text, VaultBackend::Unconfigured));
    assert!(VaultBackend::Unconfigured.into_keys().is_none());
    assert!(VaultBackend::ExternalProviderOnly.into_keys().is_none());
}

#[test]
fn test_binaries_never_use_the_real_keyring() {
    assert!(matches!(
        VaultBackend::from_environment(),
        VaultBackend::EphemeralMemory
    ));
}

static STUCK: AtomicUsize = AtomicUsize::new(0);

#[test]
fn a_keyring_that_does_not_answer_is_given_up_on_and_not_asked_again() {
    let (release, held) = mpsc::channel::<()>();
    let slow = bounded(Duration::from_millis(50), &STUCK, move || {
        let _ = held.recv();
        Ok(1)
    });
    let got = slow;
    assert_eq!(
        got,
        Err(KeyStoreUnavailable::new(KeychainProbeFailure::Timeout))
    );
    let started = std::time::Instant::now();
    let refused = bounded(Duration::from_secs(60), &STUCK, || Ok(2));
    let got = refused;
    assert_eq!(
        got,
        Err(KeyStoreUnavailable::new(KeychainProbeFailure::Timeout))
    );
    assert!(started.elapsed() < Duration::from_secs(30));
    release.send(()).unwrap();
    // The first call ends now; wait for its thread to say so.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while STUCK.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep polls a flag its own thread sets, for at most 10 s
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(bounded(Duration::from_secs(60), &STUCK, || Ok(3)), Ok(3));
}

static PANICS: AtomicUsize = AtomicUsize::new(0);

#[test]
fn a_keyring_call_that_panics_is_unavailable() {
    let result: Result<u8, _> = bounded(Duration::from_secs(60), &PANICS, || panic!("driver"));
    assert_eq!(result, Err(KeyStoreUnavailable::unavailable()));
    assert_eq!(PANICS.load(Ordering::SeqCst), 0);
}

fn slot(dir: &Path) -> KeySlot<'_> {
    KeySlot {
        dir,
        vault_id: "vault-1",
        epoch: 1,
        key_id: "k1",
    }
}

fn passphrase(text: &str) -> WrappedKeyStore {
    WrappedKeyStore::passphrase(HostSecret::new(text.to_owned()))
}

#[test]
fn a_wrapped_key_opens_only_with_its_own_secret_slot_and_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let key = VaultMasterKey::from_slice(&[9; 32]).unwrap();
    let env = |byte: u8| WrappedKeyStore::env_key(HostSecret::new([byte; 32]));
    for (right, wrong) in [
        (passphrase("right phrase 1"), passphrase("right phrase 2")),
        (env(1), env(2)),
    ] {
        right.store(slot(dir.path()), &key).unwrap();
        let loaded = right.load(slot(dir.path()), None).unwrap().unwrap();
        assert!(loaded.same_as(&key));
        assert!(wrong.load(slot(dir.path()), None).is_err());

        let other = KeySlot {
            vault_id: "vault-2",
            ..slot(dir.path())
        };
        assert!(right.load(other, None).is_err());

        let path = dir.path().join("vault-key-1-k1.wrapped");
        let file = std::fs::read(&path).unwrap();
        assert!(!file.windows(4).any(|w| w == [9; 4]));
        // Method, parameters, salt and envelope: nothing can be changed. The salt is only worth
        // one Argon2 run here.
        for at in [8, 9, 12, 16, 20, 21, 40, file.len() - 1] {
            let mut changed = file.clone();
            changed[at] ^= 1;
            std::fs::write(&path, &changed).unwrap();
            assert!(right.load(slot(dir.path()), None).is_err(), "byte {at}");
        }
        std::fs::write(&path, &file[..20]).unwrap();
        assert!(right.load(slot(dir.path()), None).is_err());
        right.delete(slot(dir.path()), None).unwrap();
        assert!(right.load(slot(dir.path()), None).unwrap().is_none());
        right.delete(slot(dir.path()), None).unwrap();
    }
}

// The format is on people's disks. These files were made outside this code (Node's crypto) with the
// same inputs, and must open for as long as this version does.
#[test]
fn wrapped_keys_from_disk_keep_opening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault-key-1-k1.wrapped");
    for (store, file) in [
        (
            WrappedKeyStore::env_key(HostSecret::new([1; 32])),
            concat!(
                "474f41544b45593100000000000000000000000000000102030405060708090a0b0c0d0e0f",
                "474f4154564c5432000000020000000000000001000102030405060708090a0b",
                "72d8a0f72e2f918e475b5ae621aab8bb4d4f52ff2aa9e540dda213518f608f5a",
                "136018f521ea2ca5b6f4bfee7bc3e230"
            ),
        ),
        (
            passphrase("correct horse battery"),
            concat!(
                "474f41544b45593101000100000000000300000001000102030405060708090a0b0c0d0e0f",
                "474f4154564c5432000000020000000000000001000102030405060708090a0b",
                "0597737399e459122ff569da36e02c0ee503096dd932205da390f43846886d14",
                "031b4282cc717c7e016fe14601b53303"
            ),
        ),
    ] {
        std::fs::write(&path, crate::vault::envelope::from_hex(file)).unwrap();
        let key = store.load(slot(dir.path()), None).unwrap().unwrap();
        assert_eq!(key.expose_master_key(), &[9; 32]);
    }
}

#[test]
fn master_keys_are_random_and_redacted() {
    let one = VaultMasterKey::random().unwrap();
    let two = VaultMasterKey::random().unwrap();
    assert!(!one.same_as(&two));
    assert_eq!(format!("{one:?}"), "VaultMasterKey(<redacted>)");
}

type Probe = std::thread::JoinHandle<Result<(), KeychainProbeFailure>>;

/// A lookup that has said it waits, and goes on waiting until the sender releases it.
fn waiting_probe(operation: &'static str) -> (mpsc::Sender<()>, Probe) {
    let (release, released) = mpsc::channel::<()>();
    let (wait_tx, wait_rx) = mpsc::channel::<()>();
    let probe = std::thread::spawn(move || {
        run_with_keychain_wait_notice(
            operation,
            Duration::from_millis(10),
            Duration::from_secs(5),
            move |notice| {
                if notice.phase == KeychainWaitPhase::Waiting {
                    let _ = wait_tx.send(());
                }
            },
            move || {
                released.recv().unwrap();
                Ok(())
            },
        )
    });
    let waits = wait_rx.recv_timeout(Duration::from_secs(3));
    waits.expect(operation);
    (release, probe)
}

#[test]
fn real_vault_operations_surface_classified_keychain_failures_and_raii_wait_subscription() {
    let dir = tempfile::tempdir().unwrap();
    let keyring = FakeKeyring::default();
    let vault = crate::vault::ManagedSecretsVault::open_with_keys(
        dir.path().to_path_buf(),
        crate::requests::system_clock(),
        keyring.keys(),
    )
    .expect("open vault");
    assert_eq!(vault.last_keychain_failure(), None);

    // Each failure flows directly through real vault key creation/load, and stays distinct from the others.
    for (name, failure) in [
        ("api_key", KeychainProbeFailure::BiometricAuthRequired),
        ("api_key_2", KeychainProbeFailure::KeychainLocked),
    ] {
        *keyring.refuse_failure.lock().unwrap() = Some(failure);
        let refused = vault.create(crate::vault::CreateManagedSecretInput {
            name: name.into(),
            scope: goat2_contracts::SecretScope::Global,
            domain: None,
            description: None,
            value: goat2_contracts::SecretPlaintext::new("canary"),
        });
        let unavailable = Err(crate::vault::VaultError::Unavailable);
        assert_eq!(refused, unavailable, "{name}");
        assert_eq!(vault.last_keychain_failure(), Some(failure));
    }

    // Lifecycle-bound subscriber receives wait notices asynchronously via the bounded non-blocking
    // dispatcher while alive and unregisters on drop.
    let (notice_tx, notice_rx) = mpsc::channel::<KeychainWaitNotice>();
    let sub = subscribe_keychain_wait_notices(Arc::new(move |notice| {
        let _ = notice_tx.send(notice);
    }));
    let (release, probe) = waiting_probe("raii-sub-probe");
    let first_notice = notice_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("expected Waiting notice via non-blocking subscriber");
    assert_eq!(first_notice.phase, KeychainWaitPhase::Waiting);
    release.send(()).unwrap();
    probe.join().unwrap().unwrap();
    let second_notice = notice_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("expected Cleared notice via non-blocking subscriber");
    assert_eq!(second_notice.phase, KeychainWaitPhase::Cleared);

    drop(sub);
    let (release, probe) = waiting_probe("raii-sub-dropped");
    release.send(()).unwrap();
    probe.join().unwrap().unwrap();
    assert!(
        notice_rx.try_recv().is_err(),
        "dropped KeychainWaitSubscription must receive no further notices"
    );
}

/// The real macOS login keychain code, against a throwaway keychain. Run it with
/// `scripts`-free steps: a HOME of its own whose default keychain is a new one, GOAT2_TESTKIT_HOME naming the same
/// folder, then `GOAT2_TEST_SCRATCH_KEYCHAIN=1 cargo test -p goat2-host-secrets --lib -- --ignored scratch_keychain`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs a HOME with a scratch default keychain"]
fn scratch_keychain_round_trip_reports_its_tier() {
    if std::env::var_os("GOAT2_TEST_SCRATCH_KEYCHAIN").is_none() {
        panic!("refusing to touch the user's own keychain");
    }
    let dir = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let slot = KeySlot {
        dir: dir.path(),
        vault_id: &id,
        epoch: 1,
        key_id: "scratch",
    };
    let keyring = SystemKeyring;
    let key = VaultMasterKey::random().unwrap();
    let tier = keyring.store(slot, &key).unwrap();
    // This test binary has no keychain entitlement.
    assert_eq!(tier, Some(KeychainTier::LoginKeychain));
    assert!(keyring.load(slot, tier).unwrap().unwrap().same_as(&key));
    let next = VaultMasterKey::random().unwrap();
    keyring.store(slot, &next).unwrap();
    assert!(keyring.load(slot, tier).unwrap().unwrap().same_as(&next));
    keyring.delete(slot, tier).unwrap();
    assert!(keyring.load(slot, tier).unwrap().is_none());
    keyring.delete(slot, tier).unwrap();
}

#[test]
fn a_locked_keychain_is_not_asked_for_a_key_again_at_once() {
    let keyring = FakeKeyring::default();
    let keys = keyring.keys().unwrap();
    let slot = KeySlot {
        dir: Path::new("vault"),
        vault_id: "v",
        epoch: 1,
        key_id: "k",
    };
    for failure in [
        KeychainProbeFailure::KeychainLocked,
        KeychainProbeFailure::BiometricAuthRequired,
    ] {
        let before = Instant::now();
        *keyring.refuse_failure.lock().unwrap() = Some(failure);
        assert!(keys.load(slot, None).is_err());
        assert!(keys.backoff.check(before).is_err(), "{failure:?}");
        // Long enough for a slow machine.
        for _ in 0..5 {
            let locked = Err::<(), _>(KeyStoreUnavailable::new(failure));
            keys.backoff.note(&locked, Instant::now());
        }
        *keyring.refuse_failure.lock().unwrap() = None;
        assert_eq!(keys.load(slot, None).unwrap_err().failure, failure);
        assert!(keyring.asked_tiers.lock().unwrap().is_empty());
        keys.backoff.note(&Ok(()), Instant::now());
    }
}
