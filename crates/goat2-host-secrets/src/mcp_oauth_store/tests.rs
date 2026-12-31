use std::sync::atomic::Ordering::SeqCst;

use tempfile::TempDir;

use super::*;
use crate::keyring::VaultBackend;
use crate::keyring::tests::FakeKeyring;
use crate::mcp_oauth_sealed::MCP_OAUTH_SEALED_FILENAME;

pub(super) fn record(server: &str) -> McpOAuthRecord {
    McpOAuthRecord {
        server: server.into(),
        account_id: None,
        account_label: None,
        server_url: "https://mcp.example.com/mcp".into(),
        resource: "https://mcp.example.com/mcp".into(),
        issuer: "https://auth.example.com".into(),
        authorization_endpoint: "https://auth.example.com/authorize".into(),
        token_endpoint: "https://auth.example.com/token".into(),
        revocation_endpoint: None,
        client_id: "client-1".into(),
        client_secret: Some("CANARY-client-secret-77".into()),
        token_endpoint_auth: TokenEndpointAuth::ClientSecretPost,
        client_kind: McpOAuthClientKind::Dynamic,
        redirect_uri: "http://127.0.0.1:4000/api/mcp/oauth/callback".into(),
        scopes: vec!["read".into()],
        access_token: "CANARY-access-token-11".into(),
        refresh_token: Some("CANARY-refresh-token-22".into()),
        expires_at_ms: Some(1),
        updated_at_ms: 1,
        needs_sign_in: false,
        spent_refresh: false,
        last_error: None,
        allow_private_endpoints: false,
        allow_loopback_endpoints: false,
    }
}

fn account(server: &str, id: &str) -> McpOAuthRecord {
    let mut rec = record(server);
    rec.account_id = Some(id.into());
    rec
}

fn secret_folder() -> (TempDir, Arc<FileSecretStore>) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = FileSecretStore::open(dir.path().join("secrets")).unwrap();
    (dir, Arc::new(secrets))
}

/// A store whose sealing key is sealed under `keyring`.
fn keyring_store(secrets: &Arc<FileSecretStore>, keyring: &FakeKeyring) -> McpOAuthTokenStore {
    McpOAuthTokenStore::with_keys(secrets.clone(), None, keyring.keys())
}

/// A store given its key by the OS keychain.
fn keychain_store(secrets: &Arc<FileSecretStore>, key: [u8; 32]) -> McpOAuthTokenStore {
    McpOAuthTokenStore::with_secret_store_and_keychain(secrets.clone(), Some(key))
}

/// Overwrites the item `name` with bytes that do not open.
fn damage(secrets: &FileSecretStore, name: &str) {
    secrets.set(name, &[SEAL_VERSION; 64]).unwrap();
}

/// Writes `server`'s record past the index, as before the index existed.
fn save_unindexed(secrets: &FileSecretStore, store: &McpOAuthTokenStore, server: &str) {
    let sealed = store.seal(&record(server)).unwrap();
    secrets.set(&record_name(server), &sealed).unwrap();
}

/// No file under `secrets/` holds any of `texts` in the clear.
fn assert_sealed(dir: &TempDir, texts: &[&str]) {
    for entry in std::fs::read_dir(dir.path().join("secrets")).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        for text in texts {
            let found = bytes.windows(text.len()).any(|w| w == text.as_bytes());
            assert!(!found, "{text} written in the clear in {path:?}");
        }
    }
}

const CANARIES: [&str; 4] = ["CANARY-access", "CANARY-refresh", "CANARY-client", "linear"];

#[test]
fn locked_sealed_bundle_refuses_writes_without_overwriting_existing_file() {
    let (dir, secrets) = secret_folder();
    let store_a = keychain_store(&secrets, [0x11u8; 32]);
    store_a.save(&record("linear")).unwrap();

    let sealed_path = dir.path().join("secrets").join(MCP_OAUTH_SEALED_FILENAME);
    let original_bytes = std::fs::read(&sealed_path).unwrap();

    // Opening with a mismatched keychain master key locks fail-closed and NEVER overwrites!
    let store_wrong = keychain_store(&secrets, [0x22u8; 32]);
    let err = store_wrong.save(&record("notion")).unwrap_err();
    assert_eq!(err.kind(), "locked");
    assert!(store_wrong.is_locked());
    assert_eq!(std::fs::read(&sealed_path).unwrap(), original_bytes);

    let rm_err = store_wrong.remove("linear").unwrap_err();
    assert_eq!(rm_err.kind(), "locked");
    assert_eq!(std::fs::read(&sealed_path).unwrap(), original_bytes);
}

