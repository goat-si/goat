use std::sync::atomic::{AtomicI64, Ordering};

use super::*;

pub(super) const CANARY_INITIAL: &str = "canary-super-secret-value-9f8e7d6c";
pub(super) const CANARY_ROTATED: &str = "canary-rotated-secret-value-1a2b3c4d";

pub(super) fn fixed_clock(start_ms: i64) -> (Clock, Arc<AtomicI64>) {
    let now = Arc::new(AtomicI64::new(start_ms));
    let handle = now.clone();
    let clock: Clock = Arc::new(move || handle.load(Ordering::SeqCst));
    (clock, now)
}

pub(super) fn open_env_key(dir: &Path, clock: Clock) -> ManagedSecretsVault {
    let backend = VaultBackend::EnvKey(HostSecret::new([5; 32]));
    ManagedSecretsVault::open_with_backend(dir, clock, backend).unwrap()
}

pub(super) fn sealed_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{VALUE_KEY_PREFIX}{id}.vault"))
}

pub(super) fn no_file_holds(dir: &Path, value: &str) {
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

pub(super) fn secret(name: &str, domain: Option<&str>) -> CreateManagedSecretInput {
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
        match vault.resolve_for_origin(&entry.id, origin, &"thr_1".into()) {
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
    let missing =
        vault.resolve_for_origin(&new_secret_id(), "https://example.com", &"thr_1".into());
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
