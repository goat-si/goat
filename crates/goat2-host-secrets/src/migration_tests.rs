use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_contracts::{KeychainTier, SecretPlaintext, SecretScope};

use super::*;
use crate::keyring::VaultBackend;
use crate::keyring::tests::FakeKeyring;
use crate::vault::{CreateManagedSecretInput, ManagedSecretsVault};

thread_local! {
    /// The crash point to stop at, and how many times to pass it first.
    static STOP: RefCell<Option<(&'static str, usize)>> = const { RefCell::new(None) };
    static SEEN: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn crash_point(name: &'static str) -> Result<(), VaultError> {
    SEEN.with_borrow_mut(|seen| seen.push(name));
    STOP.with_borrow_mut(|stop| match stop {
        Some((at, 0)) if *at == name => {
            *stop = None;
            Err(VaultError::Storage)
        }
        Some((at, left)) if *at == name => {
            *left -= 1;
            Ok(())
        }
        _ => Ok(()),
    })
}

const VALUES: [(&str, &str); 3] = [
    ("sec_0000000000000000000000000000000a", "CANARY-first"),
    ("sec_0000000000000000000000000000000b", "CANARY-second"),
    ("sec_0000000000000000000000000000000c", "CANARY-third"),
];
const SEAL_KEY: [u8; 32] = *b"CANARY-oauth-seal-key-32-bytes!!";

struct Folder {
    _temp: tempfile::TempDir,
    dir: PathBuf,
    keyring: FakeKeyring,
}

impl Folder {
    /// What an older version left: plaintext values, their metadata, and the OAuth seal key.
    fn old() -> Self {
        let folder = Self::empty();
        let store = FileSecretStore::open(&folder.dir).unwrap();
        let entries: Vec<_> = VALUES
            .iter()
            .enumerate()
            .map(|(n, (id, value))| {
                store
                    .create(&format!("{VALUE_KEY_PREFIX}{id}"), value.as_bytes())
                    .unwrap();
                serde_json::json!({
                    "id": id, "name": format!("KEY_{n}"), "scope": "provider",
                    "domain": "API.example.com", "source": "local_vault",
                    "createdAt": "2026-12-02T01:00:00Z"
                })
            })
            .collect();
        store.create(MCP_OAUTH_KEY_NAME, &SEAL_KEY).unwrap();
        let index = serde_json::json!({ "entries": entries });
        std::fs::write(folder.dir.join("managed-secrets.json"), index.to_string()).unwrap();
        folder
    }

    fn empty() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secrets");
        FileSecretStore::open(&dir).unwrap();
        Self {
            _temp: temp,
            dir,
            keyring: FakeKeyring::default(),
        }
    }

    /// A new process: nothing cached.
    fn open(&self) -> Result<ManagedSecretsVault, VaultError> {
        ManagedSecretsVault::open_with_keys(
            self.dir.clone(),
            Arc::new(|| 1_764_637_200_000),
            self.keyring.keys(),
        )
    }

    fn core(&self) -> VaultCore {
        VaultCore::new(&self.dir, self.keyring.keys().unwrap())
    }

    fn values(&self) -> Vec<Option<String>> {
        let vault = self.open().unwrap();
        (0..VALUES.len())
            .map(|n| {
                vault
                    .read_secret_value_by_name(&format!("KEY_{n}"))
                    .unwrap()
                    .map(|value| value.as_str().to_owned())
            })
            .collect()
    }

    fn has_every_value(&self) {
        let expected: Vec<_> = VALUES.iter().map(|(_, v)| Some((*v).to_owned())).collect();
        assert_eq!(self.values(), expected);
        let key = self.core().open_record(&oauth_key_record()).unwrap();
        assert_eq!(key.unwrap().expose().as_slice(), SEAL_KEY);
    }

    /// No file in the folder holds a value.
    fn has_no_plaintext(&self) {
        for name in folder_names(&self.dir).unwrap() {
            let bytes = std::fs::read(self.dir.join(&name)).unwrap();
            assert!(!bytes.windows(6).any(|w| w == b"CANARY"), "{name}");
        }
    }

    fn plaintext(&self, name: &str) -> PathBuf {
        plaintext_path(&self.dir, name)
    }

    fn index(&self) -> PathBuf {
        self.dir.join("managed-secrets.json")
    }

    /// Every file with its bytes, and every key in the keyring.
    fn snapshot(&self) -> impl PartialEq + use<> {
        let files: std::collections::BTreeMap<_, _> = folder_names(&self.dir)
            .unwrap()
            .into_iter()
            .map(|name| (name.clone(), std::fs::read(self.dir.join(name)).unwrap()))
            .collect();
        (files, self.keyring.keys.lock().unwrap().clone())
    }
}

use crate::vault::records::VaultCore;

pub(crate) fn stop_at(name: &'static str, after: usize) {
    STOP.with_borrow_mut(|stop| *stop = Some((name, after)));
}

fn stopped() -> bool {
    STOP.with_borrow(Option::is_none)
}

#[test]
fn plaintext_is_sealed_on_the_first_open() {
    let folder = Folder::old();
    folder.open().unwrap();
    folder.has_no_plaintext();
    folder.has_every_value();
    assert!(plaintext_names(&folder.dir).unwrap().is_empty());
    assert!(!folder.dir.join(JOURNAL_FILE).exists());
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 1);
}

