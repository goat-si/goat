use std::sync::atomic::{AtomicI64, Ordering};

use super::items::{ApiKeyPayload, LoginPayload, PaymentCardPayload, VaultItem, VaultPayload};
use super::*;

const CANARY_INITIAL: &str = "canary-super-secret-value-9f8e7d6c";
const CANARY_ROTATED: &str = "canary-rotated-secret-value-1a2b3c4d";

fn fixed_clock(start_ms: i64) -> (Clock, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(start_ms));
    let handle = now.clone();
    let clock: Clock = Arc::new(move || handle.load(Ordering::SeqCst));
    (clock, now)
}

fn open_env_key(dir: &Path, clock: Clock) -> ManagedSecretsVault {
    let backend = VaultBackend::EnvKey(HostSecret::new([5; 32]));
    ManagedSecretsVault::open_with_backend(dir, clock, backend).unwrap()
}

fn sealed_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{VALUE_KEY_PREFIX}{id}.vault"))
}

fn no_file_holds(dir: &Path, value: &str) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            no_file_holds(&path, value);
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        let found = bytes.windows(value.len()).any(|w| w == value.as_bytes());
        assert!(!found, "{}", path.display());
    }
}

fn secret(name: &str, domain: Option<&str>) -> CreateManagedSecretInput {
    CreateManagedSecretInput {
        name: name.into(),
        scope: SecretScope::Provider,
        domain: domain.map(Into::into),
        description: None,
        value: SecretPlaintext::new(CANARY_INITIAL),
    }
}

#[test]
fn vault_lifecycle_is_metadata_only_and_never_leaks_canary_values() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, now) = fixed_clock(1_764_637_200_000);
    let vault = open_env_key(&dir.path().join("secrets"), clock);

    assert!(vault.list().unwrap().is_empty());

    let created = vault
        .create(CreateManagedSecretInput {
            name: "  STRIPE_SECRET_KEY  ".into(),
            scope: SecretScope::Webhook,
            domain: Some("api.stripe.com".into()),
            description: Some("Webhook signing key".into()),
            value: SecretPlaintext::new(CANARY_INITIAL),
        })
        .unwrap();
    assert_eq!(created.name, "STRIPE_SECRET_KEY");
    assert_eq!(created.scope, SecretScope::Webhook);
    assert_eq!(created.domain.as_deref(), Some("api.stripe.com"));
    assert_eq!(created.description.as_deref(), Some("Webhook signing key"));
    assert_eq!(created.source, SecretSourceKind::LocalVault);
    assert!(created.rotated_at.is_none());

    // The value is sealed on disk, in no file in the clear.
    let sealed = sealed_path(&dir.path().join("secrets"), &created.id);
    assert!(sealed.is_file());
    no_file_holds(dir.path(), CANARY_INITIAL);
    let read = || {
        vault
            .read_secret_value_by_name("stripe_secret_key")
            .unwrap()
    };
    assert_eq!(read().unwrap().as_str(), CANARY_INITIAL);

    let index_text = fs::read_to_string(dir.path().join("secrets/managed-secrets.json")).unwrap();
    assert!(!index_text.contains(CANARY_INITIAL));
    assert!(
        !serde_json::to_string(&created)
            .unwrap()
            .contains(CANARY_INITIAL)
    );
    assert!(!format!("{created:?}").contains(CANARY_INITIAL));

    // List returns metadata only.
    let listed = vault.list().unwrap();
    assert_eq!(listed, vec![created.clone()]);
    assert!(
        !serde_json::to_string(&listed)
            .unwrap()
            .contains(CANARY_INITIAL)
    );

    // Rotate replaces the underlying value and stamps rotatedAt without returning the value.
    now.store(1_764_640_800_000, Ordering::SeqCst);
    let rotated = vault
        .rotate(&created.id, SecretPlaintext::new(CANARY_ROTATED))
        .unwrap();
    assert_eq!(rotated.id, created.id);
    assert!(rotated.rotated_at.is_some());
    assert_ne!(
        rotated.rotated_at.as_deref(),
        Some(created.created_at.as_str())
    );

    assert_eq!(read().unwrap().as_str(), CANARY_ROTATED);
    no_file_holds(dir.path(), CANARY_ROTATED);
    let index_after_rotate =
        fs::read_to_string(dir.path().join("secrets/managed-secrets.json")).unwrap();
    assert!(!index_after_rotate.contains(CANARY_INITIAL));
    assert!(!index_after_rotate.contains(CANARY_ROTATED));
    assert!(
        !serde_json::to_string(&rotated)
            .unwrap()
            .contains(CANARY_ROTATED)
    );

    // Revoke removes both raw secret bytes and metadata entry.
    let revoked_id = vault.revoke(&created.id).unwrap();
    assert_eq!(revoked_id, created.id);
    assert!(!sealed.exists());
    assert!(read().is_none());
    assert!(vault.list().unwrap().is_empty());
}

