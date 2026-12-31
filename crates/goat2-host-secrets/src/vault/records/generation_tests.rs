use std::sync::atomic::Ordering;

use goat2_contracts::{
    SecretMetadataPatch, SecretPlaintext, SecretScope, VaultAgentAccessPolicyKnown as Rule,
};

use super::*;
use crate::keyring::tests::{FakeKeyring, FakeNote};
use crate::keyring::{KeychainProbeFailure, VaultBackend};
use crate::migration::stop_at;
use crate::store::FileSecretStore;
use crate::vault::items::VaultPayload;
use crate::vault::{CreateManagedSecretInput, ManagedSecretsVault, VALUE_KEY_PREFIX};

struct Place {
    temp: tempfile::TempDir,
    dir: PathBuf,
    keyring: FakeKeyring,
}

impl Place {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        FileSecretStore::open(&dir).unwrap();
        Self {
            temp,
            dir,
            keyring: FakeKeyring::default(),
        }
    }

    /// A new process: nothing cached.
    fn open(&self) -> ManagedSecretsVault {
        ManagedSecretsVault::open_with_keys(self.dir.clone(), clock(), self.keyring.keys()).unwrap()
    }

    fn copy(&self, name: &str) -> PathBuf {
        let to = self.temp.path().join(name);
        copy_folder(&self.dir, &to);
        to
    }

    fn put_back(&self, copy: &Path) {
        fs::remove_dir_all(&self.dir).unwrap();
        copy_folder(copy, &self.dir);
    }

    /// The one counter in the keyring.
    fn counter(&self) -> Option<Vec<u8>> {
        let notes = self.keyring.notes.lock().unwrap();
        let mut counters = notes.iter().filter(|note| is_counter(note));
        let counter = counters.next().map(|note| note.bytes.clone());
        assert!(counters.next().is_none());
        counter
    }

    fn set_counter(&self, bytes: Option<&[u8]>) {
        let mut notes = self.keyring.notes.lock().unwrap();
        let at = notes.iter().position(is_counter).unwrap();
        match bytes {
            Some(bytes) => notes[at].bytes = bytes.to_vec(),
            None => drop(notes.remove(at)),
        }
    }

    fn staged(&self) -> bool {
        let notes = self.keyring.notes.lock().unwrap();
        notes.iter().any(|note| note.name.ends_with("~staging"))
    }

    fn keys(&self) -> usize {
        self.keyring.keys.lock().unwrap().len()
    }
}

fn is_counter(note: &FakeNote) -> bool {
    note.name.ends_with("-generation")
}

fn clock() -> crate::requests::Clock {
    Arc::new(|| 1_764_637_200_000)
}

fn copy_folder(from: &Path, to: &Path) {
    FileSecretStore::open(to).unwrap();
    for name in folder_names(from).unwrap() {
        fs::copy(from.join(&name), to.join(&name)).unwrap();
    }
}

fn add(vault: &ManagedSecretsVault, name: &str) -> Result<String, VaultError> {
    let entry = vault.create(CreateManagedSecretInput {
        name: name.into(),
        scope: SecretScope::Global,
        domain: None,
        description: None,
        value: SecretPlaintext::new(format!("value-of-{name}")),
    })?;
    Ok(entry.id)
}

fn value(vault: &ManagedSecretsVault, name: &str) -> Result<Option<String>, VaultError> {
    let value = vault.read_secret_value_by_name(name)?;
    Ok(value.map(|value| value.as_str().to_owned()))
}

fn has(vault: &ManagedSecretsVault, name: &str) {
    assert_eq!(value(vault, name), Ok(Some(format!("value-of-{name}"))));
}

#[test]
fn an_older_copy_of_the_folder_is_refused_and_the_newer_one_opens_again() {
    let place = Place::new();
    let vault = place.open();
    let first = add(&vault, "FIRST").unwrap();
    let older = place.copy("older");
    vault.revoke(&first).unwrap();
    // The revoked value does not come back, also when nothing else changed after it.
    let revoked = place.copy("revoked");
    place.put_back(&older);
    assert_eq!(value(&place.open(), "FIRST"), Err(VaultError::Unavailable));
    place.put_back(&revoked);
    add(&vault, "SECOND").unwrap();
    let newer = place.copy("newer");

    place.put_back(&older);
    // In the process that made the change, and in a new one.
    for vault in [vault, place.open()] {
        assert_eq!(value(&vault, "FIRST"), Err(VaultError::Unavailable));
        assert_eq!(add(&vault, "THIRD"), Err(VaultError::Unavailable));
    }
    place.put_back(&newer);
    has(&place.open(), "SECOND");
}

