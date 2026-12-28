use std::sync::Arc;

use goat2_contracts::{AccountClosedReason, ProviderEnvironmentPatch};
use goat2_engine_api::{AccountErrorCode as Code, AccountSignal};
use goat2_host_kit::settings::SettingsStore;
use serde_json::json;

use super::super::account_health::classify;
use super::super::account_select::now_ms;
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

/// An Antigravity account with a stored Gemini key, whose program signs in as mode says.
fn keyed(id: &str, mode: &str) -> ProviderInstance {
    ProviderInstance {
        secret_config: vec![settings::API_KEY.to_owned()],
        config: [(settings::AUTH_METHOD.to_owned(), mode.to_owned())].into(),
        ..instance("antigravity", id)
    }
}

impl Fixture {
    fn signal(&self, id: &str, code: Code) {
        let signal = AccountSignal {
            code: Some(code),
            ..AccountSignal::default()
        };
        let now = now_ms();
        let verdict = classify("antigravity", None, &signal, now).unwrap();
        let mut state = self.providers.state.lock().unwrap();
        state.health.record("antigravity", id, verdict, now);
    }
    fn chosen(&self) -> Result<String, &'static str> {
        let chosen = self.providers.select_cloud_account(&ANTIGRAVITY);
        chosen.map_err(|e| e.reason)
    }
    fn named(&self, id: &str) -> Result<(), &'static str> {
        let checked = self.providers.check_cloud_account(&ANTIGRAVITY, id);
        checked.map_err(|e| e.reason)
    }
}

/// The Gemini API takes the key alone, so nothing about the program or its Google sign-in closes the account.
#[test]
fn a_key_works_without_the_google_sign_in_and_the_program() {
    for state in [
        "signed out",
        "no program",
        "failed check",
        "limit",
        "revoked",
    ] {
        let f = fixture();
        let auth = if state == "signed out" {
            json!({"status": "unauthenticated"})
        } else {
            signed_in()
        };
        f.add(keyed("keyed", "oauth-personal"), auth);
        {
            let mut locked = f.providers.state.lock().unwrap();
            let probe = locked.probes.get_mut("keyed").unwrap();
            probe.installed = state != "no program";
            if state == "failed check" {
                probe.status = ServerProviderState::Error;
            }
        }
        match state {
            "limit" => f.signal("keyed", Code::UsageLimit),
            "revoked" => f.signal("keyed", Code::CredentialsRevoked),
            _ => {}
        }
        assert_eq!(f.chosen().as_deref(), Ok("keyed"), "{state}");
        assert_eq!(f.named("keyed"), Ok(()), "{state}");
        let rows = f.providers.cloud_accounts(&ANTIGRAVITY);
        assert!(rows[0].takes_work(), "{state}");
    }
}

/// With gemini-api-key the program runs on the same key: what it learned for good about the key holds here too.
#[test]
fn a_refused_key_closes_its_account_and_a_passing_limit_does_not() {
    let with = |code| {
        let f = fixture();
        f.add(keyed("keyed", "gemini-api-key"), signed_in());
        f.signal("keyed", code);
        (f.chosen(), f.named("keyed"))
    };
    assert_eq!(with(Code::RateLimit), (Ok("keyed".into()), Ok(())));
    let refused = (Err("no_open_account"), Err("account_closed"));
    assert_eq!(with(Code::CredentialsRevoked), refused);
    // As for a thread, a person may still name an account with an unpaid bill.
    let unpaid = (Err("no_open_account"), Ok(()));
    assert_eq!(with(Code::BillingRequired), unpaid);
}

