use goat2_contracts::{HostSecret, SecretPlaintext, SecretScope, VaultAgentAccessPolicy};

use super::*;
use crate::vault::items::{
    ApiKeyPayload, LoginPayload, PaymentCardPayload, VaultItem, VaultPayload,
};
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

    fn save_item(&self, name: &str, domain: Option<&str>, payload: VaultPayload) -> String {
        let access = match name {
            "Never" => VaultAgentAccessPolicy::NeverShare,
            _ => VaultAgentAccessPolicy::AskEveryTime,
        };
        let (name, domain) = (name.into(), domain.map(Into::into));
        let item = VaultItem {
            name,
            domain,
            access: Some(access),
            payload,
        };
        let vault = (self.opener())().unwrap();
        vault
            .create_item(SecretScope::Global, None, item)
            .unwrap()
            .id
    }

    fn items(&self) -> SavedItems {
        SavedItems::with_vault(self.opener(), Arc::new(|thread| thread.as_str() == "own"))
    }
}

const SITE: Option<&str> = Some("https://a.example");

/// What the pick of `id` for a request of `kind` answers. The user name or number, then the secret.
async fn pick(
    items: &SavedItems,
    id: &str,
    kind: SecretRequestKind,
    cvc: Option<&str>,
    site: Option<&str>,
) -> Option<(String, String)> {
    let cvc = cvc.map(|cvc| Zeroizing::new(cvc.to_owned()));
    let picked = items
        .picked(&ThreadId::new("own"), id, &kind, cvc, site)
        .await;
    Some(match &picked.ok()?.0 {
        SecretRequestAnswer::Save { secret } => (String::new(), secret.clone()),
        SecretRequestAnswer::SaveLogin {
            username, password, ..
        } => (username.clone(), password.clone()),
        SecretRequestAnswer::SaveCard { number, cvc, .. } => (number.clone(), cvc.clone()),
        other => panic!("{other:?}"),
    })
}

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
        (SecretRequestKind::Login, SITE, VaultSkipReason::NoSecret),
        (SecretRequestKind::Card, SITE, VaultSkipReason::NoSecret),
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
    let picked = items.picked(&guest, &id, &SecretRequestKind::Secret, None, SITE);
    assert!(picked.await.is_err());
    let own = pick(&items, &id, SecretRequestKind::Secret, None, SITE).await;
    assert_eq!(own.unwrap().1, VALUE);
}

#[tokio::test]
async fn a_picked_item_is_read_only_for_its_own_site() {
    let vault = Vault::new();
    let id = vault.save("Work", Some("a.example"));
    let items = vault.items();
    let secret = SecretRequestKind::Secret;
    for site in [
        None,
        Some("https://b.example"),
        Some("http://a.example"),
        Some(""),
    ] {
        let picked = pick(&items, &id, secret.clone(), None, site).await;
        assert!(picked.is_none(), "{site:?}");
    }
    let missing = pick(&items, "sec_missing", secret.clone(), None, SITE).await;
    assert!(missing.is_none());
    (vault.opener())().unwrap().revoke(&id).unwrap();
    assert!(
        pick(&items, &id, secret, None, SITE).await.is_none(),
        "revoked"
    );
}

#[tokio::test]
async fn each_kind_of_item_answers_only_its_own_kind_of_request() {
    let vault = Vault::new();
    let login = |password: &str| {
        VaultPayload::Login(LoginPayload {
            username: "ann".into(),
            password: password.into(),
            totp: None,
            previous_passwords: vec!["canary-earlier".into()],
            custom_fields: Vec::new(),
        })
    };
    let card = || {
        let card = PaymentCardPayload::new("4242 4242 4242 4242", "7", "31", "A Person");
        VaultPayload::PaymentCard(card.unwrap())
    };
    let key = |hosts: &[&str]| {
        VaultPayload::ApiKey(ApiKeyPayload {
            value: " key-value\n".into(),
            allowed_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        })
    };
    let raw = vault.save("Raw", Some("a.example"));
    let shop = vault.save_item("Shop", Some("a.example"), login(" pass word "));
    let api = vault.save_item("Api", Some("a.example"), key(&["b.example"]));
    let visa = vault.save_item("Visa", None, card());
    let other = vault.save_item("Other shop card", Some("b.example"), card());
    let never = vault.save_item("Never", Some("a.example"), key(&[]));
    let items = vault.items();
    use SecretRequestKind::{Card, Code, Login, Secret};
    for (kind, cvc, names) in [
        (Secret, None, &["Api", "Raw"][..]),
        (Login, None, &["Shop"]),
        (Card, Some("003"), &["Visa"]),
        (Code, None, &[]),
    ] {
        let offered = offer(&items, kind.clone(), SITE).await;
        let shown: Vec<_> = offered.choices.iter().map(|choice| &*choice.name).collect();
        assert_eq!(shown, names, "{kind:?}");
        for (name, id) in [
            ("Raw", &raw),
            ("Shop", &shop),
            ("Api", &api),
            ("Visa", &visa),
            ("Other shop card", &other),
            ("Never", &never),
        ] {
            let picked = pick(&items, id, kind.clone(), cvc, SITE).await;
            let answer = match name {
                _ if !names.contains(&name) => None,
                "Raw" => Some(("", VALUE)),
                "Api" => Some(("", "key-value")),
                "Shop" => Some(("ann", " pass word ")),
                _ => Some(("4242424242424242", "003")),
            };
            let answer = answer.map(|(name, secret)| (name.to_owned(), secret.to_owned()));
            assert_eq!(picked, answer, "{name} for {kind:?}");
        }
    }
    assert!(
        pick(&items, &visa, Card, None, SITE).await.is_none(),
        "no code"
    );
    assert!(
        pick(&items, &shop, Login, Some("003"), SITE)
            .await
            .is_none()
    );
    let there = pick(&items, &api, Secret, None, Some("https://b.example")).await;
    assert_eq!(there.unwrap().1, "key-value", "an allowed host");

    // Each pick is written down with its thread first, or it gives nothing.
    let history = vault.0.path().join("secrets/vault-audit.jsonl");
    let text = std::fs::read_to_string(&history).unwrap();
    let last = text.lines().last().unwrap();
    for part in [r#""filled""#, r#""own""#, r#""https://b.example""#, &*api] {
        assert!(last.contains(part), "{last}");
    }
    std::fs::remove_file(&history).unwrap();
    std::fs::create_dir(&history).unwrap();
    assert!(pick(&items, &shop, Login, None, SITE).await.is_none());
}

#[tokio::test]
async fn a_vault_that_does_not_open_in_time_does_not_hold_up_the_card() {
    let allowed: ThreadMayUseVault = Arc::new(|_| true);
    let closed = SavedItems::with_vault(Arc::new(|| Err(VaultError::Unavailable)), allowed.clone());
    let locked = Offer::skipped(VaultSkipReason::VaultLocked);
    let got = offer(&closed, SecretRequestKind::Secret, SITE).await;
    assert_eq!(got, locked);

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
    drop(go);
    assert_eq!([first, second], [locked.clone(), locked]);
    // The first one holds the only thread. It may not even have started on a busy machine.
    assert!(opened.load(std::sync::atomic::Ordering::SeqCst) <= 1);
}