#[test]
fn a_folder_without_its_generation_file_is_refused() {
    let place = Place::new();
    add(&place.open(), "KEPT").unwrap();
    let file = place.dir.join(GENERATION_FILE);
    let good = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    assert_eq!(value(&place.open(), "KEPT"), Err(VaultError::Unavailable));
    fs::write(&file, &good[..good.len() - 1]).unwrap();
    assert_eq!(value(&place.open(), "KEPT"), Err(VaultError::Unavailable));
    fs::write(&file, good).unwrap();
    has(&place.open(), "KEPT");
}

#[test]
fn a_counter_that_is_not_a_counter_is_refused_and_stays() {
    let place = Place::new();
    add(&place.open(), "KEPT").unwrap();
    let good = place.counter().unwrap();
    let mut other_kind = good.clone();
    other_kind[0] ^= 1;
    for bad in [&b""[..], b"3", &good[..good.len() - 1], &other_kind] {
        place.set_counter(Some(bad));
        let vault = place.open();
        assert_eq!(value(&vault, "KEPT"), Err(VaultError::Unavailable));
        assert_eq!(add(&vault, "NEW"), Err(VaultError::Unavailable));
        assert_eq!(place.counter().unwrap(), bad, "never repaired by guessing");
    }
    place.set_counter(Some(&good));
    has(&place.open(), "KEPT");
}

#[test]
fn a_locked_or_failing_keychain_refuses_and_changes_nothing() {
    let place = Place::new();
    let vault = place.open();
    let id = add(&vault, "KEPT").unwrap();
    let before = place.counter();
    for failure in [
        KeychainProbeFailure::KeychainLocked,
        KeychainProbeFailure::Unavailable,
        KeychainProbeFailure::Timeout,
    ] {
        // Only the counter cannot be read; the key is cached or would load.
        *place.keyring.refuse_notes.lock().unwrap() = Some(failure);
        assert_eq!(value(&place.open(), "KEPT"), Err(VaultError::Unavailable));
        let rotated = vault.rotate(&id, SecretPlaintext::new("changed"));
        assert_eq!(rotated.unwrap_err(), VaultError::Unavailable);
        assert_eq!(vault.last_keychain_failure(), Some(failure));
        *place.keyring.refuse_notes.lock().unwrap() = None;
        has(&place.open(), "KEPT");
        assert_eq!(place.counter(), before);
    }
}

#[test]
fn a_missing_counter_is_zero_only_when_the_keychain_can_be_read() {
    let place = Place::new();
    // The vault of an older release: neither a generation nor a counter.
    add(&place.open(), "KEPT").unwrap();
    fs::remove_file(place.dir.join(GENERATION_FILE)).unwrap();
    place.set_counter(None);
    has(&place.open(), "KEPT");
    assert_eq!(place.counter(), None, "reading makes no counter");

    // The key loads, the counter is reported missing, and then the keychain stops answering for the key.
    *place.keyring.loads_left.lock().unwrap() = Some(1);
    let vault = place.open();
    assert_eq!(value(&vault, "KEPT"), Err(VaultError::Unavailable));
    *place.keyring.loads_left.lock().unwrap() = None;
    has(&vault, "KEPT");
    // The same before a change, which would otherwise start a counter of its own.
    *place.keyring.loads_left.lock().unwrap() = Some(0);
    assert_eq!(add(&vault, "NEXT"), Err(VaultError::Unavailable));
    *place.keyring.loads_left.lock().unwrap() = None;

    add(&vault, "NEXT").unwrap();
    assert!(place.counter().is_some());
    has(&place.open(), "NEXT");
}