#[test]
fn vault_error_paths_never_leak_canary_values() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = fixed_clock(1_764_637_200_000);
    let vault = ManagedSecretsVault::open(dir.path().join("secrets"), clock).unwrap();

    let created = vault
        .create(CreateManagedSecretInput {
            name: "EXISTING_KEY".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_INITIAL),
        })
        .unwrap();

    let dup_err = vault
        .create(CreateManagedSecretInput {
            name: "existing_key".into(),
            scope: SecretScope::Provider,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_ROTATED),
        })
        .unwrap_err();
    assert_eq!(dup_err, VaultError::AlreadyExists);
    assert!(!dup_err.to_string().contains(CANARY_ROTATED));
    assert!(!format!("{dup_err:?}").contains(CANARY_ROTATED));

    for bad_name in [
        "",
        "   ",
        "../escape",
        "a/b",
        "a\\b",
        ".",
        "..",
        "bad\x00name",
    ] {
        let err = vault
            .create(CreateManagedSecretInput {
                name: bad_name.into(),
                scope: SecretScope::Global,
                domain: None,
                description: None,
                value: SecretPlaintext::new(CANARY_INITIAL),
            })
            .unwrap_err();
        assert_eq!(err, VaultError::InvalidName);
        assert!(!err.to_string().contains(CANARY_INITIAL));
    }

    let bad_domain = vault
        .create(CreateManagedSecretInput {
            name: "DOMAIN_TEST".into(),
            scope: SecretScope::Global,
            domain: Some("has space.example".into()),
            description: None,
            value: SecretPlaintext::new(CANARY_INITIAL),
        })
        .unwrap_err();
    assert_eq!(bad_domain, VaultError::InvalidDomain);
    assert!(!bad_domain.to_string().contains(CANARY_INITIAL));

    let empty_val = vault
        .create(CreateManagedSecretInput {
            name: "EMPTY_VAL".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new("   "),
        })
        .unwrap_err();
    assert_eq!(empty_val, VaultError::EmptyValue);

    let huge_canary = format!(
        "{CANARY_INITIAL}{}",
        "x".repeat(MAX_MANAGED_SECRET_VALUE_BYTES)
    );
    let too_large = vault
        .create(CreateManagedSecretInput {
            name: "HUGE_VAL".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(huge_canary),
        })
        .unwrap_err();
    assert_eq!(too_large, VaultError::ValueTooLarge);
    assert!(!too_large.to_string().contains(CANARY_INITIAL));

    let missing_rotate = vault
        .rotate(
            "sec_00000000000000000000000000000000",
            SecretPlaintext::new(CANARY_ROTATED),
        )
        .unwrap_err();
    assert_eq!(missing_rotate, VaultError::NotFound);
    assert!(!missing_rotate.to_string().contains(CANARY_ROTATED));

    let missing_revoke = vault
        .revoke("sec_00000000000000000000000000000000")
        .unwrap_err();
    assert_eq!(missing_revoke, VaultError::NotFound);

    let input_dbg = format!(
        "{:?}",
        CreateManagedSecretInput {
            name: "DBG".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_INITIAL),
        }
    );
    assert!(!input_dbg.contains(CANARY_INITIAL));

    // Corrupt metadata index fails closed without overwriting or leaking.
    fs::write(dir.path().join("secrets/managed-secrets.json"), b"{corrupt").unwrap();
    let corrupt_err = vault.list().unwrap_err();
    assert_eq!(corrupt_err, VaultError::Storage);
    let corrupt_rotate = vault
        .rotate(&created.id, SecretPlaintext::new(CANARY_ROTATED))
        .unwrap_err();
    assert_eq!(corrupt_rotate, VaultError::Storage);
    assert!(!corrupt_rotate.to_string().contains(CANARY_ROTATED));
}

#[cfg(unix)]
#[test]
fn vault_files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = fixed_clock(1_764_637_200_000);
    let secrets_dir = dir.path().join("secrets");
    let vault = open_env_key(&secrets_dir, clock);
    let created = vault
        .create(CreateManagedSecretInput {
            name: "OWNER_ONLY_KEY".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_INITIAL),
        })
        .unwrap();

    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&secrets_dir), 0o700);
    assert_eq!(mode(&secrets_dir.join(INDEX_FILENAME)), 0o600);
    assert_eq!(mode(&sealed_path(&secrets_dir, &created.id)), 0o600);
}

/// R-FP-5: the same on every platform, through the DACL on Windows.
#[test]
fn vault_files_are_private_on_every_platform() {
    use goat2_engine_api::private_fs::is_private;
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = fixed_clock(1_764_637_200_000);
    let secrets_dir = dir.path().join("secrets");
    let vault = open_env_key(&secrets_dir, clock);
    let created = vault
        .create(CreateManagedSecretInput {
            name: "OWNER_ONLY_KEY".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_INITIAL),
        })
        .unwrap();
    assert!(is_private(&secrets_dir).unwrap());
    assert!(is_private(&secrets_dir.join(INDEX_FILENAME)).unwrap());
    assert!(is_private(&sealed_path(&secrets_dir, &created.id)).unwrap());
}