#[test]
fn a_migration_cut_off_anywhere_loses_nothing_and_is_finished_later() {
    for (point, times) in [
        ("key-stored", 1),
        ("state-created", 1),
        ("record-sealed", 4),
        ("record-journaled", 4),
        ("plaintext-removed", 4),
        ("migration-complete", 1),
    ] {
        for after in 0..times {
            let folder = Folder::old();
            stop_at(point, after);
            assert!(folder.open().is_err(), "{point} {after}");
            assert!(stopped(), "{point} {after} was not reached");
            folder.has_every_value();
            folder.has_no_plaintext();
            assert!(!folder.open().unwrap().status().unwrap().migrating);
        }
    }
}

#[test]
fn a_torn_journal_line_counts_as_not_written() {
    let folder = Folder::old();
    stop_at("record-journaled", 1);
    assert!(folder.open().is_err());
    let journal = folder.dir.join(JOURNAL_FILE);
    let bytes = std::fs::read(&journal).unwrap();
    std::fs::write(&journal, &bytes[..bytes.len() - 3]).unwrap();
    assert_eq!(read_journal(&folder.dir).unwrap().len(), 1);
    folder.has_every_value();
    folder.has_no_plaintext();
}

#[test]
fn a_plaintext_changed_after_it_was_sealed_is_not_used() {
    let folder = Folder::old();
    // Stop once the first managed secret is in the journal and its plaintext is still there.
    let first = format!("{VALUE_KEY_PREFIX}{}", VALUES[0].0);
    stop_at("record-journaled", 0);
    assert!(folder.open().is_err());
    assert!(read_journal(&folder.dir).unwrap().contains(&first));
    std::fs::write(folder.plaintext(&first), b"swapped").unwrap();
    let vault = folder.open().unwrap();
    assert_eq!(
        vault.read_secret_value_by_name("KEY_0"),
        Err(VaultError::Storage)
    );
    // The other records are unaffected, and removing the stray file brings the value back.
    assert!(vault.read_secret_value_by_name("KEY_1").unwrap().is_some());
    std::fs::remove_file(folder.plaintext(&first)).unwrap();
    folder.has_every_value();
}

#[test]
fn plaintext_beside_a_finished_vault_is_refused_until_the_person_sets_a_value() {
    let folder = Folder::old();
    folder.open().unwrap();
    let first = format!("{VALUE_KEY_PREFIX}{}", VALUES[0].0);
    std::fs::write(folder.plaintext(&first), b"downgraded").unwrap();
    let vault = folder.open().unwrap();
    assert_eq!(vault.status().unwrap().plaintext_left, 1);
    assert_eq!(
        vault.read_secret_value_by_name("KEY_0"),
        Err(VaultError::Storage)
    );
    assert!(folder.plaintext(&first).exists(), "never taken in silently");

    vault
        .rotate(VALUES[0].0, SecretPlaintext::new("set-again"))
        .unwrap();
    assert!(!folder.plaintext(&first).exists());
    let value = vault.read_secret_value_by_name("KEY_0").unwrap().unwrap();
    assert_eq!(value.as_str(), "set-again");
    assert_eq!(vault.status().unwrap().plaintext_left, 0);
}