#[test]
fn the_folder_is_complete_before_the_counter_advances() {
    let place = Place::new();
    let vault = place.open();
    add(&vault, "FIRST").unwrap();
    let dir = place.dir.clone();
    let looked = Arc::new(Mutex::new(Vec::new()));
    let seen = looked.clone();
    let before = fs::read(dir.join(GENERATION_FILE)).unwrap();
    *place.keyring.on_store_note.lock().unwrap() = Some(Box::new(move |name: &str| {
        if name.ends_with("-generation") {
            let index = fs::read_to_string(dir.join("managed-secrets.json")).unwrap();
            let generation = fs::read(dir.join(GENERATION_FILE)).unwrap();
            let records = folder_names(&dir).unwrap();
            let records = records.iter().filter(|name| name.ends_with(RECORD_SUFFIX));
            let complete = index.contains("SECOND") && generation != before;
            seen.lock().unwrap().push((complete, records.count()));
        }
    }));
    add(&vault, "SECOND").unwrap();
    assert_eq!(*looked.lock().unwrap(), [(true, 2)]);
}

#[test]
fn a_change_cut_off_around_the_counter_is_undone_and_the_vault_still_opens() {
    for point in ["generation-written", "generation-counted"] {
        let place = Place::new();
        let vault = place.open();
        let id = add(&vault, "KEPT").unwrap();
        stop_at(point, 0);
        let changed = vault.rotate(&id, SecretPlaintext::new("changed"));
        assert_eq!(changed.unwrap_err(), VaultError::Storage, "{point}");
        stop_at(point, 0);
        assert_eq!(add(&vault, "NEW"), Err(VaultError::Storage), "{point}");
        for vault in [vault, place.open()] {
            has(&vault, "KEPT");
            assert_eq!(vault.list().unwrap().len(), 1, "{point}");
        }
        add(&place.open(), "NEW").unwrap();
        has(&place.open(), "NEW");
    }
}

#[test]
fn a_crash_before_the_counter_advances_lets_it_catch_up() {
    let place = Place::new();
    let vault = place.open();
    add(&vault, "FIRST").unwrap();
    let behind = place.counter().unwrap();
    add(&vault, "SECOND").unwrap();
    let current = place.counter().unwrap();
    assert_ne!(behind, current);
    // The folder of the finished change with the counter from before it, as a crash between the two leaves them.
    place.set_counter(Some(&behind));
    let vault = place.open();
    has(&vault, "SECOND");
    assert_eq!(place.counter().unwrap(), behind, "reading writes nothing");
    let older = place.copy("older");
    add(&vault, "THIRD").unwrap();
    assert!(place.counter().unwrap() > current);
    place.put_back(&older);
    assert_eq!(value(&place.open(), "SECOND"), Err(VaultError::Unavailable));
}

#[test]
fn a_change_by_another_process_needs_no_keychain_to_be_read() {
    let place = Place::new();
    let (vault, other) = (place.open(), place.open());
    add(&vault, "FIRST").unwrap();
    has(&other, "FIRST");
    add(&vault, "SECOND").unwrap();
    // This process has seen the vault. A keychain that locks now takes nothing away.
    place.keyring.refuses.store(true, Ordering::SeqCst);
    has(&other, "SECOND");
    assert_eq!(add(&other, "THIRD"), Err(VaultError::Unavailable));
    place.keyring.refuses.store(false, Ordering::SeqCst);
    add(&other, "THIRD").unwrap();
    has(&vault, "THIRD");
}

#[test]
fn a_copied_or_moved_folder_goes_on_by_itself() {
    let mut place = Place::new();
    add(&place.open(), "SHARED").unwrap();
    let twin = place.copy("twin");
    let original = std::mem::replace(&mut place.dir, twin);
    for n in 0..3 {
        add(&place.open(), &format!("TWIN_{n}")).unwrap();
    }
    let twin = std::mem::replace(&mut place.dir, original);
    add(&place.open(), "ORIGINAL").unwrap();
    has(&place.open(), "SHARED");
    place.dir = twin;
    has(&place.open(), "TWIN_2");
}