#[test]
fn a_keyring_that_is_unavailable_or_unset_stores_nothing() {
    use crate::keyring::tests::FakeKeyring;
    let dir = tempfile::tempdir().unwrap();
    let secrets_dir = dir.path().join("secrets");
    let clock = || fixed_clock(1_764_637_200_000).0;
    for backend in [
        VaultBackend::Unconfigured,
        VaultBackend::ExternalProviderOnly,
    ] {
        let opened = ManagedSecretsVault::open_with_backend(&secrets_dir, clock(), backend);
        assert_eq!(opened.unwrap_err(), VaultError::Unavailable);
    }

    let keyring = FakeKeyring::default();
    keyring.refuses.store(true, Ordering::SeqCst);
    let open = || {
        ManagedSecretsVault::open_with_keys(secrets_dir.clone(), clock(), keyring.keys()).unwrap()
    };
    let refused = open().create(secret("KEY", None)).unwrap_err();
    assert_eq!(refused, VaultError::Unavailable);
    no_file_holds(dir.path(), CANARY_INITIAL);
    assert!(open().list().unwrap().is_empty());

    // The keyring unlocks, and locks again after the value is stored.
    keyring.refuses.store(false, Ordering::SeqCst);
    let created = open().create(secret("KEY", None)).unwrap();
    keyring.refuses.store(true, Ordering::SeqCst);
    let locked = open();
    assert_eq!(locked.list().unwrap().len(), 1, "metadata needs no key");
    assert_eq!(
        locked.read_secret_value_by_name("KEY"),
        Err(VaultError::Unavailable)
    );
    let rotated = locked.rotate(&created.id, SecretPlaintext::new(CANARY_ROTATED));
    assert_eq!(rotated.unwrap_err(), VaultError::Unavailable);
    no_file_holds(dir.path(), CANARY_ROTATED);
    // Revoking works without the key.
    locked.revoke(&created.id).unwrap();
    assert!(!sealed_path(&secrets_dir, &created.id).exists());
}

#[test]
fn a_record_opens_only_as_the_secret_it_was_created_as() {
    let dir = tempfile::tempdir().unwrap();
    let secrets_dir = dir.path().join("secrets");
    let (clock, _) = fixed_clock(1_764_637_200_000);
    let vault = open_env_key(&secrets_dir, clock);
    let one = vault.create(secret("ONE", Some("one.example"))).unwrap();
    let two = vault.create(secret("TWO", Some("two.example"))).unwrap();
    let index = secrets_dir.join(INDEX_FILENAME);
    let good = fs::read_to_string(&index).unwrap();
    for (from, to) in [
        ("one.example", "evil.example"),
        ("\"provider\"", "\"webhook\""),
    ] {
        fs::write(&index, good.replace(from, to)).unwrap();
        let read = vault.read_secret_value_by_name("ONE");
        assert_eq!(read.unwrap_err(), VaultError::Storage, "{from}");
    }
    fs::write(&index, &good).unwrap();
    assert!(vault.read_secret_value_by_name("ONE").unwrap().is_some());

    // One record's file under another record's name.
    let (from, to) = (
        sealed_path(&secrets_dir, &one.id),
        sealed_path(&secrets_dir, &two.id),
    );
    fs::copy(from, to).unwrap();
    let read = vault.read_secret_value_by_name("TWO");
    assert_eq!(read.unwrap_err(), VaultError::Storage);
}

#[test]
fn a_secret_resolves_only_for_exactly_its_own_site() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, _) = fixed_clock(1_764_637_200_000);
    let vault = open_env_key(&dir.path().join("secrets"), clock);
    let cases = [
        (Some("example.com"), "https://example.com", true),
        (Some("Example.COM."), "https://example.com", true),
        (Some("https://example.com"), "https://example.com", true),
        (
            Some("https://example.com/login"),
            "https://example.com",
            true,
        ),
        (
            Some("https://example.com:8443"),
            "https://example.com:8443",
            true,
        ),
        (Some("http://localhost:3000"), "http://localhost:3000", true),
        (Some("example.com"), "https://www.example.com", false),
        (Some("www.example.com"), "https://example.com", false),
        (Some("example.com"), "https://example.com.evil.test", false),
        (Some("example.com"), "https://example.com:8443", false),
        (
            Some("https://example.com"),
            "https://example.com:8443",
            false,
        ),
        (Some("example.com"), "http://example.com", false),
        (Some("http://example.com"), "http://example.com", false),
        (Some("localhost"), "http://localhost:3000", false),
        (Some("example.com:8443"), "https://example.com:8443", false),
        (Some("example.com@evil.test"), "https://evil.test", false),
        (Some("example.com/x"), "https://example.com", false),
        // Not in the form normalize_secret_origin gives.
        (Some("example.com"), "https://example.com/", false),
        (Some("example.com"), "https://EXAMPLE.com", false),
        (Some("example.com"), "example.com", false),
        (Some("example.com"), "", false),
        (None, "https://example.com", false),
    ];
    for (n, (domain, origin, matches)) in cases.into_iter().enumerate() {
        let entry = vault.create(secret(&format!("KEY_{n}"), domain)).unwrap();
        match vault.resolve_for_origin(&entry.id, origin) {
            Ok(value) => {
                assert!(matches, "{domain:?} {origin}");
                assert_eq!(value.expose().as_slice(), CANARY_INITIAL.as_bytes());
            }
            Err(error) => {
                assert!(!matches, "{domain:?} {origin} {error:?}");
                assert_eq!(error.code(), "origin_mismatch");
                assert!(!format!("{error} {error:?}").contains("canary"));
            }
        }
    }
    let missing = vault.resolve_for_origin(&new_secret_id(), "https://example.com");
    assert_eq!(missing.unwrap_err().code(), "not_found");
}