#[test]
fn an_older_version_that_ran_in_between_does_not_lock_the_oauth_key() {
    let folder = Folder::old();
    folder.open().unwrap();
    // The older version found no key it knows and made its own.
    let stray = folder.plaintext(MCP_OAUTH_KEY_NAME);
    std::fs::write(&stray, [1; 32]).unwrap();
    let mut kept = Vec::new();
    let key = folder
        .core()
        .random_record(&oauth_key_record(), |key| {
            kept = key.to_vec();
            Ok(())
        })
        .unwrap();
    assert_eq!(kept, SEAL_KEY);
    assert_eq!(key.expose().as_slice(), SEAL_KEY);
    assert!(!stray.exists());
    folder.has_every_value();

    // Without a sealed key a new one is made; the plaintext is not taken in. It stays until what it
    // sealed was dealt with.
    std::fs::write(&stray, [1; 32]).unwrap();
    std::fs::remove_file(folder.dir.join(format!("{MCP_OAUTH_KEY_NAME}.vault"))).unwrap();
    let refused = |_: &[u8]| Err(VaultError::Storage);
    let core = folder.core();
    assert!(core.random_record(&oauth_key_record(), refused).is_err());
    assert!(stray.exists());
    let made = core.random_record(&oauth_key_record(), |_| Ok(())).unwrap();
    assert_ne!(made.expose().as_slice(), [1; 32]);
    assert!(!stray.exists());
}

#[test]
fn a_rotation_keeps_records_this_version_does_not_know() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let newer = folder.dir.join("something-newer.vault");
    std::fs::write(&newer, b"sealed by a newer version").unwrap();
    vault.rotate_master_key().unwrap();
    assert!(newer.exists());
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 2, "with its key");
}

#[test]
fn a_failed_change_during_a_rotation_keeps_the_old_value() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    stop_at("next-key-active", 0);
    assert!(vault.rotate_master_key().is_err());
    // The metadata write fails after the change finished the rotation and dropped the old key.
    stop_at("value-replaced", 0);
    let changed = vault.rotate(VALUES[0].0, SecretPlaintext::new("CANARY-lost-change"));
    assert!(changed.is_err() && stopped());
    folder.has_every_value();
}

#[test]
fn a_failed_create_leaves_nothing() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let before = folder_names(&folder.dir).unwrap().len();
    stop_at("value-replaced", 0);
    let created = vault.create(CreateManagedSecretInput {
        name: "NEW".into(),
        scope: SecretScope::Global,
        domain: None,
        description: None,
        value: SecretPlaintext::new("CANARY-new"),
    });
    assert!(created.is_err() && stopped());
    assert_eq!(folder_names(&folder.dir).unwrap().len(), before);
    assert_eq!(vault.list().unwrap().len(), VALUES.len());
}

#[test]
fn an_item_cut_off_anywhere_leaves_a_vault_that_works() {
    use crate::vault::items::{VaultItem, VaultPayload};
    let item = || VaultItem {
        name: "ITEM".into(),
        domain: None,
        access: goat2_contracts::VaultAgentAccessPolicy::AutoUse,
        payload: VaultPayload::Secret("CANARY-item".into()),
    };
    for point in ["items-allowed", "value-replaced", "generation-written"] {
        let folder = Folder::old();
        let vault = folder.open().unwrap();
        stop_at(point, 0);
        let cut = vault.create_item(SecretScope::Global, None, item());
        assert!(cut.is_err() && stopped(), "{point}");
        assert!(!vault.has_secret_by_name("ITEM").unwrap());
        folder.has_every_value();
        let vault = folder.open().unwrap();
        vault
            .create_item(SecretScope::Global, None, item())
            .unwrap();
        folder.has_every_value();
        folder.has_no_plaintext();
        assert!(vault.read_secret_value_by_name("ITEM").unwrap().is_some());
    }
}

#[test]
fn other_processes_wait_until_the_metadata_is_written() {
    let folder = Folder::old();
    folder.open().unwrap();
    let core = folder.core();
    let held = core.hold().unwrap();
    let record = oauth_key_record();
    core.unlock_to_write(&held)
        .unwrap()
        .replace_record(
            crate::vault::envelope::Format::Value,
            &record,
            &SEAL_KEY,
            || {
                let other = std::fs::File::options()
                    .read(true)
                    .append(true)
                    .open(folder.dir.join("vault.lock"))
                    .unwrap();
                // Held, and not merely refused: Windows denies a lock on an append-only handle.
                assert!(matches!(
                    other.try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ));
                Ok(())
            },
            || panic!("nothing failed"),
        )
        .unwrap();
}

#[test]
fn the_vault_lock_is_private_and_held_by_one_at_a_time() {
    let folder = Folder::empty();
    let path = folder.dir.join("vault.lock");
    // The first hold makes the file, the second finds it.
    for _ in 0..2 {
        let core = folder.core();
        let held = core.hold().unwrap();
        assert!(goat2_engine_api::private_fs::is_private_as_made(&path).unwrap());
        let other = std::fs::File::options().read(true).open(&path).unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(held);
        other.lock().unwrap();
    }
}