#[test]
fn multi_account_storage_keys_stay_isolated_while_preserving_server_identity() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    let mut work_rec = account("gmail", "work");
    work_rec.account_label = Some("Work Gmail".into());
    work_rec.access_token = "CANARY-work-token".into();

    store.save(&record("gmail")).unwrap();
    store.save(&work_rec).unwrap();

    let loaded_default = store.load_account("gmail", None).unwrap();
    let loaded_work = store.load_account("gmail", Some("work")).unwrap();
    assert_eq!(loaded_default, Some(record("gmail")));
    assert_eq!(loaded_work, Some(work_rec));

    // Removing work account leaves default account intact.
    assert!(store.remove_account("gmail", Some("work")).unwrap());
    assert!(store.load_account("gmail", Some("work")).unwrap().is_none());
    assert!(store.load_account("gmail", None).unwrap().is_some());
}

#[test]
fn records_are_sealed_on_disk_and_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    let rec = record("linear");
    store.save(&rec).unwrap();
    assert!(store.load("linear").unwrap().as_ref() == Some(&rec));

    // Nothing on disk holds a token, the client secret or the server name in the clear.
    assert_sealed(&dir, &CANARIES);

    // A fresh store instance (host restart) opens it with the persisted key.
    let reopened = McpOAuthTokenStore::open(dir.path()).unwrap();
    assert_eq!(reopened.load("linear").unwrap(), Some(rec));
    assert!(reopened.remove("linear").unwrap());
    assert_eq!(reopened.load("linear").unwrap(), None);
    assert!(!reopened.remove("linear").unwrap());
}

#[test]
fn a_record_moved_to_another_server_name_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    store.save(&record("linear")).unwrap();
    let secrets = dir.path().join("secrets");
    std::fs::copy(
        secrets.join(format!("{}.bin", record_name("linear"))),
        secrets.join(format!("{}.bin", record_name("github"))),
    )
    .unwrap();
    let err = store.load("github").unwrap_err();
    assert_eq!(err.to_string(), corrupt().to_string());
}

#[test]
fn debug_and_connection_never_show_secrets() {
    let rec = record("linear");
    let dbg = format!("{rec:?}");
    let wire = serde_json::to_string(&rec.connection()).unwrap();
    for out in [&dbg, &wire] {
        assert!(!out.contains("CANARY"), "secret leaked: {out}");
    }
    assert_eq!(rec.secret_values().count(), 3);
}

fn file_store() -> (TempDir, Arc<FileSecretStore>, McpOAuthTokenStore) {
    let (dir, secrets) = secret_folder();
    let backend = VaultBackend::EnvKey(goat2_contracts::HostSecret::new([5; 32]));
    let store = McpOAuthTokenStore::with_keys(secrets.clone(), None, backend.into_keys());
    (dir, secrets, store)
}

#[test]
fn the_index_names_every_saved_server_until_it_is_removed() {
    let (_dir, _, store) = file_store();
    store.save(&record("linear")).unwrap();
    store.save(&record("github")).unwrap();
    store.save(&record("linear")).unwrap();
    assert_eq!(store.indexed_servers().unwrap(), ["github", "linear"]);
    assert!(store.remove("linear").unwrap());
    assert_eq!(store.indexed_servers().unwrap(), ["github"]);
    // An entry left without its record (a crash between the two writes) is dropped on request.
    store.ensure_indexed("ghost").unwrap();
    let indexed = store.indexed_servers().unwrap();
    assert_eq!(indexed, ["github"], "no record, no entry");
    store.unindex_if_absent("github").unwrap();
    let indexed = store.indexed_servers().unwrap();
    assert_eq!(indexed, ["github"], "a server with a record stays");
}