/// Every event's fields, as text.
#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<String>>);

impl tracing::Subscriber for CapturedLogs {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Text<'a>(&'a mut String);
        impl tracing::field::Visit for Text<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push_str(&format!("{field}={value:?} "));
            }
        }
        event.record(&mut Text(&mut self.0.lock().unwrap()));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn logs_and_debug_never_show_a_value_a_key_or_a_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let secrets_dir = dir.path().join("secrets");
    let (clock, _) = fixed_clock(1_764_637_200_000);
    let logs = CapturedLogs::default();
    tracing::subscriber::with_default(logs.clone(), || {
        let store = FileSecretStore::open(&secrets_dir).unwrap();
        let plaintext = format!("{VALUE_KEY_PREFIX}sec_{}", "0".repeat(32));
        crate::SecretStore::create(&store, &plaintext, CANARY_INITIAL.as_bytes()).unwrap();
        let passphrase = || HostSecret::new("canary passphrase".to_owned());
        let backend = VaultBackend::PassphraseKdf(passphrase());
        assert!(!format!("{backend:?}").contains("canary"));
        let vault =
            ManagedSecretsVault::open_with_backend(&secrets_dir, clock.clone(), backend).unwrap();
        let entry = vault.create(secret("KEY", Some("a.example"))).unwrap();
        vault.rotate_master_key().unwrap();
        assert!(vault.read_secret_value_by_name("KEY").unwrap().is_some());
        let path = sealed_path(&secrets_dir, &entry.id);
        let mut sealed = fs::read(&path).unwrap();
        *sealed.last_mut().unwrap() ^= 1;
        fs::write(&path, sealed).unwrap();
        assert!(vault.read_secret_value_by_name("KEY").is_err());
        let wrong = VaultBackend::PassphraseKdf(HostSecret::new("canary passphrasf".to_owned()));
        let other = ManagedSecretsVault::open_with_backend(&secrets_dir, clock, wrong).unwrap();
        assert!(other.read_secret_value_by_name("KEY").is_err());
        assert!(!format!("{vault:?} {:?}", vault.status()).contains("canary"));
    });
    let text = logs.0.lock().unwrap().clone();
    assert!(text.contains("does not open"), "the capture works: {text}");
    assert!(!text.contains("canary"), "{text}");
}

#[test]
fn the_ephemeral_vault_is_shared_in_the_process_and_writes_no_value() {
    let dir = tempfile::tempdir().unwrap();
    let secrets_dir = dir.path().join("secrets");
    let open = || {
        let (clock, _) = fixed_clock(1_764_637_200_000);
        ManagedSecretsVault::open_with_backend(&secrets_dir, clock, VaultBackend::EphemeralMemory)
            .unwrap()
    };
    let created = open().create(secret("KEY", None)).unwrap();
    let value = open().read_secret_value_by_name("KEY").unwrap().unwrap();
    assert_eq!(value.as_str(), CANARY_INITIAL);
    no_file_holds(dir.path(), CANARY_INITIAL);
    assert!(!sealed_path(&secrets_dir, &created.id).exists());
    assert!(!secrets_dir.join("vault-state.json").exists());
}

// On people's disks: a change here makes their records unreadable.
#[test]
fn the_binding_text_of_a_domain_never_changes() {
    for (domain, bound) in [
        (None, ""),
        (Some("  API.Example.com. "), "api.example.com"),
        (Some("https://Example.com:443/login"), "https://example.com"),
        (Some("http://localhost:3000"), "http://localhost:3000"),
        (Some("not://"), "null"),
        (Some("*.example.com"), "*.example.com"),
    ] {
        assert_eq!(normalized_binding_origin(domain), bound, "{domain:?}");
    }
}

fn item(name: &str, domain: Option<&str>, payload: VaultPayload) -> VaultItem {
    VaultItem {
        name: name.into(),
        domain: domain.map(Into::into),
        access: VaultAgentAccessPolicy::AskEveryTime,
        payload,
    }
}

fn login(name: &str, domain: Option<&str>, username: &str) -> VaultItem {
    let payload = LoginPayload {
        username: username.into(),
        password: CANARY_INITIAL.into(),
        totp: None,
        previous_passwords: Vec::new(),
    };
    item(name, domain, VaultPayload::Login(payload))
}

fn api_key(name: &str, domain: &str) -> VaultItem {
    let payload = ApiKeyPayload {
        value: CANARY_ROTATED.into(),
        allowed_hosts: Vec::new(),
    };
    item(name, Some(domain), VaultPayload::ApiKey(payload))
}

fn card(name: &str) -> VaultItem {
    let card = PaymentCardPayload::new("4242 4242 4242 4242", "7", "31", "A Person").unwrap();
    item(name, Some("shop.example"), VaultPayload::PaymentCard(card))
}

