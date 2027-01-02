// discipline-allow: test-no-duplicate-sibling-file these cover items.rs, and vault/tests.rs is at its line cap
//! Typed items, their rules and their history.

use super::items::{ApiKeyPayload, LoginPayload, PaymentCardPayload, VaultItem, VaultPayload};
use super::tests::{
    CANARY_INITIAL, CANARY_ROTATED, fixed_clock, no_file_holds, open_env_key, sealed_path, secret,
};
use super::*;
use goat2_contracts::{VaultLoginSaved, VaultLoginState};

fn item(name: &str, domain: Option<&str>, payload: VaultPayload) -> VaultItem {
    VaultItem {
        name: name.into(),
        domain: domain.map(Into::into),
        access: Some(VaultAgentAccessPolicy::AskEveryTime),
        payload,
    }
}

fn login(name: &str, domain: Option<&str>, username: &str) -> VaultItem {
    let payload = LoginPayload {
        username: username.into(),
        password: CANARY_INITIAL.into(),
        totp: None,
        previous_passwords: Vec::new(),
        custom_fields: Vec::new(),
    };
    item(name, domain, VaultPayload::Login(payload))
}

fn login_in(item: &mut VaultItem) -> &mut LoginPayload {
    match &mut item.payload {
        VaultPayload::Login(login) => login,
        _ => panic!("a login"),
    }
}

fn key_in(item: &mut VaultItem) -> &mut ApiKeyPayload {
    match &mut item.payload {
        VaultPayload::ApiKey(key) => key,
        _ => panic!("an API key"),
    }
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
    let got = summary.item_kind;
    assert_eq!(got, Some(goat2_contracts::VaultItemKind::Login));

    let by_name = |name: &str| place.vault.read_secret_value_by_name(name).unwrap();
    assert_eq!(by_name("PLAIN").unwrap().as_str(), CANARY_INITIAL);
    // Saved before there were rules.
    assert_eq!(place.vault.agent_access("PLAIN").unwrap(), None);
    assert_eq!(by_name("api").unwrap().as_str(), CANARY_ROTATED);
    assert!(by_name("Shop").is_none() && by_name("Visa").is_none());
    assert!(!place.vault.has_secret_by_name("Shop").unwrap());
    let on_site = |entry: &ManagedSecretEntry, site: &str| {
        Ok(match place.vault.pick_for_origin(&entry.id, site)? {
            Picked::Item(item) => item.single_value().map(|value| value.as_str().to_owned()),
            Picked::Value(_) => panic!("an item"),
        })
    };
    // Another machine gets neither.
    let refused = ResolveSecretError::Vault(VaultError::Refused);
    for entry in [&signed_in, &paid] {
        let sent =
            place
                .vault
                .resolve_for_origin(&entry.id, "https://shop.example", &"thr_1".into());
        assert_eq!(sent.unwrap_err(), refused);
    }
    // The password alone, without the user name beside it.
    let password = on_site(&signed_in, "https://shop.example").unwrap();
    assert_eq!(password.unwrap(), CANARY_INITIAL);
    let site = ResolveSecretError::OriginMismatch;
    assert_eq!(on_site(&paid, "https://other.example"), Err(site));
    assert_eq!(on_site(&paid, "https://shop.example"), Ok(None));
    let raw = SecretPlaintext::new("raw");
    let got = place.vault.rotate(&paid.id, raw).unwrap_err();
    assert_eq!(got, VaultError::Refused);

    // A new master key takes the items along.
    place.vault.rotate_master_key().unwrap();
    let state = place.vault.core.read_state().unwrap().unwrap();
    assert!(state.retiring.is_none(), "the old key is gone");
    assert_eq!(by_name("api").unwrap().as_str(), CANARY_ROTATED);
    let password = on_site(&signed_in, "https://shop.example").unwrap();
    assert_eq!(password.unwrap(), CANARY_INITIAL);
}

