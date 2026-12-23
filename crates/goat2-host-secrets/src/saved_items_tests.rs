use goat2_contracts::{HostSecret, SecretPlaintext, SecretScope};

use super::*;
use crate::{CreateManagedSecretInput, VaultBackend};

const VALUE: &str = "canary-saved-value-5c1d";

struct Vault(tempfile::TempDir);

impl Vault {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn opener(&self) -> OpenVault {
        let dir = self.0.path().join("secrets");
        Arc::new(move || {
            let backend = VaultBackend::EnvKey(HostSecret::new([5; 32]));
            ManagedSecretsVault::open_with_backend(&dir, crate::system_clock(), backend)
        })
    }

    fn save(&self, name: &str, domain: Option<&str>) -> String {
        let input = CreateManagedSecretInput {
            name: name.into(),
            scope: SecretScope::Provider,
            domain: domain.map(Into::into),
            description: None,
            value: SecretPlaintext::new(VALUE),
        };
        (self.opener())().unwrap().create(input).unwrap().id
    }

    fn items(&self) -> SavedItems {
        SavedItems::with_vault(self.opener(), Arc::new(|thread| thread.as_str() == "own"))
    }
}

const SITE: Option<&str> = Some("https://a.example");

async fn offer(items: &SavedItems, kind: SecretRequestKind, site: Option<&str>) -> Offer {
    items.offer(&ThreadId::new("own"), &kind, site).await
}

#[tokio::test]
async fn only_items_for_the_exact_site_are_offered() {
    let vault = Vault::new();
    let id = vault.save("Work", Some("a.example"));
    vault.save("Other site", Some("b.example"));
    vault.save("Subdomain", Some("www.a.example"));
    vault.save("No site", None);
    let items = vault.items();
    let one = offer(&items, SecretRequestKind::Secret, SITE).await;
    let choice = VaultChoiceSummary {
        id,
        name: "Work".into(),
        origin: SITE.map(Into::into),
        username: None,
        provider: Some("local_vault".into()),
    };
    assert_eq!(
        one,
        Offer {
            choices: vec![choice],
            skip: None
        }
    );

    vault.save("Home", Some("https://a.example"));
    let two = offer(&items, SecretRequestKind::Secret, SITE).await;
    assert_eq!(two.skip, Some(VaultSkipReason::AccountChoice));
    let names: Vec<_> = two.choices.iter().map(|choice| &*choice.name).collect();
    assert_eq!(names, ["Home", "Work"]);
    let wire = serde_json::to_string(&two.choices).unwrap();
    assert!(!wire.contains("canary"), "{wire}");

    for n in 0..MAX_CHOICES {
        vault.save(&format!("More {n}"), Some("a.example"));
    }
    let many = offer(&items, SecretRequestKind::Secret, SITE).await;
    assert_eq!(many.choices.len(), MAX_CHOICES);
}

#[tokio::test]
async fn a_request_that_no_item_fits_says_why() {
    let vault = Vault::new();
    vault.save("Work", Some("a.example"));
    let items = vault.items();
    for (kind, site, reason) in [
        (SecretRequestKind::Login, SITE, VaultSkipReason::FieldKind),
        (SecretRequestKind::Card, SITE, VaultSkipReason::FieldKind),
        (SecretRequestKind::Code, SITE, VaultSkipReason::FieldKind),
        (SecretRequestKind::Secret, None, VaultSkipReason::NoSecret),
        (
            SecretRequestKind::Secret,
            Some("https://c.example"),
            VaultSkipReason::NoSecret,
        ),
        (
            SecretRequestKind::Secret,
            Some("http://a.example"),
            VaultSkipReason::InsecureOrigin,
        ),
    ] {
        let offered = offer(&items, kind.clone(), site).await;
        assert_eq!(offered, Offer::skipped(reason), "{kind:?} {site:?}");
    }
    let newer = SecretRequestKind::Unknown("passport".into());
    assert_eq!(offer(&items, newer, SITE).await, Offer::default());
}

#[tokio::test]
async fn a_thread_without_the_vault_is_told_nothing_and_gets_nothing() {
    let vault = Vault::new();
    let id = vault.save("Work", Some("a.example"));
    let items = vault.items();
    let guest = ThreadId::new("guest");
    let offered = items.offer(&guest, &SecretRequestKind::Secret, SITE).await;
    assert_eq!(offered, Offer::default());
    assert!(items.picked(&guest, &id, SITE).await.is_err());
    let own = items
        .picked(&ThreadId::new("own"), &id, SITE)
        .await
        .unwrap();
    assert_eq!(own.expose(), VALUE);
}

#[tokio::test]
async fn a_picked_item_is_read_only_for_its_own_site() {
    let vault = Vault::new();
    let id = vault.save("Work", Some("a.example"));
    let items = vault.items();
    let own = ThreadId::new("own");
    for site in [
        None,
        Some("https://b.example"),
        Some("http://a.example"),
        Some(""),
    ] {
        assert!(items.picked(&own, &id, site).await.is_err(), "{site:?}");
    }
    assert!(items.picked(&own, "sec_missing", SITE).await.is_err());
    (vault.opener())().unwrap().revoke(&id).unwrap();
    assert!(items.picked(&own, &id, SITE).await.is_err(), "revoked");
}

#[tokio::test]
async fn a_vault_that_does_not_open_in_time_does_not_hold_up_the_card() {
    let allowed: ThreadMayUseVault = Arc::new(|_| true);
    let closed = SavedItems::with_vault(Arc::new(|| Err(VaultError::Unavailable)), allowed.clone());
    let locked = Offer::skipped(VaultSkipReason::VaultLocked);
    assert_eq!(
        offer(&closed, SecretRequestKind::Secret, SITE).await,
        locked
    );

    let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&opened);
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let mut slow = SavedItems::with_vault(
        Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = wait.lock().unwrap().recv();
            Err(VaultError::Unavailable)
        }),
        allowed,
    );
    slow.patience = Duration::from_millis(20);
    let first = offer(&slow, SecretRequestKind::Secret, SITE).await;
    let second = offer(&slow, SecretRequestKind::Secret, SITE).await;
    let picked = slow.picked(&ThreadId::new("own"), "any", SITE).await;
    drop(go);
    assert_eq!([first, second], [locked.clone(), locked]);
    assert!(picked.is_err());
    // The first one holds the only thread. It may not even have started on a busy machine.
    assert!(opened.load(std::sync::atomic::Ordering::SeqCst) <= 1);
}