struct Place {
    dir: tempfile::TempDir,
    vault: ManagedSecretsVault,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let vault = open_env_key(dir.path(), fixed_clock(1_764_637_200_000).0);
        Self { dir, vault }
    }

    fn save(&self, item: VaultItem) -> Result<ManagedSecretEntry, VaultError> {
        self.vault.create_item(SecretScope::Global, None, item)
    }

    fn state_version(&self) -> u32 {
        self.vault
            .core
            .read_state()
            .unwrap()
            .unwrap()
            .schema_version
    }

    /// Changes the list on disk, as an older GOAT or a person with an editor would.
    fn edit_list(&self, edit: impl Fn(&mut serde_json::Value)) {
        let path = self.dir.path().join(INDEX_FILENAME);
        let mut list = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        edit(&mut list);
        fs::write(&path, list.to_string()).unwrap();
    }
}

#[test]
fn items_are_sealed_whole_and_each_kind_gives_only_its_own_value() {
    let place = Place::new();
    let plain = place.vault.create(secret("PLAIN", Some("a.example")));
    assert_eq!(plain.unwrap().vault, None);
    // Until the first item an older GOAT can use this vault.
    assert_eq!(place.state_version(), 2);
    let signed_in = place
        .save(login("Shop", Some("https://shop.example"), "canary-user"))
        .unwrap();
    assert_eq!(place.state_version(), 3);
    place.save(api_key("API", "api.example")).unwrap();
    let paid = place.save(card("Visa")).unwrap();
    for value in [CANARY_INITIAL, CANARY_ROTATED, "canary-user", "42424242"] {
        no_file_holds(place.dir.path(), value);
    }
    let summary = signed_in.vault.clone().unwrap();
    assert_eq!(
        summary.item_kind,
        Some(goat2_contracts::VaultItemKind::Login)
    );

    let by_name = |name: &str| place.vault.read_secret_value_by_name(name).unwrap();
    assert_eq!(by_name("PLAIN").unwrap().as_str(), CANARY_INITIAL);
    assert_eq!(by_name("api").unwrap().as_str(), CANARY_ROTATED);
    assert!(by_name("Shop").is_none() && by_name("Visa").is_none());
    assert!(!place.vault.has_secret_by_name("Shop").unwrap());
    let on_site = |entry: &ManagedSecretEntry, site: &str| {
        let value = place.vault.resolve_for_origin(&entry.id, site);
        value.map(|value| String::from_utf8(value.expose().clone()).unwrap())
    };
    // The password alone, without the user name beside it.
    assert_eq!(
        on_site(&signed_in, "https://shop.example").unwrap(),
        CANARY_INITIAL
    );
    let refused = Err(ResolveSecretError::Vault(VaultError::Refused));
    assert_eq!(on_site(&paid, "https://shop.example"), refused);
    let raw = SecretPlaintext::new("raw");
    assert_eq!(
        place.vault.rotate(&paid.id, raw).unwrap_err(),
        VaultError::Refused
    );

    // A new master key takes the items along.
    place.vault.rotate_master_key().unwrap();
    let state = place.vault.core.read_state().unwrap().unwrap();
    assert!(state.retiring.is_none(), "the old key is gone");
    assert_eq!(by_name("api").unwrap().as_str(), CANARY_ROTATED);
    assert_eq!(
        on_site(&signed_in, "https://shop.example").unwrap(),
        CANARY_INITIAL
    );
}

#[test]
fn edited_files_neither_loosen_nor_move_a_secret() {
    use crate::secret_fetch::{
        ManagedSecretsVaultAdapter, SecretFetchError, SecretFetchVault as _,
    };
    let place = Place::new();
    let mut never = api_key("NEVER", "api.example");
    never.access = VaultAgentAccessPolicy::NeverShare;
    let never = place.save(never).unwrap();
    let asked = place.save(api_key("ASKED", "api.example")).unwrap();
    let shop = place
        .save(login("SHOP", Some("api.example"), "ann"))
        .unwrap();
    let raw = place
        .vault
        .create(secret("RAW", Some("api.example")))
        .unwrap();
    let adapter = ManagedSecretsVaultAdapter::new(&place.vault);
    let read = |name: &str| {
        let read = adapter.read_secret_value(name)?;
        Ok(read.map(|(binding, _)| binding.domain))
    };
    let on_site = place.vault.items_for_origin("https://api.example").unwrap();
    assert!(on_site.len() == 3 && on_site.iter().all(|e| e.id != never.id));

    // What a rewrite by a GOAT that does not know the field leaves, with another site.
    place.edit_list(|list| {
        for entry in list["entries"].as_array_mut().unwrap() {
            entry.as_object_mut().unwrap().remove("vault");
            entry["domain"] = "evil.example".into();
        }
    });
    // The list is believed for the first look, never for the value.
    assert_eq!(
        adapter.find_binding("ASKED").unwrap().unwrap().domain,
        "evil.example"
    );
    assert_eq!(read("ASKED").unwrap().as_deref(), Some("api.example"));
    assert_eq!((read("NEVER"), read("SHOP")), (Ok(None), Ok(None)));
    assert_eq!(read("RAW"), Err(SecretFetchError::VaultUnavailable));
    let resolve = |id: &str, site: &str| place.vault.resolve_for_origin(id, site).unwrap_err();
    let refused = ResolveSecretError::Vault(VaultError::Refused);
    assert_eq!(resolve(&never.id, "https://api.example"), refused);
    for id in [&asked.id, &shop.id] {
        assert_eq!(
            resolve(id, "https://evil.example"),
            ResolveSecretError::OriginMismatch
        );
    }

    // An item that claims to be a raw value opens as neither, and no new value is sealed for the site in the list.
    let path = sealed_path(place.dir.path(), &asked.id);
    let item = fs::read(&path).unwrap();
    let mut renamed = item.clone();
    renamed[..12].copy_from_slice(b"GOATVLT2\0\0\0\x02");
    fs::write(&path, renamed).unwrap();
    assert_eq!(read("ASKED"), Err(SecretFetchError::VaultUnavailable));
    for id in [&asked.id, &raw.id] {
        let rotated = place.vault.rotate(id, SecretPlaintext::new("new-value"));
        assert_eq!(rotated.unwrap_err(), VaultError::Storage);
    }
    fs::write(&path, item).unwrap();
    fs::remove_file(sealed_path(place.dir.path(), &raw.id)).unwrap();
    let rotated = place
        .vault
        .rotate(&raw.id, SecretPlaintext::new("new-value"));
    assert_eq!(
        rotated.unwrap_err(),
        VaultError::Storage,
        "nothing proves the site"
    );

    // One key does not pass for another.
    place.edit_list(|list| {
        for entry in list["entries"].as_array_mut().unwrap() {
            let other = if entry["name"] == "ASKED" {
                "NEVER"
            } else {
                "ASKED"
            };
            entry["name"] = other.into();
        }
        list["entries"]
            .as_array_mut()
            .unwrap()
            .retain(|e| e["id"] != raw.id.as_str());
    });
    assert_eq!((read("NEVER"), read("ASKED")), (Ok(None), Ok(None)));
}