#[test]
fn edited_files_neither_loosen_nor_move_a_secret() {
    use crate::secret_fetch::{
        ManagedSecretsVaultAdapter, SecretFetchError, SecretFetchVault as _,
    };
    let place = Place::new();
    let mut never = api_key("NEVER", "api.example");
    never.access = Some(VaultAgentAccessPolicy::NeverShare);
    let never = place.save(never).unwrap();
    let asked = place.save(api_key("ASKED", "api.example")).unwrap();
    let shop = place
        .save(login("SHOP", Some("api.example"), "ann"))
        .unwrap();
    let raw = place
        .vault
        .create(secret("RAW", Some("api.example")))
        .unwrap();
    let adapter = ManagedSecretsVaultAdapter::new(&place.vault, "thr_1".into(), false);
    let read = |name: &str| {
        let read = adapter.read_secret_value(name)?;
        Ok(read.map(|(binding, _)| binding.domain))
    };
    let on_site = place.vault.items_for_origin("https://api.example").unwrap();
    let on_site: Vec<_> = on_site.iter().map(|entry| &*entry.name).collect();
    let got = on_site;
    assert_eq!(
        got,
        ["ASKED", "RAW"],
        "no login, and nothing that is never shared"
    );

    // What a rewrite by a GOAT that does not know the field leaves, with another site.
    place.edit_list(|list| {
        for entry in list["entries"].as_array_mut().unwrap() {
            entry.as_object_mut().unwrap().remove("vault");
            entry["domain"] = "evil.example".into();
        }
    });
    // The list is believed for the first look, never for the value.
    let got = adapter.find_binding("ASKED").unwrap().unwrap().domain;
    assert_eq!(got, "evil.example");
    assert_eq!(read("ASKED").unwrap().as_deref(), Some("api.example"));
    assert_eq!((read("NEVER"), read("SHOP")), (Ok(None), Ok(None)));
    assert_eq!(read("RAW"), Err(SecretFetchError::VaultUnavailable));
    let resolve = |id: &str, site: &str| {
        place
            .vault
            .resolve_for_origin(id, site, &"thr_1".into())
            .unwrap_err()
    };
    let refused = ResolveSecretError::Vault(VaultError::Refused);
    assert_eq!(resolve(&never.id, "https://api.example"), refused);
    for id in [&asked.id, &shop.id] {
        let got = resolve(id, "https://evil.example");
        assert_eq!(got, ResolveSecretError::OriginMismatch);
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
    let got = rotated.unwrap_err();
    assert_eq!(got, VaultError::Storage, "nothing proves the site");

    // The gate reads the sealed rule too. A rule from a newer GOAT and a wrong name count as "ask".
    let access = |name: &str| place.vault.agent_access(name).unwrap().unwrap();
    use VaultAgentAccessPolicy::{AskEveryTime, AutoUse};
    let mut auto = api_key("AUTO", "api.example");
    auto.access = Some(AutoUse);
    place.save(auto).unwrap();
    for (name, rule) in [
        ("AUTO", AutoUse),
        ("ASKED", AskEveryTime),
        ("NEVER", AskEveryTime),
        ("SHOP", AskEveryTime),
        ("NONE", AskEveryTime),
    ] {
        assert_eq!(access(name), rule, "{name}");
    }
    place.edit_list(|list| {
        for entry in list["entries"].as_array_mut().unwrap() {
            entry["vault"] = serde_json::json!({"itemKind": "api_key", "agentAccess": "auto_use"});
        }
    });
    let got = (access("ASKED"), access("SHOP"));
    assert_eq!(got, (AskEveryTime, AskEveryTime));
    // Without a card the read itself needs the rule, from the record it opens.
    let alone = ManagedSecretsVaultAdapter::new(&place.vault, "thr_1".into(), true);
    let given = |name: &str| alone.read_secret_value(name).unwrap().is_some();
    assert!(given("AUTO") && !given("ASKED") && !given("NEVER"));
    let plain = place.vault.create(secret("PLAIN", None)).unwrap();
    assert!(given("PLAIN"), "it has no rule");
    place.vault.revoke(&plain.id).unwrap();
    let mut newer = place.vault.read_named("AUTO").unwrap().unwrap();
    newer.access = Some(VaultAgentAccessPolicy::Unknown("later".into()));
    assert_eq!(newer.rule(), Some(AskEveryTime));
    assert!(!goes_without_card(newer.rule().as_ref()));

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
        let login = login_in(&mut item);
        login.password = password.into();
        item
    };
    let mut unknown = api_key("API", "api.example");
    unknown.access = Some(VaultAgentAccessPolicy::Unknown("later".into()));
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
        let got = (binding.kind, binding.origin);
        assert_eq!(got, ("vault-item", ""), "on people's disks");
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
    let got = place.vault.read_secret_value_by_name("API").unwrap_err();
    assert_eq!(got, VaultError::Unavailable);
}