#[test]
fn a_lock_file_that_is_not_private_or_not_a_file_is_refused() {
    let folder = Folder::empty();
    let path = folder.dir.join("vault.lock");
    std::fs::write(&path, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert_eq!(folder.core().hold().err(), Some(VaultError::Storage));
    assert!(!goat2_engine_api::private_fs::is_private_as_made(&path).unwrap());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(folder.core().hold().err(), Some(VaultError::Storage));
}

#[test]
fn a_key_stored_late_never_replaces_another_one() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    // This handle stores its next key and stops; another process rotates to the same epoch.
    stop_at("next-key-stored", 0);
    assert!(vault.rotate_master_key().is_err());
    let late = folder.keyring.keys.lock().unwrap().clone();
    folder.open().unwrap().rotate_master_key().unwrap();
    folder.keyring.keys.lock().unwrap().extend(late);
    // Neither the late key nor this handle's cached one is taken for the active key.
    assert!(vault.read_secret_value_by_name("KEY_0").unwrap().is_some());
    folder.has_every_value();
}

#[test]
fn a_state_naming_a_key_outside_the_vault_is_refused() {
    let folder = Folder::old();
    folder.open().unwrap();
    let state = folder.dir.join("vault-state.json");
    let good = std::fs::read_to_string(&state).unwrap();
    let at = good.find("\"keyId\": \"").unwrap() + 10;
    let changed = format!("{}../../key{}", &good[..at], &good[at + 32..]);
    std::fs::write(&state, changed).unwrap();
    // Refused before any key is looked for: under some backends the id names a file.
    assert_eq!(
        folder.core().read_state().unwrap_err(),
        VaultError::Unavailable
    );
    assert_eq!(folder.open().unwrap_err(), VaultError::Unavailable);
}

#[test]
fn values_without_metadata_are_sealed_and_kept() {
    let folder = Folder::old();
    let store = FileSecretStore::open(&folder.dir).unwrap();
    let lost = format!("{VALUE_KEY_PREFIX}sec_{}", "f".repeat(32));
    store.create(&lost, b"CANARY-lost").unwrap();
    let vault = folder.open().unwrap();
    folder.has_no_plaintext();
    vault.rotate_master_key().unwrap();
    let kept = folder.core().open_record(&orphan_record(&lost)).unwrap();
    assert_eq!(kept.unwrap().expose().as_slice(), b"CANARY-lost");
}

#[test]
fn a_keyring_that_refuses_leaves_the_old_files_and_writes_nothing() {
    let folder = Folder::old();
    let before = folder_names(&folder.dir).unwrap().len();
    folder.keyring.refuses.store(true, Ordering::SeqCst);
    assert_eq!(folder.open().unwrap_err(), VaultError::Unavailable);
    let left = folder_names(&folder.dir).unwrap();
    assert!(left.len() <= before + 1 && !left.iter().any(|n| n.ends_with(".vault")));
    folder.keyring.refuses.store(false, Ordering::SeqCst);
    folder.has_every_value();
}

#[test]
fn a_rotation_cut_off_anywhere_keeps_every_value_and_is_finished_later() {
    for (point, times) in [
        ("next-key-stored", 1),
        ("next-key-active", 1),
        ("record-resealed", 4),
        ("old-key-unnamed", 1),
    ] {
        for after in 0..times {
            let folder = Folder::old();
            let vault = folder.open().unwrap();
            stop_at(point, after);
            assert!(vault.rotate_master_key().is_err(), "{point} {after}");
            assert!(stopped(), "{point} {after} was not reached");
            // Before anything is finished, the interrupted process still reads every record.
            assert!(vault.read_secret_value_by_name("KEY_2").unwrap().is_some());
            folder.has_every_value();
            let status = folder.open().unwrap().status().unwrap();
            assert!(!status.rotating, "{point} {after}");
            let epoch = if point == "next-key-stored" { 1 } else { 2 };
            assert_eq!(status.key_epoch, Some(epoch), "{point} {after}");
            // And the next rotation works, over whatever key was left behind.
            folder.open().unwrap().rotate_master_key().unwrap();
            folder.has_every_value();
        }
    }
}

