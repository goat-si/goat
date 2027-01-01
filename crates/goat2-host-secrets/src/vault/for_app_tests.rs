use goat2_contracts::SecretScope;

use super::super::items::{ApiKeyPayload, VaultItem};
use super::super::*;
use super::AppValueError::*;
use super::*;

const VALUE: &str = "canary-of-one-app";
const SITE: &str = "https://api.example";

fn open(dir: &tempfile::TempDir) -> ManagedSecretsVault {
    let key = VaultBackend::EnvKey(HostSecret::new([5; 32]));
    ManagedSecretsVault::open_with_backend(dir.path(), crate::system_clock(), key).unwrap()
}

fn plain(vault: &ManagedSecretsVault, name: &str, domain: Option<&str>) -> String {
    let entry = CreateManagedSecretInput {
        name: name.into(),
        scope: SecretScope::Global,
        domain: domain.map(Into::into),
        description: None,
        value: VALUE.into(),
    };
    vault.create(entry).unwrap().id
}

/// Which entries an app gets, and for what. The rule, the kind and the sites come from the sealed record.
#[test]
fn an_app_gets_only_what_fits_its_use() {
    use VaultAgentAccessPolicy::{AskEveryTime, AutoUse, NeverShare};
    let dir = tempfile::tempdir().unwrap();
    let vault = open(&dir);
    let bound = plain(&vault, "BOUND", Some("api.example"));
    let plain = plain(&vault, "PLAIN", None);
    let item = |name: &str, access, payload| {
        let item = VaultItem {
            name: name.into(),
            domain: Some("api.example".into()),
            access: Some(access),
            payload,
        };
        (vault.create_item(SecretScope::Global, None, item).unwrap()).id
    };
    let key = |name: &str, access| {
        let key = ApiKeyPayload {
            value: VALUE.into(),
            allowed_hosts: vec!["files.example".into()],
        };
        item(name, access, VaultPayload::ApiKey(key))
    };
    let (auto, ask) = (key("AUTO", AutoUse), key("ASK", AskEveryTime));
    let never = key("NEVER", NeverShare);
    let login = serde_json::json!({"username": "ann", "password": VALUE});
    let login = VaultPayload::Login(serde_json::from_value(login).unwrap());
    let login = item("Shop", AutoUse, login);

    let to = |origin| AppUse::Bearer(Some(origin));
    let (site, other) = (to(SITE), to("https://b.example"));
    let (program, signature) = (AppUse::Program, AppUse::Signature);
    for (entry, usage, refused) in [
        (plain.as_str(), other, Some(NoSite)),
        (&plain, AppUse::Bearer(None), Some(NoSite)),
        (&plain, program, None),
        (&bound, site, None),
        (&bound, AppUse::Bearer(None), None),
        (&bound, other, Some(OtherSite)),
        (&bound, program, Some(OtherSite)),
        (&bound, signature, None),
        ("AUTO", site, None),
        (&auto, to("https://files.example"), None),
        (&auto, other, Some(OtherSite)),
        (&ask, site, Some(NeedsApproval)),
        (&never, site, Some(NeverShared)),
        (&login, site, Some(OtherKind)),
        ("missing", signature, Some(NotFound)),
    ] {
        let resolved = vault.resolve_for_app(entry, usage);
        assert_eq!(resolved.err(), refused, "{entry} {usage:?}");
    }
    // Each use stands in the history with where the value went, and no refused one does.
    let history = vault.history(None, None).unwrap().0;
    let used = (history.iter()).filter(|line| line.action == VaultAuditAction::Filled);
    let used = used.map(|line| (line.item_id.as_deref().unwrap(), line.origin.as_deref()));
    let used: Vec<_> = used.collect();
    let expected = [
        (plain.as_str(), None),
        (&bound, Some(SITE)),
        (&bound, None),
        (&bound, None),
        (&auto, Some(SITE)),
        (&auto, Some("https://files.example")),
    ];
    assert!(used.iter().rev().eq(&expected), "{used:?}");

    // The list says otherwise, as after an edit by hand. The sealed rule and the sealed site count.
    let path = dir.path().join(INDEX_FILENAME);
    let edit = |from: &str, to: &str| {
        let list = fs::read_to_string(&path).unwrap();
        assert!(list.contains(from));
        fs::write(&path, list.replace(from, to)).unwrap();
    };
    edit("never_share", "auto_use");
    assert_eq!(vault.resolve_for_app(&never, site).err(), Some(NeverShared));
    edit("api.example", "b.example");
    let moved = vault.resolve_for_app(&bound, other);
    assert!(matches!(moved, Err(Vault(_))));

    // A use that cannot be written down gives no value.
    let history = dir.path().join(super::super::audit::AUDIT_FILE);
    fs::remove_file(&history).unwrap();
    fs::create_dir(&history).unwrap();
    let unwritten = vault.resolve_for_app(&plain, program);
    assert!(matches!(unwritten, Err(Vault(_))));
}

/// A value that could not be kept out of an answer, or not be sent, is refused in words that do not hold it.
#[test]
fn an_app_gets_no_value_that_does_not_fit() {
    let dir = tempfile::tempdir().unwrap();
    let vault = open(&dir);
    let entry = plain(&vault, "KEY", None);
    let sent = plain(&vault, "SENT", Some("api.example"));
    let named = vault.resolve_for_app("key", AppUse::Program).ok().unwrap();
    assert_eq!((&named.entry, named.value.as_str()), (&entry, VALUE));
    for (entry, value, usage, fits) in [
        (&entry, " spaced-out ", AppUse::Signature, true),
        (&sent, "spaced out", AppUse::Bearer(None), false),
        (&entry, "nul\0inside", AppUse::Program, false),
        (&entry, "seven77", AppUse::Signature, false),
    ] {
        vault.rotate(entry, value.into()).unwrap();
        let resolved = vault.resolve_for_app(entry, usage);
        let text = resolved.as_ref().map(|v| v.value.as_str().to_owned()).ok();
        assert_eq!(text, fits.then(|| value.trim().to_owned()), "{value:?}");
        if let Err(error) = resolved {
            assert_eq!(error.code(), "secret_unusable");
            assert!(!format!("{error} {error:?}").contains(value.trim()));
        }
    }
    vault.revoke(&entry).unwrap();
    assert!(vault.resolve_for_app(&entry, AppUse::Signature).err() == Some(NotFound));
}