#[test]
fn the_counter_and_staged_keys_follow_the_keychain_of_the_key() {
    let place = Place::new();
    let tier = |tier| *place.keyring.tier.lock().unwrap() = Some(tier);
    let counter_tiers = || {
        let notes = place.keyring.notes.lock().unwrap();
        let counters = notes.iter().filter(|note| is_counter(note));
        counters.map(|note| note.tier).collect::<Vec<_>>()
    };
    tier(KeychainTier::LoginKeychain);
    let vault = place.open();
    add(&vault, "FIRST").unwrap();
    let older = place.copy("older");

    // The app is signed now. The key is still in the login keychain, and so is its counter.
    tier(KeychainTier::DataProtection);
    add(&place.open(), "SECOND").unwrap();
    assert_eq!(counter_tiers(), [Some(KeychainTier::LoginKeychain)]);
    let newer = place.copy("newer");
    place.put_back(&older);
    assert_eq!(value(&place.open(), "FIRST"), Err(VaultError::Unavailable));
    place.put_back(&newer);

    // A rotation moves both, and an older copy stays refused.
    place.open().rotate_master_key().unwrap();
    assert_eq!(counter_tiers(), [Some(KeychainTier::DataProtection)]);
    assert_eq!((place.keys(), place.staged()), (1, false));
    has(&place.open(), "SECOND");
    place.put_back(&newer);
    assert_eq!(value(&place.open(), "SECOND"), Err(VaultError::Unavailable));
}

#[test]
fn a_staged_key_stays_listed_until_every_keychain_answered() {
    let place = Place::new();
    *place.keyring.tier.lock().unwrap() = Some(KeychainTier::LoginKeychain);
    add(&place.open(), "KEPT").unwrap();
    stop_at("next-key-stored", 0);
    assert!(place.open().rotate_master_key().is_err());
    // This build cannot ask the data protection keychain, where a signed one could have put the key.
    add(&place.open(), "NEXT").unwrap();
    assert_eq!((place.keys(), place.staged()), (1, true));
    *place.keyring.tier.lock().unwrap() = Some(KeychainTier::DataProtection);
    add(&place.open(), "LAST").unwrap();
    assert_eq!((place.keys(), place.staged()), (1, false));
}

#[test]
fn nothing_is_sealed_under_a_key_that_is_still_staged() {
    let mut place = Place::new();
    // The state names the key, and then the staging list cannot be changed.
    let refuse = place.keyring.refuse_notes.clone();
    let state = place.dir.join(STATE_FILE);
    let watched = place.keyring.clone();
    stop_at("state-created", 0);
    assert!(add(&place.open(), "NEVER").is_err());
    assert!(state.exists() && place.staged());
    *refuse.lock().unwrap() = Some(KeychainProbeFailure::Timeout);
    assert_eq!(add(&place.open(), "NEVER"), Err(VaultError::Unavailable));
    let sealed = |place: &Place| {
        let names = folder_names(&place.dir).unwrap();
        names.iter().any(|name| name.ends_with(RECORD_SUFFIX))
    };
    assert!(!sealed(&place), "a value was sealed under a staged key");
    *refuse.lock().unwrap() = None;
    // Stopped right after a value was sealed: the key had left the list before that.
    stop_at("value-replaced", 0);
    assert!(place.staged());
    assert_eq!(add(&place.open(), "NEVER"), Err(VaultError::Storage));
    assert!(!place.staged(), "a value was sealed under a staged key");

    // Once the vault holds a value its key is off the list, so a new vault at the same path cannot cost it the key.
    add(&place.open(), "KEPT").unwrap();
    assert!(sealed(&place) && !place.staged());
    let aside = place.temp.path().join("aside");
    fs::rename(&place.dir, &aside).unwrap();
    FileSecretStore::open(&place.dir).unwrap();
    add(&place.open(), "OTHER").unwrap();
    assert_eq!(watched.keys.lock().unwrap().len(), 2);
    place.dir = aside;
    has(&place.open(), "KEPT");
}

#[test]
fn a_revoke_does_not_make_an_older_copy_pass() {
    let place = Place::new();
    let vault = place.open();
    let first = add(&vault, "FIRST").unwrap();
    let older = place.copy("older");
    add(&vault, "SECOND").unwrap();
    let counter = place.counter();
    place.put_back(&older);
    place.open().revoke(&first).unwrap();
    assert_eq!(place.counter(), counter);
    assert_eq!(value(&place.open(), "SECOND"), Ok(None));
}