#[test]
fn a_rotation_reseals_every_record_and_deletes_the_old_key() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let old = folder.keyring.keys.lock().unwrap().clone();
    let path = folder
        .dir
        .join(format!("{VALUE_KEY_PREFIX}{}.vault", VALUES[0].0));
    let before = std::fs::read(&path).unwrap();
    vault.rotate_master_key().unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), before);
    folder.has_every_value();
    let new = folder.keyring.keys.lock().unwrap().clone();
    assert_eq!(new.len(), 1);
    assert!(old.keys().all(|slot| !new.contains_key(slot)));

    // A record from before the rotation no longer opens.
    std::fs::write(&path, before).unwrap();
    let vault = folder.open().unwrap();
    assert!(vault.read_secret_value_by_name("KEY_0").is_err());
}

#[test]
fn a_record_that_does_not_open_keeps_the_previous_key() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let index = folder.dir.join("managed-secrets.json");
    let good = std::fs::read_to_string(&index).unwrap();
    std::fs::write(&index, good.replacen("API.example.com", "evil.example", 1)).unwrap();
    vault.rotate_master_key().unwrap();
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 2);
    assert_eq!(vault.rotate_master_key(), Err(VaultError::Storage));
    // With the metadata back, the value is still there and the rotation ends.
    std::fs::write(&index, good).unwrap();
    folder.has_every_value();
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 1);
}

#[test]
fn a_lost_index_never_costs_a_record_its_key() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let good = std::fs::read(folder.index()).unwrap();
    std::fs::remove_file(folder.index()).unwrap();
    let before = folder.snapshot();
    let rotated = vault.rotate_master_key();
    assert!(folder.snapshot() == before, "a file or a key changed");
    assert_eq!(rotated, Err(VaultError::UnlistedValues));
    std::fs::write(folder.index(), good).unwrap();
    folder.has_every_value();
}

#[test]
fn a_rotation_refuses_values_an_index_made_again_does_not_list() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let good = std::fs::read(folder.index()).unwrap();
    std::fs::remove_file(folder.index()).unwrap();
    // The next secret makes the index again, without the three older ones.
    vault
        .create(CreateManagedSecretInput {
            name: "NEW".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new("CANARY-new"),
        })
        .unwrap();
    let before = folder.snapshot();
    let rotated = vault.rotate_master_key();
    assert!(folder.snapshot() == before, "a file or a key changed");
    assert_eq!(rotated, Err(VaultError::UnlistedValues));
    let new = vault.read_secret_value_by_name("NEW").unwrap().unwrap();
    assert_eq!(new.as_str(), "CANARY-new");
    std::fs::write(folder.index(), good).unwrap();
    folder.has_every_value();
}

#[test]
fn a_rotation_refuses_unlisted_values_before_it_finishes_an_earlier_one() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    stop_at("next-key-active", 0);
    assert!(vault.rotate_master_key().is_err() && stopped());
    let good = std::fs::read(folder.index()).unwrap();
    std::fs::write(folder.index(), r#"{"entries":[]}"#).unwrap();
    let before = folder.snapshot();
    let rotated = vault.rotate_master_key();
    assert!(folder.snapshot() == before, "a file or a key changed");
    assert_eq!(rotated, Err(VaultError::UnlistedValues));
    std::fs::write(folder.index(), good).unwrap();
    folder.has_every_value();
}

#[test]
fn finishing_an_interrupted_rotation_keeps_values_the_index_does_not_list() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    stop_at("next-key-active", 0);
    assert!(vault.rotate_master_key().is_err() && stopped());
    let good = std::fs::read(folder.index()).unwrap();
    std::fs::write(folder.index(), r#"{"entries":[]}"#).unwrap();
    // Opening the vault finishes the rotation without a call to rotate.
    assert!(folder.open().unwrap().status().unwrap().rotating);
    for (id, _) in VALUES {
        let sealed = folder.dir.join(format!("{VALUE_KEY_PREFIX}{id}.vault"));
        assert!(sealed.exists(), "{id} was deleted");
    }
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 2, "with its key");
    // With the metadata back, the rotation ends.
    std::fs::write(folder.index(), good).unwrap();
    folder.has_every_value();
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 1);
}