#[test]
fn only_records_no_index_or_configured_server_names_are_swept() {
    let (dir, secrets, store) = file_store();
    // Saved before the index existed: written past it.
    save_unindexed(&secrets, &store, "removed-before-upgrade");
    save_unindexed(&secrets, &store, "configured");
    store.save(&record("indexed")).unwrap();
    secrets.set("other-secret", b"not ours").unwrap();
    let not_a_digest = "mcp-oauth-record-not-a-digest";
    secrets.set(not_a_digest, b"not a record name").unwrap();

    let keep = BTreeSet::from(["configured".to_owned()]);
    assert_eq!(store.remove_unindexed_records(&keep).unwrap(), 1);
    let removed = record_name("removed-before-upgrade");
    assert!(secrets.get(&removed).unwrap().is_none());
    assert!(store.load("configured").unwrap().is_some());
    assert!(store.load("indexed").unwrap().is_some());
    assert!(secrets.get("other-secret").unwrap().is_some());
    assert!(secrets.get(not_a_digest).unwrap().is_some());
    assert!(dir.path().join("secrets/mcp-oauth-seal-key.vault").exists());
    assert!(
        secrets.get(MCP_OAUTH_KEY_NAME).unwrap().is_none(),
        "no plaintext key"
    );

    // The configured server's older record joins the index, so its later removal can revoke it.
    store.ensure_indexed("configured").unwrap();
    assert_eq!(store.indexed_servers().unwrap(), ["configured", "indexed"]);
}

#[test]
fn an_unreadable_index_deletes_nothing_and_sign_in_still_saves() {
    let (_dir, secrets, store) = file_store();
    store.save(&record("indexed")).unwrap();
    save_unindexed(&secrets, &store, "unindexed");
    damage(&secrets, MCP_OAUTH_INDEX_NAME);

    assert!(store.indexed_servers().is_err());
    assert!(store.remove_unindexed_records(&BTreeSet::new()).is_err());
    assert!(store.load("indexed").unwrap().is_some());
    assert!(store.load("unindexed").unwrap().is_some());
    store.save(&record("new")).unwrap();
    assert!(store.load("new").unwrap().is_some());
    assert!(store.remove("new").unwrap());
}

#[test]
fn sealed_bundle_tracks_saves_and_removals_while_corrupt_bin_fails_closed() {
    let (dir, secrets, store) = file_store();
    store.save(&record("linear")).unwrap();

    let sealed_path = dir.path().join("secrets").join(MCP_OAUTH_SEALED_FILENAME);
    assert!(sealed_path.is_file(), "mcp-oauth.sealed must be created");
    assert_sealed(&dir, &CANARIES);

    // Corrupting the per-server .bin record must still fail closed (never fall back to .sealed).
    damage(&secrets, &record_name("linear"));
    assert!(
        store.load("linear").is_err(),
        "corrupt .bin record must fail closed rather than falling back to mcp-oauth.sealed"
    );

    // Removing the record clears it from mcp-oauth.sealed as well.
    assert!(store.remove("linear").unwrap());
    let bundle = store.sealed_store().expect("file store has sealed bundle");
    let master_key = store.master_key_bytes().unwrap();
    let all = bundle.load_all(&master_key).unwrap();
    assert!(
        !all.contains_key("linear"),
        "removed server must be pruned from mcp-oauth.sealed"
    );
}