#[test]
fn a_key_account_still_obeys_pause_switch_and_policy() {
    let f = fixture();
    f.add(
        keyed("keyed", "oauth-personal"),
        json!({"status": "unauthenticated"}),
    );
    f.pause("antigravity", "keyed");
    assert_eq!(f.chosen(), Err("no_open_account"));
    assert_eq!(f.named("keyed"), Err("account_paused"));

    // Another reason comes first in the account's health, and the pause still counts.
    let f = fixture();
    f.add(keyed("keyed", "gemini-api-key"), signed_in());
    f.signal("keyed", Code::BillingRequired);
    f.pause("antigravity", "keyed");
    assert_eq!(f.named("keyed"), Err("account_paused"));

    let f = fixture();
    let mut off = keyed("keyed", "oauth-personal");
    off.enabled = false;
    f.add(off, signed_in());
    assert_eq!(f.chosen(), Err("no_open_account"));
    assert_eq!(f.named("keyed"), Err("provider_unavailable"));

    let f = fixture();
    f.add(keyed("keyed", "oauth-personal"), signed_in());
    f.settings
        .update(|s| s.allowed_model_providers = vec!["codex".to_owned()])
        .unwrap();
    assert_eq!(f.chosen(), Err("no_open_account"));
    assert_eq!(f.named("keyed"), Err("provider_unavailable"));
    assert!(f.providers.cloud_accounts(&ANTIGRAVITY).is_empty());
}

/// In agent-platform mode the stored key belongs to Google Cloud and opens nothing at the Gemini API.
#[test]
fn a_google_cloud_key_is_not_a_gemini_key() {
    let f = fixture();
    f.add(keyed("cloud", "agent-platform"), signed_in());
    assert_eq!(f.chosen(), Err("no_open_account"));
    assert_eq!(f.named("cloud"), Err("credential_missing"));
}