#[test]
fn a_missing_key_or_changed_state_is_unavailable_and_never_replaced() {
    let folder = Folder::old();
    folder.open().unwrap();
    let state = folder.dir.join("vault-state.json");
    let good = std::fs::read_to_string(&state).unwrap();
    let input = || CreateManagedSecretInput {
        name: "NEW".into(),
        scope: SecretScope::Global,
        domain: None,
        description: None,
        value: SecretPlaintext::new("CANARY-new"),
    };
    let refused = |what: &str| {
        let result = folder.open().and_then(|vault| vault.create(input()));
        assert_eq!(result.unwrap_err(), VaultError::Unavailable, "{what}");
        folder.has_no_plaintext();
    };
    for (what, changed) in [
        ("epoch", good.replace("\"epoch\": 1", "\"epoch\": 2")),
        ("marker", good.replace("complete", "in_progress")),
        ("backend", good.replace("keyring", "env-key")),
        (
            "schema",
            good.replace("\"schemaVersion\": 2", "\"schemaVersion\": 1"),
        ),
        ("torn", good[..good.len() / 2].to_owned()),
    ] {
        assert_ne!(changed, good, "{what}");
        std::fs::write(&state, changed).unwrap();
        refused(what);
    }
    std::fs::remove_file(&state).unwrap();
    refused("no state");
    std::fs::write(&state, &good).unwrap();

    let keys = std::mem::take(&mut *folder.keyring.keys.lock().unwrap());
    refused("no key");
    assert!(folder.keyring.keys.lock().unwrap().is_empty());
    *folder.keyring.keys.lock().unwrap() = keys;
    folder.has_every_value();
}

#[test]
fn the_keychain_that_took_a_key_is_recorded_and_asked_again() {
    let folder = Folder::old();
    *folder.keyring.tier.lock().unwrap() = Some(KeychainTier::LoginKeychain);
    let vault = folder.open().unwrap();
    assert_eq!(
        vault.status().unwrap().keychain_tier,
        Some(KeychainTier::LoginKeychain)
    );
    folder.keyring.asked_tiers.lock().unwrap().clear();
    folder.has_every_value();
    let asked = folder.keyring.asked_tiers.lock().unwrap().clone();
    assert!(
        asked
            .iter()
            .all(|t| *t == Some(KeychainTier::LoginKeychain))
    );
    // After the signing fix, a rotation moves the vault to the better keychain.
    *folder.keyring.tier.lock().unwrap() = Some(KeychainTier::DataProtection);
    vault.rotate_master_key().unwrap();
    assert_eq!(
        vault.status().unwrap().keychain_tier,
        Some(KeychainTier::DataProtection)
    );
}

#[test]
fn two_first_writers_share_one_vault() {
    let folder = Folder::empty();
    let start = Arc::new(std::sync::Barrier::new(4));
    std::thread::scope(|scope| {
        for n in 0..4 {
            let (folder, start) = (&folder, start.clone());
            scope.spawn(move || {
                let vault = folder.open().unwrap();
                start.wait();
                vault
                    .create(CreateManagedSecretInput {
                        name: format!("KEY_{n}"),
                        scope: SecretScope::Global,
                        domain: None,
                        description: None,
                        value: SecretPlaintext::new(format!("value-{n}")),
                    })
                    .unwrap();
            });
        }
    });
    assert_eq!(folder.keyring.keys.lock().unwrap().len(), 1);
    let vault = folder.open().unwrap();
    for n in 0..4 {
        let value = vault
            .read_secret_value_by_name(&format!("KEY_{n}"))
            .unwrap();
        assert_eq!(value.unwrap().as_str(), format!("value-{n}"));
    }
}

#[test]
fn another_process_holding_the_vault_is_waited_for_then_reported() {
    let folder = Folder::old();
    let vault = folder.open().unwrap();
    let other = std::fs::File::options()
        .read(true)
        .append(true)
        .open(folder.dir.join("vault.lock"))
        .unwrap();
    other.lock().unwrap();
    assert_eq!(
        vault.read_secret_value_by_name("KEY_0"),
        Err(VaultError::Unavailable)
    );
    drop(other);
    assert!(vault.read_secret_value_by_name("KEY_0").unwrap().is_some());
}

#[test]
fn the_ephemeral_backend_refuses_stored_secrets() {
    let ephemeral = |dir: &Path| {
        ManagedSecretsVault::open_with_backend(
            dir,
            Arc::new(|| 1_764_637_200_000),
            VaultBackend::EphemeralMemory,
        )
    };
    let folder = Folder::old();
    assert_eq!(ephemeral(&folder.dir).unwrap_err(), VaultError::Unavailable);
    folder.has_every_value();
    // The same once they are sealed under a lasting key.
    assert_eq!(ephemeral(&folder.dir).unwrap_err(), VaultError::Unavailable);
    folder.has_every_value();
}