/// Everything an older version stored under a plaintext seal key opens after the key is sealed.
#[test]
fn a_plaintext_seal_key_is_sealed_and_every_old_record_still_opens() {
    let (dir, secrets) = secret_folder();
    let old_key = *b"CANARY-seal-key-of-an-old-host!!";
    let old = keychain_store(&secrets, old_key);
    old.save(&record("linear")).unwrap();
    let mut gone = record("gone");
    gone.revocation_endpoint = Some("https://auth.example.com/revoke".into());
    let pending = PendingMcpRevocation::from_record(&gone, "p-1".into(), 5).unwrap();
    old.save_pending_revocation(&pending).unwrap();
    old.save_sealed_connector_secret("gmail", b"CANARY-connector")
        .unwrap();
    secrets.create(MCP_OAUTH_KEY_NAME, &old_key).unwrap();

    let keyring = FakeKeyring::default();
    for _restart in 0..2 {
        let store = keyring_store(&secrets, &keyring);
        assert!(store.load("linear").unwrap().as_ref() == Some(&record("linear")));
        assert_eq!(store.indexed_servers().unwrap(), ["linear"]);
        assert_eq!(store.list_pending_revocations().unwrap().len(), 1);
        let connector = store.load_sealed_connector_secret("gmail").unwrap();
        assert_eq!(connector.unwrap().as_slice(), b"CANARY-connector");
        store.ensure_unlocked().unwrap();
        store.save(&record("linear")).unwrap();
        assert!(secrets.get(MCP_OAUTH_KEY_NAME).unwrap().is_none());
    }
    assert_sealed(&dir, &["CANARY"]);
}

/// The previous release on a folder this version already sealed: it makes a plaintext key.
fn older_release(secrets: &Arc<FileSecretStore>) -> McpOAuthTokenStore {
    let key = *b"CANARY-key-an-older-release-made";
    secrets.create(MCP_OAUTH_KEY_NAME, &key).unwrap();
    keychain_store(secrets, key)
}

#[test]
fn a_first_sign_in_on_an_older_release_does_not_lock_the_store() {
    let (_dir, secrets) = secret_folder();
    let keyring = FakeKeyring::default();
    // The vault is there for another secret; MCP OAuth was never used.
    let vault = VaultCore::new(secrets.directory().unwrap(), keyring.keys().unwrap());
    let held = vault.hold().unwrap();
    drop(vault.unlock_to_write(&held).unwrap());
    drop(held);

    let older = older_release(&secrets);
    older.save(&record("linear")).unwrap();
    older.save_sealed_connector_secret("gmail", b"x").unwrap();
    for restart in 0..2 {
        let store = keyring_store(&secrets, &keyring);
        // Signed out rather than locked, also for the server the older release signed in to.
        assert_eq!(store.load("linear").unwrap().is_some(), restart == 1);
        let connector = store.load_sealed_connector_secret("gmail").unwrap();
        assert!(connector.is_none());
        store.save(&record("linear")).unwrap();
        assert_eq!(store.indexed_servers().unwrap(), ["linear"]);
        assert!(!store.is_locked());
        assert!(secrets.get(MCP_OAUTH_KEY_NAME).unwrap().is_none());
        store.save(&record("notion")).unwrap();
        assert!(store.remove("notion").unwrap());
    }
}

#[test]
fn an_older_release_beside_a_sealed_key_costs_only_what_it_saved() {
    let (_dir, secrets) = secret_folder();
    let keyring = FakeKeyring::default();
    let store = keyring_store(&secrets, &keyring);
    let ours = b"ours";
    store.save_sealed_connector_secret("gmail", ours).unwrap();
    let older = older_release(&secrets);
    older.save(&record("linear")).unwrap();
    for _restart in 0..2 {
        let store = keyring_store(&secrets, &keyring);
        let connector = store.load_sealed_connector_secret("gmail").unwrap();
        assert_eq!(connector.unwrap().as_slice(), ours);
        assert!(store.load("linear").unwrap().is_none());
        store.save(&record("notion")).unwrap();
        assert!(store.remove("notion").unwrap());
    }

    // With sign-ins of our own the older release locks itself; ours all stay.
    store.save(&record("notion")).unwrap();
    let older = older_release(&secrets);
    assert!(older.save(&record("linear")).is_err());
    let store = keyring_store(&secrets, &keyring);
    assert!(store.load("notion").unwrap().as_ref() == Some(&record("notion")));
    assert_eq!(store.indexed_servers().unwrap(), ["notion"]);
    assert!(secrets.get(MCP_OAUTH_KEY_NAME).unwrap().is_none());

    // A damaged index is made again from the bundle, so no sign-in is swept without being revoked.
    store.save(&account("notion", "work")).unwrap();
    damage(&secrets, MCP_OAUTH_INDEX_NAME);
    older_release(&secrets);
    let store = keyring_store(&secrets, &keyring);
    let work = store.load_account("notion", Some("work")).unwrap();
    assert!(work.is_some());
    assert_eq!(store.remove_unindexed_records(&BTreeSet::new()).unwrap(), 0);
    assert_eq!(store.indexed_servers().unwrap().len(), 2);
}