#[test]
fn an_item_keeps_its_stored_form_and_refuses_a_field_it_does_not_know() {
    let setup = r#"{"secret":"JBSWY3DP","algorithm":"SHA1","digits":6,"period":30}"#;
    let totp = |json: &str| serde_json::from_str(json).unwrap();
    let mut with_code = login("Shop", Some("shop.example"), "ann");
    let payload = login_in(&mut with_code);
    payload.totp = Some(totp(setup));
    payload.previous_passwords = vec!["0ld-one".into()];
    let mut with_hosts = api_key("Shop", "shop.example");
    let payload = key_in(&mut with_hosts);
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
    // A host feature that sets or deletes its key by name gets the key, whichever comes first in the list.
    for card_first in [true, false] {
        place.edit_list(|list| {
            let entries = list["entries"].as_array_mut().unwrap();
            entries.sort_by_key(|entry| entry["vault"].is_null() == card_first);
        });
        let found = place.vault.find_by_name("key").unwrap().unwrap();
        assert_eq!((&*found.name, found.vault), ("KEY", None));
    }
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
        .pick_for_origin(&shop.id, "https://shop.example");
    let Ok(Picked::Item(filled)) = filled else {
        panic!("a login")
    };
    assert_eq!(filled.single_value().unwrap().as_str(), "canary-password-7");
    no_file_holds(place.dir.path(), "canary-password");

    // A key that is set by its name does not become the password of a login.
    let set = place.vault.rotate(&shop.id, "a-provider-key".into());
    assert_eq!(set.unwrap_err(), VaultError::Refused);
    assert_eq!(kept().0, "canary-password-7");

    // A new login keeps no more of them than an old one.
    let mut other = login("Other", Some("shop.example"), "bob");
    let payload = login_in(&mut other);
    payload.previous_passwords = vec!["earlier".into(); 7];
    let other = place.save(other).unwrap();
    let VaultPayload::Login(other) = place.vault.read_item(&other).unwrap().payload else {
        panic!("a login")
    };
    assert_eq!(other.previous_passwords.len(), 5);

    // A key gets its new value and keeps the rest. A card has no one value.
    let mut key = api_key("API", "api.example");
    let payload = key_in(&mut key);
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
    let got = (named.value.as_str(), named.allowed_hosts.as_slice());
    assert_eq!(got, ("new-key-value", &["files.example".to_owned()][..]));
}