#[test]
fn a_revoke_works_without_the_key_store() {
    let place = Place::new();
    let vault = place.open();
    let id = add(&vault, "GONE").unwrap();
    place.keyring.refuses.store(true, Ordering::SeqCst);
    vault.revoke(&id).unwrap();
    place.keyring.refuses.store(false, Ordering::SeqCst);
    assert_eq!(value(&place.open(), "GONE"), Ok(None));
    add(&place.open(), "NEXT").unwrap();
}

#[test]
fn a_rotation_keeps_the_generation_going_and_is_counted_itself() {
    // A record of a newer version makes the rotation keep the old key, so only the count refuses the older copy.
    for (newer_record, keys, change_after) in [(false, 1, true), (true, 2, false)] {
        let place = Place::new();
        let vault = place.open();
        add(&vault, "KEPT").unwrap();
        let older = place.copy("older");
        if newer_record {
            fs::write(place.dir.join("something-newer.vault"), b"newer").unwrap();
        }
        vault.rotate_master_key().unwrap();
        assert_eq!(place.keys(), keys);
        has(&place.open(), "KEPT");
        if change_after {
            add(&place.open(), "NEXT").unwrap();
        }
        place.put_back(&older);
        let old = value(&place.open(), "KEPT");
        assert_eq!(old, Err(VaultError::Unavailable), "{keys} keys");
    }
}

#[test]
fn a_headless_backend_keeps_its_counter_outside_the_folder() {
    let place = Place::new();
    let open = || {
        let backend = VaultBackend::EnvKey(HostSecret::new([5; 32]));
        ManagedSecretsVault::open_with_backend(&place.dir, clock(), backend).unwrap()
    };
    let vault = open();
    add(&vault, "FIRST").unwrap();
    let older = place.copy("older");
    add(&vault, "SECOND").unwrap();
    let files = place.temp.path().join("secret-files");
    let counters: Vec<_> = folder_names(&files).unwrap();
    assert_eq!(counters.len(), 1, "{counters:?}");
    let counter = files.join(&counters[0]);
    assert!(goat2_engine_api::private_fs::is_private_as_made(&counter).unwrap());

    let good = fs::read(&counter).unwrap();
    fs::write(&counter, b"9").unwrap();
    assert_eq!(value(&open(), "FIRST"), Err(VaultError::Unavailable));
    fs::remove_file(&counter).unwrap();
    fs::create_dir(&counter).unwrap();
    assert_eq!(value(&open(), "FIRST"), Err(VaultError::Unavailable));
    fs::remove_dir(&counter).unwrap();
    fs::write(&counter, good).unwrap();
    has(&open(), "SECOND");

    place.put_back(&older);
    assert_eq!(value(&open(), "FIRST"), Err(VaultError::Unavailable));
}

#[test]
fn a_key_left_by_a_crash_goes_only_after_a_committed_write() {
    let place = Place::new();
    let vault = place.open();
    add(&vault, "KEPT").unwrap();
    assert_eq!((place.keys(), place.staged()), (1, false));
    stop_at("next-key-stored", 0);
    assert!(vault.rotate_master_key().is_err());
    assert_eq!((place.keys(), place.staged()), (2, true));

    // Reading is no reason to delete, and neither is a write that fails.
    let vault = place.open();
    has(&vault, "KEPT");
    stop_at("generation-written", 0);
    assert!(add(&vault, "FAILED").is_err());
    assert_eq!((place.keys(), place.staged()), (2, true));

    let vault = place.open();
    add(&vault, "NEXT").unwrap();
    assert_eq!((place.keys(), place.staged()), (1, false));
    has(&place.open(), "KEPT");
}

#[test]
fn a_key_of_a_vault_that_never_came_to_be_goes_too() {
    let place = Place::new();
    stop_at("key-stored", 0);
    assert!(add(&place.open(), "LOST").is_err());
    assert_eq!((place.keys(), place.staged()), (1, true));
    add(&place.open(), "KEPT").unwrap();
    assert_eq!((place.keys(), place.staged()), (1, false));
    has(&place.open(), "KEPT");
}

#[test]
fn an_unnamed_key_that_cannot_be_deleted_stays_staged_for_the_next_write() {
    let place = Place::new();
    let vault = place.open();
    add(&vault, "KEPT").unwrap();
    place.keyring.keeps_keys.store(true, Ordering::SeqCst);
    vault.rotate_master_key().unwrap();
    assert_eq!((place.keys(), place.staged()), (2, true));
    place.keyring.keeps_keys.store(false, Ordering::SeqCst);
    add(&place.open(), "NEXT").unwrap();
    assert_eq!((place.keys(), place.staged()), (1, false));
    has(&place.open(), "KEPT");
}