/// The person's default and order decide among keys, and the sign-in generation reaches the cache of answers.
#[test]
fn the_default_key_account_goes_first_and_keeps_its_generation() {
    let f = fixture();
    for id in ["a", "b"] {
        f.add(
            keyed(id, "oauth-personal"),
            json!({"status": "authenticated", "email": "me@example.test"}),
        );
    }
    assert_eq!(f.chosen().as_deref(), Ok("a"));
    f.settings
        .update(|s| {
            s.driver_default_accounts
                .insert("antigravity".to_owned(), "b".to_owned());
        })
        .unwrap();
    assert_eq!(f.chosen().as_deref(), Ok("b"));
    (f.providers.state.lock().unwrap().health).bump_generation("b");
    let rows = f.providers.cloud_accounts(&ANTIGRAVITY);
    assert_eq!(rows[1].health.credential_generation, Some(1));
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
const GROK: CloudAccountRule = CloudAccountRule {
    driver: "grok",
    registry_agent: None,
    secret_setting: None,
};
const CLAUDE: CloudAccountRule = CloudAccountRule {
    driver: "claudeAgent",
    registry_agent: None,
    secret_setting: None,
};

impl Fixture {
    fn slots(&self) -> GrokSlotStore {
        GrokSlotStore::under_data_dir(self._dir.path())
    }
    fn grok(&self, id: &str, config: &[(&str, &str)]) {
        let config = config.iter().map(|(k, v)| ((*k).into(), (*v).into()));
        let grok = ProviderInstance {
            config: config.collect(),
            ..instance("grok", id)
        };
        self.add(grok, json!({"status": "authenticated", "type": "api_key"}));
    }
    fn grok_env(&self, id: &str) -> BTreeMap<String, String> {
        let target = self.providers.cloud_target(id).unwrap();
        target.launch.map(|launch| launch.env).unwrap_or_default()
    }
}

/// Guards what already worked for the other drivers: what the app holds after a person signed in to all five providers. Four are
/// open. Antigravity's cloud takes a Gemini key, which a Google sign-in is not.
#[test]
fn accounts_signed_in_to_goat_are_open_to_their_cloud() {
    let f = fixture();
    for id in ["codex", "claudeAgent", "grok", "antigravity"] {
        f.add(instance(id, id), signed_in());
    }
    f.add(devin("acpRegistry_devin"), signed_in());
    for (rule, id) in [
        (CODEX, "codex"),
        (CLAUDE, "claudeAgent"),
        (GROK, "grok"),
        (DEVIN, "acpRegistry_devin"),
    ] {
        let rows = f.providers.cloud_accounts(&rule);
        assert_eq!(rows.len(), 1, "{id}");
        assert!(rows[0].takes_work(), "{id}");
        assert_eq!(f.providers.select_cloud_account(&rule).as_deref(), Ok(id));
        assert_eq!(f.providers.check_cloud_account(&rule, id), Ok(()), "{id}");
    }
    let rows = f.providers.cloud_accounts(&ANTIGRAVITY);
    assert!(!rows[0].has_credential && !rows[0].takes_work());
}

/// Every Grok account runs in its own slot, and nothing of another account or of the terminal's Grok gets into its target.
#[test]
fn a_grok_account_brings_the_sign_in_of_its_own_slot() {
    let f = fixture();
    for id in ["grok", "grok-2"] {
        f.grok(id, &[]);
        assert_eq!(f.grok_env(id).get(GROK_HOME_ENV), None, "{id}");
        let label = Some(id.to_owned());
        (f.slots()
            .save_slot_record(GrokAuthSlot::Unified, id, label, None))
        .unwrap();
    }
    let home = |id: &str| f.grok_env(id).remove(GROK_HOME_ENV).unwrap();
    for id in ["grok", "grok-2"] {
        let own = f.slots().slot_home(GrokAuthSlot::Unified, id);
        assert_eq!(home(id), own.to_string_lossy());
    }
    assert_ne!(home("grok"), home("grok-2"));
    // A thread's target stays as it was: the engine pins the slot itself.
    let grok = f.providers.instance("grok").unwrap();
    assert_eq!(f.providers.target_of(&grok).unwrap().launch, None);
}

/// The check of the program ran in the slot, so its word counts where the sign-in is kept outside the slot's files.
#[test]
fn a_slot_the_program_found_signed_in_counts() {
    let f = fixture();
    let checked = |id: &str, slot: &str, status: &str| {
        let auth = json!({"status": status, "type": "cached_token", "profileId": slot});
        f.add(instance("grok", id), auth);
        std::fs::create_dir_all(f.slots().slot_home(GrokAuthSlot::Unified, id)).unwrap();
        f.grok_env(id).contains_key(GROK_HOME_ENV)
    };
    assert!(checked("a", "unified", "authenticated"));
    assert!(!checked("b", "legacy-sub", "authenticated"));
    assert!(!checked("c", "unified", "unauthenticated"));
}

/// A stored value from an edited file names no slot.
#[test]
fn a_stored_slot_counts_for_nothing() {
    let f = fixture();
    let mut out = instance("grok", "out");
    out.environment = vec![GROK_HOME_ENV.to_owned()];
    f.add(out, json!({"status": "unauthenticated"}));
    let stored = BTreeMap::from([(GROK_HOME_ENV.to_owned(), "/somewhere".to_owned())]);
    (f.providers.state.lock().unwrap().secrets).insert("out".to_owned(), stored);
    assert_eq!(f.grok_env("out").get(GROK_HOME_ENV), None);
}

/// Without a program in its settings an account runs the one its last check ran.
#[test]
fn a_grok_account_runs_the_program_that_was_checked() {
    let f = fixture();
    let own = (settings::BINARY_PATH, "/own/grok");
    for (id, config, expected) in [
        ("grok", &[][..], "/checked/grok"),
        ("own", &[own][..], "/own/grok"),
    ] {
        f.grok(id, config);
        let mut state = f.providers.state.lock().unwrap();
        state.probes.get_mut(id).unwrap().binary_path = Some("/checked/grok".into());
        drop(state);
        (f.slots()
            .save_slot_record(GrokAuthSlot::Unified, id, None, None))
        .unwrap();
        let launch = f.providers.cloud_target(id).unwrap().launch.unwrap();
        assert_eq!(launch.binary.as_deref(), Some(Path::new(expected)), "{id}");
    }
}

#[test]
fn a_grok_account_without_a_grok_build_sign_in_brings_none() {
    let f = fixture();
    // The older subscription signs in to another service.
    f.grok("old", &[(settings::GROK_LEGACY_SUB, "true")]);
    for slot in [GrokAuthSlot::Unified, GrokAuthSlot::LegacySub] {
        (f.slots().save_slot_record(slot, "old", None, None)).unwrap();
    }
    assert_eq!(f.grok_env("old").get(GROK_HOME_ENV), None);
    // Only an xAI key.
    f.grok("key", &[]);
    assert_eq!(f.grok_env("key").get(GROK_HOME_ENV), None);
}

#[cfg(unix)]
#[test]
fn a_slot_that_leads_elsewhere_brings_no_sign_in() {
    let f = fixture();
    f.add(
        instance("grok", "grok"),
        json!({"status": "authenticated", "type": "cached_token", "profileId": "unified"}),
    );
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(
        elsewhere.path().join("auth.json"),
        "{\"a\": {\"key\": \"k\"}}",
    )
    .unwrap();
    std::fs::create_dir_all(f._dir.path().join("auth")).unwrap();
    let slot = f.slots().slot_home(GrokAuthSlot::Unified, "grok");
    std::os::unix::fs::symlink(elsewhere.path(), slot).unwrap();
    assert_eq!(f.grok_env("grok").get(GROK_HOME_ENV), None);
}

fn listed(
    id: &str,
    driver: &str,
    models: serde_json::Value,
) -> goat2_contracts::ServerProviderEntry {
    let mut entry = model_elsewhere_tests::entry(id, driver, None, &[]);
    entry.probe.models = serde_json::from_value(models).unwrap();
    entry
}

fn choices(ids: &[&str]) -> serde_json::Value {
    ids.iter()
        .map(|id| json!({ "id": id, "label": id }))
        .collect()
}

/// Two accounts of one provider can be allowed different models, so each brings its own list.
#[test]
fn every_account_brings_the_models_and_effort_levels_its_own_program_lists() {
    let f = fixture();
    let model = |slug: &str, name: &str, options: serde_json::Value| {
        json!({ "slug": slug, "name": name, "isCustom": false,
            "capabilities": { "optionDescriptors": options } })
    };
    let effort = json!({ "type": "select", "id": "effort", "label": "Reasoning",
        "options": choices(&["low", "max", "ultrathink"]), "promptInjectedValues": ["ultrathink"] });
    let window = json!({ "type": "select", "id": "contextWindow", "label": "Context", "options": choices(&["200k"]) });
    let reasoning = json!({ "type": "select", "id": "reasoningEffort", "label": "Reasoning", "options": choices(&["high", "low"]) });
    let fast = json!({ "type": "boolean", "id": "fastMode", "label": "Fast" });
    f.providers.list.send_replace(Some(vec![
        listed(
            "claude-a",
            "claudeAgent",
            json!([
                model("opus", "Opus", json!([window, effort])),
                model("haiku", "Haiku", json!([fast])),
                model("opus", "Opus again", json!([])),
                { "slug": "own", "name": "own", "isCustom": true, "capabilities": null },
            ]),
        ),
        listed(
            "codex-b",
            "codex",
            json!([model("luna", "Luna", json!([reasoning]))]),
        ),
    ]));
    let shown = |id: &str| -> Vec<(String, String, Vec<String>)> {
        (f.providers.cloud_models(id).into_iter())
            .map(|model| (model.id, model.label.unwrap(), model.efforts))
            .collect()
    };
    let row = |id: &str, label: &str, efforts: &[&str]| {
        let efforts = efforts.iter().map(|effort| (*effort).to_owned()).collect();
        (id.to_owned(), label.to_owned(), efforts)
    };
    // The word that goes into the prompt is no level of the program. The order is the provider's.
    let expected = [
        row("opus", "Opus", &["low", "max"]),
        row("haiku", "Haiku", &[]),
        row("own", "own", &[]),
    ];
    assert_eq!(shown("claude-a"), expected);
    assert_eq!(shown("codex-b"), [row("luna", "Luna", &["high", "low"])]);
    assert_eq!(shown("nobody"), []);
}
