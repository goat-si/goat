use std::sync::Arc;

use goat2_contracts::{AccountClosedReason, ProviderEnvironmentPatch};
use goat2_host_kit::settings::SettingsStore;
use serde_json::json;

use super::*;

const ANTIGRAVITY: CloudAccountRule = CloudAccountRule {
    driver: "antigravity",
    registry_agent: None,
    secret_setting: Some(settings::API_KEY),
};
const DEVIN: CloudAccountRule = CloudAccountRule {
    driver: ACP_REGISTRY,
    registry_agent: Some(AgentKind::Devin),
    secret_setting: None,
};
const CODEX: CloudAccountRule = CloudAccountRule {
    driver: "codex",
    registry_agent: None,
    secret_setting: None,
};

struct Fixture {
    providers: Providers,
    settings: Arc<SettingsStore>,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let settings = Arc::new(SettingsStore::open(dir.path()));
    let providers = Providers::open(dir.path(), BTreeMap::new());
    providers.attach_settings_store(Arc::clone(&settings));
    providers.state.lock().unwrap().instances.clear();
    Fixture {
        providers,
        settings,
        _dir: dir,
    }
}

fn instance(driver: &str, id: &str) -> ProviderInstance {
    ProviderInstance {
        instance_id: id.to_owned(),
        ..ProviderInstance::default_slot(driver)
    }
}

fn devin(id: &str) -> ProviderInstance {
    ProviderInstance {
        acp_agent_id: Some("devin".to_owned()),
        ..instance(ACP_REGISTRY, id)
    }
}

fn local_devin(id: &str) -> ProviderInstance {
    let config = [
        (settings::SOURCE, "local"),
        (settings::COMMAND_PATH, "/usr/local/bin/devin"),
    ];
    ProviderInstance {
        config: config.map(|(k, v)| (k.to_owned(), v.to_owned())).into(),
        ..instance(ACP_REGISTRY, id)
    }
}

impl Fixture {
    fn add(&self, instance: ProviderInstance, auth: serde_json::Value) {
        let probe = serde_json::from_value(json!({
            "installed": true, "status": "ready", "checkedAt": "2026-12-24T00:00:00Z",
            "auth": auth, "models": [],
        }))
        .unwrap();
        let mut state = self.providers.state.lock().unwrap();
        state.probes.insert(instance.instance_id.clone(), probe);
        state.instances.push(instance);
    }
    fn pause(&self, driver: &str, id: &str) {
        self.settings
            .update(|s| {
                s.paused_accounts
                    .insert(driver.to_owned(), vec![id.to_owned()]);
            })
            .unwrap();
    }
}

fn signed_in() -> serde_json::Value {
    json!({"status": "authenticated"})
}

/// The default Google sign-in is not a credential for the Gemini API. The account with a key is chosen although the
/// setting that keeps API keys out of the automatic choice is on by default.
#[test]
fn antigravity_starts_only_on_an_account_with_a_key() {
    let f = fixture();
    f.add(instance("antigravity", "antigravity"), signed_in());
    let error = f.providers.select_cloud_account(&ANTIGRAVITY).unwrap_err();
    assert_eq!(error.reason, "no_open_account");
    let error = (f.providers.check_cloud_account(&ANTIGRAVITY, "antigravity")).unwrap_err();
    assert_eq!(error.reason, "credential_missing");

    let mut keyed = instance("antigravity", "keyed");
    keyed.secret_config = vec![settings::API_KEY.to_owned()];
    f.add(keyed, json!({"status": "authenticated", "type": "api_key"}));
    assert!(
        f.providers
            .listing_settings()
            .exclude_api_keys_from_auto_switch
    );
    assert_eq!(
        f.providers.select_cloud_account(&ANTIGRAVITY).unwrap(),
        "keyed"
    );
    assert_eq!(
        f.providers.check_cloud_account(&ANTIGRAVITY, "keyed"),
        Ok(())
    );

    let rows = f.providers.cloud_accounts(&ANTIGRAVITY);
    let takes: Vec<_> = rows
        .iter()
        .map(|r| (r.instance_id.as_str(), r.takes_work()))
        .collect();
    assert_eq!(takes, [("antigravity", false), ("keyed", true)]);
}