#[test]
fn a_passphrase_is_checked_against_the_file_alone() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("secrets");
    const RIGHT: &str = "correct horse battery";
    const WRONG: &str = "correct horse batterz";
    let open = |text: &str| {
        let backend = VaultBackend::PassphraseKdf(HostSecret::new(text.to_owned()));
        ManagedSecretsVault::open_with_backend(&dir, clock(), backend).unwrap()
    };
    let verify = |vault: &ManagedSecretsVault, text: &str| {
        vault.verify_passphrase(HostSecret::new(text.to_owned()))
    };
    let vault = open(RIGHT);
    let early = verify(&vault, RIGHT);
    assert_eq!(early, Err(VaultError::Unavailable), "there is no vault yet");
    add(&vault, "KEPT").unwrap();

    // The cached key opens nothing for a wrong candidate, and asking changes nothing.
    let files = || {
        let names = folder_names(&dir).unwrap().into_iter();
        names
            .map(|name| (fs::read(dir.join(&name)).unwrap(), name))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = files();
    assert_eq!(verify(&vault, WRONG), Ok(false));
    assert_eq!(verify(&vault, RIGHT), Ok(true));
    assert_eq!(vault.last_keychain_failure(), None);
    assert!(files() == before);

    // A process set up with the wrong passphrase: the right one verifies and still unlocks nothing.
    let wrong = open(WRONG);
    assert_eq!(value(&wrong, "KEPT"), Err(VaultError::Unavailable));
    let failure = wrong.last_keychain_failure();
    assert!(failure.is_some());
    assert_eq!(verify(&wrong, RIGHT), Ok(true));
    assert_eq!(wrong.last_keychain_failure(), failure);
    assert_eq!(value(&wrong, "KEPT"), Err(VaultError::Unavailable));

    // While another process holds the vault.
    let other_backend = VaultBackend::EnvKey(HostSecret::new([5; 32]));
    let core = VaultCore::new(&dir, other_backend.into_keys().unwrap());
    let held = core.hold().unwrap();
    assert_eq!(verify(&vault, RIGHT), Ok(true));
    drop(held);

    // A damaged file is no wrong passphrase.
    let names = folder_names(&dir).unwrap();
    let mut names = names.iter();
    let wrapped = names.find(|name| name.ends_with(".wrapped")).unwrap();
    fs::write(dir.join(wrapped), b"torn").unwrap();
    assert_eq!(verify(&vault, RIGHT), Err(VaultError::Unavailable));

    let place = Place::new();
    let other = place.open();
    add(&other, "KEPT").unwrap();
    let not_a_passphrase = verify(&other, RIGHT);
    assert_eq!(not_a_passphrase, Err(VaultError::Unavailable));
}

fn set_rule(vault: &ManagedSecretsVault, id: &str, rule: Rule) -> Result<(), VaultError> {
    let patch = SecretMetadataPatch {
        agent_access: Some(rule),
        ..Default::default()
    };
    vault.update_metadata(id, patch).map(drop)
}

fn record_of(place: &Place, id: &str) -> PathBuf {
    place
        .dir
        .join(sealed_name(&format!("{VALUE_KEY_PREFIX}{id}")))
}

/// In this process and in a new one, nothing gets the value without asking.
#[track_caller]
fn asks(place: &Place, vault: &ManagedSecretsVault, id: &str) {
    for vault in [vault, &place.open()] {
        assert!(
            vault
                .record_use(id, None, "https://a.example", true)
                .is_err()
        );
    }
}