#[test]
fn an_item_is_checked_before_it_is_saved() {
    let place = Place::new();
    place.vault.create(secret("KEY", None)).unwrap();
    let long = "x".repeat(MAX_MANAGED_SECRET_VALUE_BYTES + 1);
    let with_password = |password: &str| {
        let mut item = login("Shop", None, "ann");
        let VaultPayload::Login(login) = &mut item.payload else {
            unreachable!()
        };
        login.password = password.into();
        item
    };
    let mut unknown = api_key("API", "api.example");
    unknown.access = VaultAgentAccessPolicy::Unknown("later".into());
    for (item, error) in [
        (api_key(" ", "api.example"), VaultError::InvalidName),
        (
            api_key("API", &"d".repeat(MAX_MANAGED_SECRET_DOMAIN_CHARS + 1)),
            VaultError::InvalidDomain,
        ),
        (with_password(""), VaultError::EmptyValue),
        (with_password(&long), VaultError::ValueTooLarge),
        (login("Shop", None, &long), VaultError::ValueTooLarge),
        (unknown, VaultError::Refused),
        (api_key("KEY", "api.example"), VaultError::AlreadyExists),
    ] {
        assert_eq!(place.save(item).unwrap_err(), error);
    }
    assert_eq!(place.state_version(), 2, "a refused item changes nothing");
    // The spaces of a password are part of it.
    let saved = place.save(with_password(" pass word ")).unwrap();
    let VaultPayload::Login(login) = place.vault.read_item(&saved).unwrap().payload else {
        panic!("a login")
    };
    assert_eq!(login.password.as_str(), " pass word ");
}

#[test]
fn a_damaged_item_still_holds_its_site_and_a_newer_one_moves_to_the_new_key() {
    let place = Place::new();
    let site = Some("shop.example");
    let shop = place.save(login("Shop", site, "ann")).unwrap();
    place.vault.create(secret("SHOP", None)).unwrap();
    // The login comes first in the list, whatever order the two were written in.
    place.edit_list(|list| {
        let entries = list["entries"].as_array_mut().unwrap();
        entries.sort_by_key(|entry| entry["id"] != shop.id.as_str());
    });
    let path = sealed_path(place.dir.path(), &shop.id);
    let sealed = fs::read(&path).unwrap();
    let mut damaged = sealed.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    // Its user name cannot be read, so it might be the same account.
    let other = place.save(login("Other", site, "bob"));
    assert_eq!(other.unwrap_err(), VaultError::AlreadyExists);
    let key = place.vault.read_secret_value_by_name("SHOP").unwrap();
    assert_eq!(key.unwrap().as_str(), CANARY_INITIAL);
    fs::write(&path, sealed).unwrap();

    let (record, newer) = (managed_record(&shop), br#"{"from":"a newer GOAT"}"#);
    {
        let held = place.vault.core.hold().unwrap();
        let unlocked = place.vault.core.unlock_to_write(&held).unwrap();
        let binding = unlocked.binding(Format::Item, &record);
        assert_eq!(
            (binding.kind, binding.origin),
            ("vault-item", ""),
            "on people's disks"
        );
        unlocked.seal_record(Format::Item, &record, newer).unwrap();
    }
    place.vault.rotate_master_key().unwrap();
    let state = place.vault.core.read_state().unwrap().unwrap();
    assert!(state.retiring.is_none() && state.schema_version == 3);
    let moved = place
        .vault
        .core
        .open_record_as(Format::Item, &record)
        .unwrap();
    assert_eq!(moved.unwrap().expose().as_slice(), newer);
}

#[test]
fn a_vault_with_items_is_refused_by_an_older_goat_and_its_version_cannot_be_edited() {
    let place = Place::new();
    place.save(api_key("API", "api.example")).unwrap();
    // An older GOAT opens a vault only when this says 2.
    let path = place.dir.path().join("vault-state.json");
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["schemaVersion"], 3);
    state["schemaVersion"] = 2.into();
    fs::write(&path, state.to_string()).unwrap();
    assert_eq!(
        place.vault.read_secret_value_by_name("API").unwrap_err(),
        VaultError::Unavailable
    );
}