#[test]
fn an_allowed_host_is_one_exact_name() {
    use crate::secret_fetch::SecretFetchVault as _;
    let place = Place::new();
    let with_hosts = |name: &str, hosts: &[&str]| {
        let mut key = api_key(name, "api.example");
        let payload = key_in(&mut key);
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
        let resolved = place
            .vault
            .resolve_for_origin(&key.id, origin, &"thr_1".into());
        assert_eq!(resolved.is_ok(), allowed, "{origin}");
    }
    let thread = goat2_contracts::ThreadId::new("thr_1");
    let adapter = crate::secret_fetch::ManagedSecretsVaultAdapter::new(&place.vault, thread, false);
    let got = adapter.find_binding("API").unwrap().unwrap().allowed_hosts;
    assert_eq!(got, stored);
    let (binding, _) = adapter.read_secret_value("API").unwrap().unwrap();
    let got = (binding.domain.as_str(), &binding.allowed_hosts[..]);
    assert_eq!(got, ("api.example", &stored.map(str::to_owned)[..]));
    // The sealed hosts decide, whatever the list says.
    place.edit_list(|list| {
        list["entries"][0]["vault"]["allowedHosts"] = serde_json::json!(["evil.example"])
    });
    let refused = place
        .vault
        .resolve_for_origin(&key.id, "https://evil.example", &"thr_1".into());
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

#[test]
fn no_value_leaves_before_its_use_is_written_down() {
    use crate::secret_fetch::{
        ManagedSecretsVaultAdapter, SecretFetchError, SecretFetchVault as _,
    };
    const SITE: &str = "https://api.example";
    let place = Place::new();
    let key = place.save(api_key("API", "api.example")).unwrap();
    let shop = place
        .save(login("Shop", Some("api.example"), "canary-user"))
        .unwrap();
    let raw = place
        .vault
        .create(secret("RAW", Some("api.example")))
        .unwrap();
    let path = place.dir.path().join("vault-audit.jsonl");
    let history = || -> Vec<serde_json::Value> {
        let text = fs::read_to_string(&path).unwrap();
        text.lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["entry"].take())
            .collect()
    };
    let adapter = |alone| ManagedSecretsVaultAdapter::new(&place.vault, "thr_1".into(), alone);
    let (adapter, alone) = (adapter(false), adapter(true));
    let url = url::Url::parse("https://api.example/private?q=1").unwrap();

    // A refused use is not one.
    place
        .vault
        .resolve_for_origin(&shop.id, SITE, &"thr_1".into())
        .unwrap_err();
    place
        .vault
        .resolve_for_origin(&key.id, "https://other.example", &"thr_1".into())
        .unwrap_err();
    assert_eq!(history().len(), 3, "only the three that were created");
    place
        .vault
        .resolve_for_origin(&raw.id, SITE, &"thr_1".into())
        .unwrap();
    let (api, _) = adapter.read_secret_value("API").unwrap().unwrap();
    adapter.record_use(&api, &url).unwrap();
    let (plain, _) = alone.read_secret_value("RAW").unwrap().unwrap();
    alone.record_use(&plain, &url).unwrap();
    place.vault.rotate(&raw.id, "new-value".into()).unwrap();
    place.vault.revoke(&raw.id).unwrap();
    let lines: Vec<_> = history()[3..]
        .iter()
        .map(|line| {
            let text = |name: &str| line[name].as_str().unwrap_or_default().to_owned();
            [
                text("action"),
                text("itemId"),
                text("threadId"),
                text("origin"),
            ]
        })
        .collect();
    // The site alone, without the address. A use names the thread it was for.
    let line = |action: &str, id: &str, thread: &str, site: &str| {
        [action, id, thread, site].map(String::from)
    };
    assert_eq!(
        lines,
        [
            line("filled", &raw.id, "thr_1", SITE),
            line("filled", &key.id, "thr_1", SITE),
            line("filled", &raw.id, "thr_1", SITE),
            line("changed", &raw.id, "", ""),
            line("deleted", &raw.id, "", ""),
        ]
    );
    let listed = place.vault.list().unwrap();
    let used = |id: &str| {
        listed
            .iter()
            .find(|e| e.id == id)
            .unwrap()
            .last_used_at
            .is_some()
    };
    assert!(used(&key.id) && !used(&shop.id));
    for value in [
        CANARY_INITIAL,
        CANARY_ROTATED,
        "new-value",
        "canary-user",
        "private",
    ] {
        no_file_holds(place.dir.path(), value);
    }

    // The owner deleted it, or a person has to be asked after all, since the value was read.
    let gone = place.save(api_key("GONE", "api.example")).unwrap();
    let (read, _) = adapter.read_secret_value("GONE").unwrap().unwrap();
    place.vault.revoke(&gone.id).unwrap();
    let mut never = api_key("NEVER", "api.example");
    never.access = Some(VaultAgentAccessPolicy::NeverShare);
    let never = place.save(never).unwrap();
    let before = history().len();
    let refused = place.vault.record_use(&never.id, None, SITE, false);
    assert_eq!(refused, Err(VaultError::Refused));
    for refused in [
        adapter.record_use(&read, &url),
        alone.record_use(&api, &url),
    ] {
        assert_eq!(refused, Err(SecretFetchError::SecretUnavailable));
    }
    // An item changed to look like a raw value since then does not count as one without a rule.
    let sealed = sealed_path(place.dir.path(), &key.id);
    let item = fs::read(&sealed).unwrap();
    let mut forged = item.clone();
    forged[..12].copy_from_slice(b"GOATVLT2\0\0\0\x02");
    fs::write(&sealed, forged).unwrap();
    assert!(alone.record_use(&api, &url).is_err());
    fs::write(&sealed, item).unwrap();
    assert_eq!(history().len(), before);

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let refused = place
        .vault
        .resolve_for_origin(&key.id, SITE, &"thr_1".into())
        .unwrap_err();
    assert_eq!(refused, ResolveSecretError::Vault(VaultError::Storage));
    assert!(adapter.record_use(&api, &url).is_err());
}