#[test]
fn an_older_record_put_back_never_loosens_the_rule_of_its_owner() {
    // The raw value from before any rule, an item that was free to use, and a rule that was tightened.
    for (before, after) in [
        (None, Rule::NeverShare),
        (None, Rule::AskEveryTime),
        (Some(Rule::AutoUse), Rule::NeverShare),
        (Some(Rule::AskEveryTime), Rule::NeverShare),
    ] {
        let place = Place::new();
        let vault = place.open();
        let id = add(&vault, "RULED").unwrap();
        if let Some(rule) = before {
            set_rule(&vault, &id, rule).unwrap();
        }
        let record = record_of(&place, &id);
        let older = fs::read(&record).unwrap();
        set_rule(&vault, &id, after).unwrap();
        let current = fs::read(&record).unwrap();
        fs::write(&record, &older).unwrap();
        // Another change does not make the older rule the current one.
        add(&vault, "OTHER").unwrap();
        asks(&place, &vault, &id);
        if after == Rule::NeverShare {
            let read = value(&place.open(), "RULED");
            assert!(!matches!(read, Ok(Some(_))), "{before:?}");
        }
        // The record itself opens again, and its owner can still loosen the rule.
        fs::write(&record, &current).unwrap();
        set_rule(&vault, &id, Rule::AutoUse).unwrap();
        has(&place.open(), "RULED");
        // A new key seals the older record again, and its rule still does not count.
        set_rule(&vault, &id, after).unwrap();
        fs::write(&record, &older).unwrap();
        let _ = vault.rotate_master_key();
        asks(&place, &vault, &id);
    }
}

#[test]
fn an_older_record_put_back_while_a_rule_is_saved_does_not_count() {
    for before in [None, Some(Rule::AutoUse)] {
        let place = Place::new();
        let vault = place.open();
        let id = add(&vault, "RULED").unwrap();
        if let Some(rule) = before {
            set_rule(&vault, &id, rule).unwrap();
        }
        let path = record_of(&place, &id);
        let older = fs::read(&path).unwrap();
        // The new record is sealed, and the older one is back before the rule is repeated.
        let item = VaultItem {
            name: "RULED".into(),
            domain: None,
            access: Some(VaultAgentAccessPolicy::NeverShare),
            payload: VaultPayload::Secret("value".into()),
        };
        let record = migration::managed_record(&vault.list().unwrap()[0]);
        {
            let held = vault.core.hold().unwrap();
            let mut unlocked = vault.core.unlock_to_write(&held).unwrap();
            unlocked.allow_items().unwrap();
            let plain = serde_json::to_vec(&item).unwrap();
            let swap = || fs::write(&path, &older).map_err(|_| VaultError::Storage);
            let saved = unlocked.replace_record(Format::Item, &record, &plain, swap, || {});
            saved.unwrap();
        }
        asks(&place, &vault, &id);
    }
}

#[test]
fn a_change_of_a_rule_that_did_not_finish_leaves_the_stricter_one() {
    // The first rule stays when only the counter is missing, but the owner hears of it and a next try completes it.
    let place = Place::new();
    let vault = place.open();
    let id = add(&vault, "RULED").unwrap();
    stop_at("generation-written", 0);
    assert!(set_rule(&vault, &id, Rule::NeverShare).is_err());
    asks(&place, &vault, &id);
    assert_eq!(
        vault.history(Some(&id), None).unwrap().0.len(),
        2,
        "created and changed"
    );
    let counter = place.counter();
    set_rule(&vault, &id, Rule::NeverShare).unwrap();
    assert_ne!(place.counter(), counter);

    let place = Place::new();
    let vault = place.open();
    let id = add(&vault, "RULED").unwrap();
    let record = record_of(&place, &id);
    set_rule(&vault, &id, Rule::AutoUse).unwrap();
    let (loose, counter) = (fs::read(&record).unwrap(), place.counter().unwrap());
    let generation = fs::read(place.dir.join(GENERATION_FILE)).unwrap();
    set_rule(&vault, &id, Rule::NeverShare).unwrap();
    // A crash right after the stricter record: the next change of anything repeats its rule.
    fs::write(place.dir.join(GENERATION_FILE), generation).unwrap();
    place.set_counter(Some(&counter));
    let vault = place.open();
    add(&vault, "OTHER").unwrap();
    let strict = fs::read(&record).unwrap();
    fs::write(&record, &loose).unwrap();
    asks(&place, &vault, &id);
    // The counter does not take the looser rule.
    fs::write(&record, strict).unwrap();
    stop_at("generation-written", 0);
    assert!(set_rule(&vault, &id, Rule::AutoUse).is_err());
    fs::write(&record, &loose).unwrap();
    asks(&place, &vault, &id);
}