#[test]
fn an_item_keeps_its_stored_form_and_refuses_a_field_it_does_not_know() {
    let setup = r#"{"secret":"JBSWY3DP","algorithm":"SHA1","digits":6,"period":30}"#;
    let totp = |json: &str| serde_json::from_str(json).unwrap();
    let mut with_code = login("Shop", Some("shop.example"), "ann");
    let VaultPayload::Login(payload) = &mut with_code.payload else {
        unreachable!()
    };
    payload.totp = Some(totp(setup));
    payload.previous_passwords = vec!["0ld-one".into()];
    let mut with_hosts = api_key("Shop", "shop.example");
    let VaultPayload::ApiKey(payload) = &mut with_hosts.payload else {
        unreachable!()
    };
    payload.allowed_hosts = vec!["files.example".into()];
    // These texts are on people's disks.
    for (item, payload) in [
        (with_code, format!(r#"{{"login":{{"username":"ann","password":"{CANARY_INITIAL}","totp":{setup},"previousPasswords":["0ld-one"]}}}}"#)),
        (card("Shop"), r#"{"payment_card":{"number":"4242424242424242","expiryMonth":"7","expiryYear":"2031","name":"A Person"}}"#.into()),
        (api_key("Shop", "shop.example"), format!(r#"{{"api_key":{{"value":"{CANARY_ROTATED}"}}}}"#)),
        (with_hosts, format!(r#"{{"api_key":{{"value":"{CANARY_ROTATED}","allowedHosts":["files.example"]}}}}"#)),
        (item("Shop", Some("shop.example"), VaultPayload::TotpOnly(totp(setup))), format!(r#"{{"totp_only":{setup}}}"#)),
        (item("Shop", Some("shop.example"), VaultPayload::Secret("s3cret".into())), r#"{"secret":"s3cret"}"#.into()),
    ] {
        let shown = format!("{item:?}");
        for value in [CANARY_INITIAL, CANARY_ROTATED, "4242", "JBSWY3DP", "s3cret", "ann", "0ld-one"] {
            assert!(!shown.contains(value), "{shown}");
        }
        let text = serde_json::to_string(&item).unwrap();
        let head = r#"{"name":"Shop","domain":"shop.example","access":"ask_every_time","payload":"#;
        assert_eq!(text, format!("{head}{payload}}}"));
        assert!(serde_json::from_str::<VaultItem>(&text).is_ok());
        // At the end of each object in it, the item itself included. A card's security code is such a field.
        for (at, _) in text.match_indices('}') {
            let (before, after) = text.split_at(at);
            let more = format!(r#"{before},"cvc":"737"{after}"#);
            assert!(serde_json::from_str::<VaultItem>(&more).is_err(), "{more}");
        }
    }
}

#[test]
fn accounts_share_a_site_but_nothing_that_is_read_by_name_shares_a_name() {
    let place = Place::new();
    let site = Some("shop.example");
    place.save(login("Shop", site, "ann@example.com")).unwrap();
    place.save(login("Shop", site, "bob@example.com")).unwrap();
    place.save(login("No site", None, "ann")).unwrap();
    place.vault.create(secret("KEY", None)).unwrap();
    place.save(card("KEY")).unwrap();
    let taken = |item: VaultItem| place.save(item).unwrap_err() == VaultError::AlreadyExists;
    // The same site in another spelling and the same user in another case.
    let again = login("Other", Some("https://shop.example/"), "Ann@example.com");
    assert!(taken(again));
    assert!(taken(login("no SITE", None, "bob")));
    assert!(taken(api_key("key", "api.example")) && taken(card("key")));
    place.save(api_key("API", "api.example")).unwrap();
    let plain = place.vault.create(secret("api", None));
    assert_eq!(plain.unwrap_err(), VaultError::AlreadyExists);
}

#[test]
fn a_login_keeps_its_last_five_passwords_and_no_one_reads_them_by_accident() {
    let place = Place::new();
    let shop = place
        .save(login("Shop", Some("shop.example"), "ann"))
        .unwrap();
    let rotate = |value: &str| place.vault.change_password(&shop.id, value.into()).unwrap();
    let kept = || {
        let VaultPayload::Login(login) = place.vault.read_item(&shop).unwrap().payload else {
            panic!("a login")
        };
        let earlier = login
            .previous_passwords
            .iter()
            .map(|p| p.as_str().to_owned());
        (
            login.password.as_str().to_owned(),
            earlier.collect::<Vec<_>>(),
        )
    };
    // The same password again is not an earlier one.
    let listed = rotate(CANARY_INITIAL);
    assert!(!listed.vault.unwrap().has_previous_password && kept().1.is_empty());
    for n in 1..=7 {
        let listed = rotate(&format!("canary-password-{n}"));
        assert!(listed.vault.unwrap().has_previous_password && listed.rotated_at.is_some());
    }
    let earlier = [6, 5, 4, 3, 2].map(|n| format!("canary-password-{n}"));
    assert_eq!(kept(), ("canary-password-7".into(), earlier.to_vec()));
    let filled = place
        .vault
        .resolve_for_origin(&shop.id, "https://shop.example")
        .unwrap();
    assert_eq!(filled.expose().as_slice(), b"canary-password-7");
    no_file_holds(place.dir.path(), "canary-password");

    // A key that is set by its name does not become the password of a login.
    let set = place.vault.rotate(&shop.id, "a-provider-key".into());
    assert_eq!(set.unwrap_err(), VaultError::Refused);
    assert_eq!(kept().0, "canary-password-7");

    // A new login keeps no more of them than an old one.
    let mut other = login("Other", Some("shop.example"), "bob");
    let VaultPayload::Login(payload) = &mut other.payload else {
        unreachable!()
    };
    payload.previous_passwords = vec!["earlier".into(); 7];
    let other = place.save(other).unwrap();
    let VaultPayload::Login(other) = place.vault.read_item(&other).unwrap().payload else {
        panic!("a login")
    };
    assert_eq!(other.previous_passwords.len(), 5);

    // A key gets its new value and keeps the rest. A card has no one value.
    let mut key = api_key("API", "api.example");
    let VaultPayload::ApiKey(payload) = &mut key.payload else {
        unreachable!()
    };
    payload.allowed_hosts = vec!["files.example".into()];
    let key = place.save(key).unwrap();
    let raw = place.vault.create(secret("RAW", None)).unwrap();
    for id in [&key.id, &raw.id] {
        let set = place.vault.change_password(id, "a-password".into());
        assert_eq!(set.unwrap_err(), VaultError::Refused);
    }
    let listed = place.vault.rotate(&key.id, "new-key-value".into()).unwrap();
    assert_eq!(listed.vault.unwrap().allowed_hosts, ["files.example"]);
    let named = place.vault.read_named("API").unwrap().unwrap();
    assert_eq!(
        (named.value.as_str(), named.allowed_hosts.as_slice()),
        ("new-key-value", &["files.example".to_owned()][..])
    );
}

#[test]
fn an_allowed_host_is_one_exact_name() {
    use crate::secret_fetch::SecretFetchVault as _;
    let place = Place::new();
    let with_hosts = |name: &str, hosts: &[&str]| {
        let mut key = api_key(name, "api.example");
        let VaultPayload::ApiKey(payload) = &mut key.payload else {
            unreachable!()
        };
        payload.allowed_hosts = hosts.iter().map(|host| (*host).to_owned()).collect();
        key
    };
    let hosts = [
        " Files.Example. ",
        "files.example",
        "me.github.io",
        "bücher.example",
    ];
    let key = place.save(with_hosts("API", &hosts)).unwrap();
    let stored = ["files.example", "me.github.io", "xn--bcher-kva.example"];
    assert_eq!(key.vault.as_ref().unwrap().allowed_hosts, stored);
    for (origin, allowed) in [
        ("https://api.example", true),
        ("https://me.github.io", true),
        ("https://other.github.io", false),
        ("https://files.example:8443", false),
        ("http://files.example", false),
    ] {
        let resolved = place.vault.resolve_for_origin(&key.id, origin);
        assert_eq!(resolved.is_ok(), allowed, "{origin}");
    }
    let adapter = crate::secret_fetch::ManagedSecretsVaultAdapter::new(&place.vault);
    assert_eq!(
        adapter.find_binding("API").unwrap().unwrap().allowed_hosts,
        stored
    );
    let (binding, _) = adapter.read_secret_value("API").unwrap().unwrap();
    assert_eq!(
        (binding.domain.as_str(), &binding.allowed_hosts[..]),
        ("api.example", &stored.map(str::to_owned)[..])
    );
    // The sealed hosts decide, whatever the list says.
    place.edit_list(|list| {
        list["entries"][0]["vault"]["allowedHosts"] = serde_json::json!(["evil.example"])
    });
    let refused = place
        .vault
        .resolve_for_origin(&key.id, "https://evil.example");
    assert_eq!(refused.unwrap_err(), ResolveSecretError::OriginMismatch);
    assert_eq!(
        place
            .vault
            .read_named("API")
            .unwrap()
            .unwrap()
            .allowed_hosts,
        stored
    );

    for host in [
        "github.io",
        "co.uk",
        "example",
        "localhost",
        "",
        "*.example.com",
        "files.example:443",
        "https://files.example",
        "files.example/a",
        "u@files.example",
        "files.example\\a",
        "8.8.8.8",
        "0x7f.1",
        "[::1]",
        "files%2eexample.com",
    ] {
        let saved = place.save(with_hosts("Bad", &[host]));
        assert_eq!(saved.unwrap_err(), VaultError::InvalidDomain, "{host}");
    }
    let many: Vec<_> = (0..21).map(|n| format!("h{n}.example")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    assert!(place.save(with_hosts("Many", &many)).is_err());
    assert!(place.save(with_hosts("Many", &many[1..])).is_ok());
}