#[test]
fn without_a_usable_key_nothing_is_saved_and_no_key_file_appears() {
    let (_dir, secrets) = secret_folder();
    let keyring = FakeKeyring::default();
    keyring.refuses.store(true, SeqCst);
    for keys in [None, keyring.keys()] {
        let store = McpOAuthTokenStore::with_keys(secrets.clone(), None, keys);
        assert!(store.load("linear").unwrap().is_none());
        assert_eq!(store.save(&record("linear")).unwrap_err().kind(), "locked");
        assert!(secrets.names().unwrap().is_empty());
        assert!(
            !store.is_locked(),
            "it works again once the keyring unlocks"
        );
    }
    keyring.refuses.store(false, SeqCst);
    let store = keyring_store(&secrets, &keyring);
    store.save(&record("linear")).unwrap();
}

/// The borrowed form that is written has every field the stored form reads.
#[test]
fn the_written_record_reads_back_whole() {
    let mut full = account("linear", "work");
    full.account_label = Some("Work".into());
    full.revocation_endpoint = Some("https://auth.example.com/revoke".into());
    full.needs_sign_in = true;
    full.spent_refresh = true;
    full.last_error = Some(McpOAuthErrorCode::Refresh);
    full.allow_private_endpoints = true;
    full.allow_loopback_endpoints = true;
    for original in [full, record("plain")] {
        let json = sealing_json(&RecordBody::from(&original)).unwrap();
        let read: McpOAuthRecord = serde_json::from_slice(&json).unwrap();
        assert!(read == original);
    }
}

#[test]
fn the_secrets_of_one_connector_are_deleted_by_their_beginning() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    for key in [
        "connector-install-acme_1-key",
        "connector-install-acme_2-key",
        "connector-install-acme-2_1-key",
        "gmail",
    ] {
        store.save_sealed_connector_secret(key, b"value").unwrap();
    }
    assert_eq!(store.remove_sealed_connector_secrets_of("").unwrap(), 0);
    let removed = store.remove_sealed_connector_secrets_of("connector-install-acme_");
    assert_eq!(removed.unwrap(), 2);
    let there = |key: &str| store.load_sealed_connector_secret(key).unwrap().is_some();
    assert!(!there("connector-install-acme_1-key") && !there("connector-install-acme_2-key"));
    assert!(there("connector-install-acme-2_1-key") && there("gmail"));
}

/// Two host processes on one data folder sign in named accounts at the same time. Neither may drop the other's index
/// entry: the sweep of the next reconcile deletes every record the index does not name.
#[test]
fn two_stores_saving_at_once_keep_every_account_through_the_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    store.save(&record("gmail")).unwrap();
    drop(store);
    const ACCOUNTS: usize = 12;
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for process in 0..2 {
            let (start, dir) = (&start, dir.path());
            scope.spawn(move || {
                let store = McpOAuthTokenStore::open(dir).unwrap();
                store.indexed_servers().unwrap();
                start.wait();
                for n in 0..ACCOUNTS {
                    let id = format!("p{process}-{n}");
                    store.save(&account("gmail", &id)).unwrap();
                }
            });
        }
    });
    let store = McpOAuthTokenStore::open(dir.path()).unwrap();
    let configured = BTreeSet::from(["gmail".to_owned()]);
    assert_eq!(store.remove_unindexed_records(&configured).unwrap(), 0);
    for process in 0..2 {
        for n in 0..ACCOUNTS {
            let id = format!("p{process}-{n}");
            let kept = store.load_account("gmail", Some(&id)).unwrap();
            assert!(kept.is_some(), "{id} was lost");
        }
    }
}