#[test]
fn a_named_account_must_be_a_usable_one_of_the_provider() {
    let f = fixture();
    f.add(instance("codex", "codex"), signed_in());
    f.add(
        instance("codex", "out"),
        json!({"status": "unauthenticated"}),
    );
    f.add(instance("codex", "paused"), signed_in());
    let mut off = instance("codex", "off");
    off.enabled = false;
    f.add(off, signed_in());
    f.add(instance("grok", "grok"), signed_in());
    f.pause("codex", "paused");
    let reason = |id: &str| {
        f.providers
            .check_cloud_account(&CODEX, id)
            .err()
            .map(|e| e.reason)
    };
    assert_eq!(reason("codex"), None);
    assert_eq!(reason("missing"), Some("account_not_found"));
    assert_eq!(reason("grok"), Some("account_not_found"));
    assert_eq!(reason("off"), Some("provider_unavailable"));
    assert_eq!(reason("out"), Some("provider_unavailable"));
    assert_eq!(reason("paused"), Some("account_paused"));
    let paused = f.providers.cloud_accounts(&CODEX);
    let paused = paused.iter().find(|r| r.instance_id == "paused").unwrap();
    assert_eq!(
        paused.health.closed_reason,
        Some(AccountClosedReason::Paused)
    );
    assert!(!paused.takes_work());

    // Its sessions run on until they are stopped, so acting on them asks for less.
    let session =
        |id: &str| (f.providers.check_cloud_session_account(&CODEX, id)).map_err(|e| e.reason);
    for id in ["codex", "paused", "off", "out"] {
        assert_eq!(session(id), Ok(()), "{id}");
        assert!(f.providers.cloud_target(id).is_ok(), "{id}");
    }
    for id in ["missing", "grok"] {
        assert_eq!(session(id), Err("account_not_found"), "{id}");
    }
}

#[test]
fn local_and_registry_devin_accounts_are_found_and_other_agents_are_not() {
    let f = fixture();
    let mut other = devin("other");
    other.acp_agent_id = Some("opencode".to_owned());
    f.add(other, signed_in());
    f.add(local_devin("local"), signed_in());
    f.add(devin("registry"), signed_in());
    let rows = f.providers.cloud_accounts(&DEVIN);
    let ids: Vec<_> = rows.iter().map(|r| r.instance_id.as_str()).collect();
    assert_eq!(ids, ["local", "registry"]);
    assert_eq!(f.providers.select_cloud_account(&DEVIN).unwrap(), "local");
}

/// A Devin account's sign-in lives in its data folder, so a person cannot point two accounts at one. OpenCode and the
/// other agents keep the variable, and a value stored earlier can be removed.
#[test]
fn only_devin_accounts_refuse_a_data_home() {
    let set = |instance: &ProviderInstance, value: Option<&str>| {
        let patch = ProviderEnvironmentPatch {
            name: DEVIN_DATA_HOME.to_owned(),
            value: value.map(str::to_owned),
            sensitive: None,
        };
        let stored = BTreeMap::from([(DEVIN_DATA_HOME.to_owned(), "/old".to_owned())]);
        settings::apply_environment(instance, &stored, &[patch])
    };
    for account in [devin("a"), local_devin("b")] {
        let error = set(&account, Some("/tmp/other")).unwrap_err();
        assert!(
            error.contains(DEVIN_DATA_HOME) && !error.contains("/tmp/other"),
            "{error}"
        );
        assert!(set(&account, None).unwrap().is_empty());
    }
    let mut opencode = devin("c");
    opencode.acp_agent_id = Some("opencode".to_owned());
    for other in [instance("opencode", "opencode"), opencode] {
        assert_eq!(
            set(&other, Some("/data")).unwrap()[DEVIN_DATA_HOME],
            "/data"
        );
    }
}

/// The first Devin account keeps the shared place, an added one gets its own, and removing the first moves nothing.
#[test]
fn an_added_devin_account_keeps_its_own_data_folder() {
    let first = devin("first");
    assert!(!needs_own_data_home(&first, &[instance("codex", "codex")]));
    let mut second = local_devin("second");
    second.own_data_home = needs_own_data_home(&second, std::slice::from_ref(&first));
    assert!(second.own_data_home);

    let f = fixture();
    let data_home = |i: &ProviderInstance| {
        let target = f.providers.target_of(i).unwrap();
        let own = target.home.clone().unwrap().join("data");
        let set = target
            .launch
            .and_then(|l| l.env.get(DEVIN_DATA_HOME).cloned());
        (set, own)
    };
    assert_eq!(data_home(&first).0, None);
    let (set, own) = data_home(&second);
    assert_eq!(set.as_deref(), own.to_str());
    assert!(own.is_dir());

    // The mark is stored with the account, so it holds after a restart and without the first account.
    let stored = serde_json::to_string(&second).unwrap();
    let read: ProviderInstance = serde_json::from_str(&stored).unwrap();
    assert_eq!(data_home(&read).0.as_deref(), own.to_str());
}