#[test]
fn a_person_changes_the_rule_of_an_entry_and_its_value_stays() {
    use VaultAgentAccessPolicy::{AskEveryTime, AutoUse};
    let place = Place::new();
    let vault = &place.vault;
    let raw = vault.create(secret("RAW", Some("api.example"))).unwrap();
    let change = |id: &str, patch: &str| {
        let patch = serde_json::from_str(patch).expect(patch);
        vault.update_metadata(id, patch)
    };
    let value = || vault.read_secret_value_by_name("KEY").unwrap().unwrap();

    // A name and a description do not make it an item.
    let patch = r#"{"name": "KEY", "description": "for the shop"}"#;
    let named = change(&raw.id, patch).unwrap();
    assert_eq!((&*named.name, named.vault), ("KEY", None));
    assert_eq!(value().as_str(), CANARY_INITIAL);
    let one_site = change(&raw.id, r#"{"allowedHosts": ["cdn.example"]}"#);
    assert_eq!(one_site, Err(VaultError::Refused));
    // A kind alone sets no rule that nobody chose. From now on an older GOAT refuses this vault.
    assert_eq!(place.state_version(), 2);
    let kind = change(&raw.id, r#"{"itemKind": "api_key"}"#).unwrap();
    assert_eq!(place.state_version(), 3);
    assert_eq!(kind.vault.unwrap().agent_access, None);
    assert_eq!(vault.read_named("KEY").unwrap().unwrap().access, None);
    // A name that somebody put into the list is not sealed by another change.
    place.edit_list(|list| list["entries"][0]["name"] = "FORGED".into());
    let described = change(&raw.id, r#"{"description": "x"}"#).unwrap();
    assert_eq!(described.name, "KEY");
    let patch =
        r#"{"agentAccess": "auto_use", "allowedHosts": ["CDN.example"], "description": ""}"#;
    assert_eq!(change(&raw.id, patch).unwrap().description, None);
    let sealed = vault.read_named("KEY").unwrap().unwrap();
    let got = (sealed.rule(), &*sealed.allowed_hosts);
    assert_eq!(got, (Some(AutoUse), &["cdn.example".into()][..]));
    assert_eq!(sealed.domain.as_deref(), Some("api.example"));
    assert_eq!(value().as_str(), CANARY_INITIAL);
    for (site, found) in [("api", 1), ("cdn", 1), ("www", 0)] {
        let listed = vault.items_for_origin(&format!("https://{site}.example"));
        assert_eq!(listed.unwrap().len(), found, "{site}");
    }
    // Only what the change names is different.
    let asks = change(&raw.id, r#"{"agentAccess": "ask_every_time"}"#).unwrap();
    let shown = asks.vault.unwrap();
    let got = (shown.agent_access, &*shown.allowed_hosts);
    assert_eq!(got, (Some(AskEveryTime), &["cdn.example".into()][..]));

    let mut unruled = card("Visa");
    unruled.access = None;
    let paid = place.save(unruled).unwrap();
    let rule = paid.vault.as_ref().unwrap().agent_access.clone();
    assert_eq!(rule, Some(AskEveryTime));
    let both = vault.create(secret("BOTH", None)).unwrap();
    let hosts = r#"{"itemKind": "api_key", "allowedHosts": ["cdn.example"]}"#;
    change(&both.id, hosts).unwrap();
    let shop = place.save(login("Shop", None, "ann")).unwrap();
    let other = vault.create(secret("OTHER", None)).unwrap();
    let list = vault.list().unwrap();
    use VaultError::{InvalidDomain, Refused};
    for (id, patch, error) in [
        (&paid.id, r#"{"agentAccess": "auto_use"}"#, Refused),
        (&paid.id, r#"{"itemKind": "secret"}"#, Refused),
        (&shop.id, r#"{"itemKind": "api_key"}"#, Refused),
        (&raw.id, r#"{"itemKind": "secret"}"#, Refused),
        (&raw.id, r#"{"name": " "}"#, VaultError::InvalidName),
        (&raw.id, r#"{"name": "other"}"#, VaultError::AlreadyExists),
        (&raw.id, r#"{"allowedHosts": ["*.example"]}"#, InvalidDomain),
    ] {
        assert_eq!(change(id, patch), Err(error), "{patch}");
    }
    assert_eq!(vault.list().unwrap(), list);
    // An older GOAT left a newer value beside the sealed one. Nobody may delete it unseen.
    let left = crate::migration::plaintext_path(place.dir.path(), &managed_record(&other).name);
    fs::write(&left, "newer").unwrap();
    let auto = change(&other.id, r#"{"agentAccess": "auto_use"}"#);
    assert_eq!(auto, Err(VaultError::Storage));
    assert_eq!(fs::read(&left).unwrap(), b"newer");
    change(&raw.id, r#"{"itemKind": "secret", "allowedHosts": []}"#).unwrap();
    for id in [&paid.id, &raw.id] {
        change(id, r#"{"agentAccess": "never_share"}"#).unwrap();
    }
    assert_eq!(vault.read_secret_value_by_name("KEY"), Ok(None));
    no_file_holds(place.dir.path(), CANARY_INITIAL);
}

#[test]
fn a_shown_code_and_every_use_stand_in_the_history() {
    let place = Place::new();
    let setup = || crate::authenticator::parse_setup_key("JBSWY3DP").unwrap();
    let mut with_code = login("Shop", Some("shop.example"), "ann");
    login_in(&mut with_code).totp = Some(setup());
    let shop = place.save(with_code).unwrap();
    let codes = place
        .save(item("Codes", None, VaultPayload::TotpOnly(setup())))
        .unwrap();
    let key = place.save(api_key("API", "api.example")).unwrap();
    let now = 1_764_637_200_000;
    let code = crate::authenticator::generate_code(&setup(), now as u64).unwrap();
    for id in [&shop.id, &codes.id] {
        let (shown, until) = place.vault.current_code(id).unwrap();
        assert_eq!((shown.as_str(), until), (&*code, now + 30_000));
    }
    assert_eq!(place.vault.current_code(&key.id), Err(VaultError::Refused));

    for _ in 0..120 {
        place
            .vault
            .resolve_for_origin(&key.id, "https://api.example", &"thr_1".into())
            .unwrap();
    }
    let history = |id, cursor| place.vault.history(id, cursor).unwrap();
    let (first, next) = history(None, None);
    let (rest, end) = history(None, next.as_deref());
    assert_eq!((first.len(), rest.len(), end), (100, 25, None));
    let actions: Vec<_> = rest
        .iter()
        .rev()
        .map(|entry| entry.action.as_str())
        .collect();
    let expected = "created created created code_shown code_shown filled";
    assert_eq!(actions[..6].join(" "), expected);
    assert_eq!(history(Some(&shop.id), None).0.len(), 2);
    assert_eq!(history(None, Some("unknown")), (Vec::new(), None));
    // In quotes: the digits alone can stand in a hash by chance.
    no_file_holds(place.dir.path(), &format!("\"{code}\""));

    // An entry whose value is gone, but not its line in the list, was not used.
    fs::remove_file(sealed_path(place.dir.path(), &key.id)).unwrap();
    let gone = place
        .vault
        .record_use(&key.id, None, "https://api.example", false);
    assert_eq!(gone, Err(VaultError::NotFound));
}

#[tokio::test]
async fn a_locked_vault_gives_nothing_until_the_right_passphrase() {
    const SITE: &str = "https://api.example";
    let dir = tempfile::tempdir().unwrap();
    let phrase = |text: &str| HostSecret::new(text.to_owned());
    let keys = VaultBackend::PassphraseKdf(phrase("correct horse")).into_keys();
    let (path, same) = (dir.path().to_path_buf(), keys.clone());
    let clock = fixed_clock(1_764_637_200_000).0;
    let opener = Arc::new(move || {
        ManagedSecretsVault::open_with_keys(path.clone(), clock.clone(), same.clone())
    });
    // Each command opens the Vault anew.
    let open = || opener().unwrap();
    let got = open().lock();
    assert_eq!(got, Err(VaultError::Unavailable), "no passphrase yet");
    let status = || open().core.lock_status().map(|status| status.locked);
    assert_eq!(status(), None);
    let raw = open().create(secret("KEY", Some("api.example"))).unwrap();
    assert_eq!(status(), Some(false));
    let early = open();
    early.lock().unwrap();
    assert_eq!(status(), Some(true));
    assert!(Place::new().vault.core.lock_status().is_none());
    for vault in [early, open()] {
        assert!(vault.is_locked());
        assert_eq!(vault.list().unwrap().len(), 1);
        let site = vault.resolve_for_origin(&raw.id, SITE, &"thr_1".into());
        let locked = ResolveSecretError::Vault(VaultError::Locked);
        assert_eq!(site.unwrap_err(), locked);
        let auto = serde_json::from_str(r#"{"agentAccess": "auto_use"}"#).unwrap();
        let refused = [
            vault.read_secret_value_by_name("KEY").err(),
            vault.rotate(&raw.id, "new".into()).err(),
            vault.current_code(&raw.id).err(),
            vault.create(secret("NEW", None)).err(),
            vault.revoke(&raw.id).err(),
            vault.update_metadata(&raw.id, auto).err(),
        ];
        assert_eq!(refused, [Some(VaultError::Locked); 6]);
        // A locked Vault says nothing about a page login, and asking uses up none of the ten tries.
        let login = || {
            serde_json::from_str(r#"{"origin":"https://a.example","username":"u","password":"p"}"#)
                .unwrap()
        };
        for _ in 0..11 {
            assert_eq!(vault.check_login(&login()), Ok(VaultLoginState::Locked));
            let saved = vault.save_login(login(), true);
            assert_eq!(saved, Ok(VaultLoginSaved::Locked));
        }
    }
    let items = crate::saved_items::SavedItems::with_vault(opener.clone(), Arc::new(|_| true));
    let kind = goat2_contracts::SecretRequestKind::Secret;
    let offer = items.offer(&"thr_1".into(), &kind, Some(SITE)).await;
    let skip = goat2_contracts::VaultSkipReason::VaultLocked;
    assert_eq!(offer.skip, Some(skip));
    // The MCP sign-ins use the same key and go on.
    let other = VaultCore::new(dir.path(), keys.unwrap());
    assert!(other.open_record(&managed_record(&raw)).unwrap().is_some());

    open().unlock(phrase("correct horse")).unwrap();
    assert!(open().read_secret_value_by_name("KEY").unwrap().is_some());
    open().lock().unwrap();
    open().unlock(phrase("wrong horse")).unwrap();
    let soon = open().unlock(phrase("correct horse"));
    let got = (soon, open().is_locked());
    assert_eq!(got, (Err(VaultError::TryLater), true));
    let last = open();
    fs::write(dir.path().join("vault-state.json"), "{").unwrap();
    let status = last.core.lock_status().map(|status| status.locked);
    assert_eq!(status, Some(true), "also when nobody can read its state");

    let place = Place::new();
    place.vault.create(secret("KEY", None)).unwrap();
    assert_eq!(place.vault.lock(), Err(VaultError::Unavailable));
    assert!(!place.vault.is_locked());
}
