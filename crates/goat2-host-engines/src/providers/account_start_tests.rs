use std::sync::Arc;

use goat2_host_kit::settings::SettingsStore;
use serde_json::json;

use super::*;

struct Fixture {
    providers: Providers,
    settings: Arc<SettingsStore>,
    _dir: tempfile::TempDir,
}

fn probe(auth_type: &str, model: &str) -> ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "status": "ready", "checkedAt": "2026-12-23T00:00:00Z",
        "auth": {"status": "authenticated", "type": auth_type},
        "models": [{"slug": model, "name": model, "isCustom": false}],
    }))
    .unwrap()
}

/// Codex accounts codex, work and home on subscriptions, all offering gpt-6-luna.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let settings = Arc::new(SettingsStore::open(dir.path()));
    let providers = Providers::open(dir.path(), BTreeMap::new());
    providers.attach_settings_store(Arc::clone(&settings));
    let f = Fixture {
        providers,
        settings,
        _dir: dir,
    };
    for id in ["codex", "work", "home"] {
        f.add("codex", id, None, Some(probe("chatgpt", "gpt-6-luna")));
    }
    f
}

impl Fixture {
    fn add(&self, driver: &str, id: &str, agent: Option<&str>, probe: Option<ProviderProbeResult>) {
        let mut instance = ProviderInstance::default_slot(driver);
        instance.instance_id = id.to_owned();
        instance.acp_agent_id = agent.map(str::to_owned);
        let mut state = self.providers.state.lock().unwrap();
        state.instances.push(instance);
        if let Some(probe) = probe {
            state.probes.insert(id.to_owned(), probe);
        }
    }
    fn set_probe(&self, id: &str, probe: ProviderProbeResult) {
        let mut state = self.providers.state.lock().unwrap();
        state.probes.insert(id.to_owned(), probe);
    }
    fn limit(&self, id: &str, text: &str) {
        let now = goat2_engine_api::now_ms();
        let signal = AccountSignal::from_error(Some(429), &[text], None, now).unwrap();
        let verdict = classify("codex", None, &signal, now).unwrap();
        let mut state = self.providers.state.lock().unwrap();
        state.health.record("codex", id, verdict, now);
    }
    fn pause(&self, ids: &[&str]) {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        self.settings
            .update(|s| {
                s.paused_accounts.insert("codex".into(), ids);
            })
            .unwrap();
    }
    fn start(&self, model: &str) -> Result<String, AccountRefusal> {
        self.providers
            .select_omitted_account(&AccountSelector::driver("codex"), Some(model))
    }
    /// The next check of id ends in an error, which names no sign-in.
    fn check_fails(&self, id: &str) {
        let mut failed = probe("chatgpt", "gpt-6-luna");
        failed.status = ServerProviderState::Error;
        failed.auth = unknown_auth();
        self.set_probe(id, failed);
    }
    fn switching(&self, on: bool) {
        self.settings
            .update(|s| s.automatic_account_switching = on)
            .unwrap();
    }
    fn check_again(&self, id: &str) {
        invalidate_probes(&mut self.providers.state.lock().unwrap(), id);
    }
    /// id finished a sign-in, and nobody knows yet of which kind.
    fn signs_in(&self, id: &str) {
        let mut done = auth::idle_auth(id, Vec::new());
        done.phase = ProviderAuthPhase::Succeeded;
        auth::store_auth(&mut self.providers.state.lock().unwrap(), id, done);
    }
}

#[test]
fn a_named_account_is_refused_only_while_it_is_paused() {
    let f = fixture();
    assert_eq!(f.providers.check_named_account("work"), Ok(()));
    f.pause(&["work"]);
    let refused = f.providers.check_named_account("work").unwrap_err();
    assert_eq!(refused.reason, "account_paused");
    assert!(refused.message.contains("work"));
    // Signed out as well: still named as paused, which is what the person can undo here.
    let mut out = probe("chatgpt", "gpt-6-luna");
    out.auth.status = ServerProviderAuthStatus::Unauthenticated;
    f.set_probe("work", out);
    assert_eq!(
        f.providers.check_named_account("work").unwrap_err().reason,
        "account_paused"
    );
    // A paid key may be named although it is never picked.
    f.set_probe("home", probe("apiKey", "gpt-6-luna"));
    assert_eq!(f.providers.check_named_account("home"), Ok(()));
}

#[test]
fn a_named_account_the_provider_closed_is_refused_until_it_signs_in_again() {
    for (text, sentence) in [
        ("refresh_token_invalidated", "Sign in again"),
        ("deactivated_workspace", "closed this account"),
    ] {
        let f = fixture();
        f.limit("work", text);
        let refused = f.providers.check_named_account("work").unwrap_err();
        assert_eq!(refused.reason, "account_closed");
        assert!(refused.message.contains("work"), "{}", refused.message);
        assert!(refused.message.contains(sentence), "{}", refused.message);
        assert_eq!(f.providers.check_named_account("home"), Ok(()));
        f.signs_in("work");
        assert_eq!(f.providers.check_named_account("work"), Ok(()));
    }
    // A limit may be over by now, and a bill is paid without signing in again.
    for text in ["usageLimitExceeded", "apiKeySpendLimitExceeded"] {
        let f = fixture();
        f.limit("work", text);
        assert_eq!(f.providers.check_named_account("work"), Ok(()), "{text}");
    }
}

#[test]
fn an_omitted_account_skips_paused_uninstalled_and_failing_ones() {
    let f = fixture();
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("codex"));
    f.pause(&["codex"]);
    let mut gone = probe("chatgpt", "gpt-6-luna");
    gone.installed = false;
    f.set_probe("work", gone);
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("home"));
    let mut failing = probe("chatgpt", "gpt-6-luna");
    failing.status = ServerProviderState::Error;
    f.set_probe("home", failing);
    let refused = f.start("gpt-6-luna").unwrap_err();
    assert_eq!(refused.reason, "no_open_account");
    assert_eq!(refused.retry_at, None);
}

#[test]
fn an_omitted_account_goes_on_to_one_that_offers_the_model() {
    let f = fixture();
    f.set_probe("home", probe("chatgpt", "gpt-6-sol"));
    assert_eq!(f.start("gpt-6-sol").as_deref(), Ok("home"));
    // Nobody lists it: the default answers, and the start reports the model as it does today.
    assert_eq!(f.start("not-a-model").as_deref(), Ok("codex"));
    assert_eq!(f.start("default").as_deref(), Ok("codex"));
}

#[test]
fn a_paid_key_nobody_chose_is_not_used_while_a_subscription_exists() {
    let f = fixture();
    f.set_probe("codex", probe("apiKey", "gpt-6-luna"));
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    f.pause(&["work", "home"]);
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
    f.settings
        .update(|s| {
            s.driver_default_accounts
                .insert("codex".into(), "codex".into());
        })
        .unwrap();
    assert_eq!(
        f.start("gpt-6-luna").as_deref(),
        Ok("codex"),
        "a person chose the key as the default"
    );
}

#[test]
fn an_unchecked_slot_is_no_subscription_to_prefer_over_the_only_key() {
    let f = fixture();
    f.set_probe("codex", probe("apiKey", "gpt-6-luna"));
    for id in ["work", "home"] {
        f.providers.state.lock().unwrap().probes.remove(id);
    }
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("codex"));
}

#[test]
fn a_provider_with_only_a_paid_key_keeps_working() {
    let f = fixture();
    for id in ["codex", "work", "home"] {
        f.set_probe(id, probe("apiKey", "gpt-6-luna"));
    }
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("codex"));
}

#[test]
fn a_limit_names_when_the_first_account_opens_again() {
    let f = fixture();
    let now = goat2_engine_api::now_ms();
    for id in ["codex", "work", "home"] {
        let signal = AccountSignal::from_error(None, &["usageLimitExceeded"], None, now).unwrap();
        let verdict = classify("codex", None, &signal, now).unwrap();
        let mut state = f.providers.state.lock().unwrap();
        state.health.record("codex", id, verdict, now);
    }
    let refused = f.start("gpt-6-luna").unwrap_err();
    assert_eq!(refused.reason, "no_open_account");
    assert!(refused.retry_at.is_some());
}

#[test]
fn work_leaves_a_used_up_default_only_when_the_person_allows_switching() {
    for (text, reason) in [
        ("usageLimitExceeded", "quota_exhausted"),
        ("retry after 90s", "rate_limited"),
    ] {
        let f = fixture();
        f.settings
            .update(|s| {
                s.driver_default_accounts
                    .insert("codex".into(), "work".into());
                s.provider_account_order
                    .insert("codex".into(), vec!["home".into()]);
            })
            .unwrap();
        f.switching(false);
        f.limit("work", text);
        let refused = f.start("gpt-6-luna").unwrap_err();
        assert_eq!(refused.reason, "no_open_account");
        assert!(refused.message.contains(&format!("work: {reason}")));
        assert!(refused.message.contains("automaticAccountSwitching"));
        assert!(!refused.message.contains("home"), "{}", refused.message);
        assert!(refused.retry_at.is_some());
        f.switching(true);
        assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("home"));
        // Pauses are still respected on the way.
        f.pause(&["home"]);
        assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("codex"));
    }
}

#[test]
fn an_unusable_default_is_passed_over_without_switching_but_not_the_limit_behind_it() {
    let f = fixture();
    let mut out = probe("chatgpt", "gpt-6-luna");
    out.auth.status = ServerProviderAuthStatus::Unauthenticated;
    f.set_probe("codex", out);
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    f.switching(false);
    f.limit("work", "usageLimitExceeded");
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
}

#[test]
fn accounts_not_checked_yet_do_not_stop_a_start() {
    let f = fixture();
    f.providers.state.lock().unwrap().probes.clear();
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("codex"));
    f.pause(&["codex"]);
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
}

#[test]
fn a_used_up_default_whose_check_fails_still_stops_the_start() {
    for text in ["usageLimitExceeded", "retry after 90s"] {
        let f = fixture();
        f.switching(false);
        f.limit("codex", text);
        f.check_fails("codex");
        let refused = f.start("gpt-6-luna").unwrap_err();
        assert_eq!(refused.reason, "no_open_account");
        assert!(refused.retry_at.is_some());
        f.switching(true);
        assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    }
}

#[test]
fn a_paid_key_is_not_used_while_its_check_is_pending_or_late() {
    let f = fixture();
    f.set_probe("work", probe("apiKey", "gpt-6-luna"));
    f.pause(&["codex", "home"]);
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
    f.check_again("work");
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
    f.check_fails("work");
    f.providers
        .state
        .lock()
        .unwrap()
        .probes
        .get_mut("work")
        .unwrap()
        .status = ServerProviderState::Warning;
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
    // Nor while the subscriptions are checked again too.
    f.check_again("codex");
    f.check_again("home");
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
}

#[test]
fn the_built_in_paid_key_is_not_used_while_the_subscription_is_checked_again() {
    let f = fixture();
    f.set_probe("codex", probe("apiKey", "gpt-6-luna"));
    f.check_again("codex");
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    f.check_again("work");
    f.check_again("home");
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
}

#[test]
fn an_account_of_unknown_kind_is_not_used_while_a_subscription_is_signed_in() {
    let f = fixture();
    f.pause(&["codex", "home"]);
    f.providers.state.lock().unwrap().probes.remove("work");
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
    f.settings
        .update(|s| s.exclude_api_keys_from_auto_switch = false)
        .unwrap();
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    f.settings
        .update(|s| s.exclude_api_keys_from_auto_switch = true)
        .unwrap();
    // A subscription that is only checked again stays one. A new sign-in may be a key.
    f.set_probe("work", probe("chatgpt", "gpt-6-luna"));
    f.check_again("work");
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    f.signs_in("work");
    assert_eq!(f.start("gpt-6-luna").unwrap_err().reason, "no_open_account");
    f.set_probe("work", probe("chatgpt", "gpt-6-luna"));
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
}

#[test]
fn a_used_up_default_of_unknown_kind_still_stops_the_start() {
    let f = fixture();
    f.providers.state.lock().unwrap().probes.remove("codex");
    f.switching(false);
    f.limit("codex", "usageLimitExceeded");
    let refused = f.start("gpt-6-luna").unwrap_err();
    assert_eq!(refused.reason, "no_open_account");
    assert!(refused.retry_at.is_some());
}

#[test]
fn an_account_of_unknown_kind_ends_the_search_unless_work_may_switch() {
    let f = fixture();
    f.signs_in("codex");
    f.switching(false);
    let refused = f.start("gpt-6-luna").unwrap_err();
    assert_eq!(refused.reason, "no_open_account");
    assert!(
        refused.message.contains("codex is being checked"),
        "{}",
        refused.message
    );
    f.switching(true);
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("work"));
    // Nowhere else to go: the one being checked is named.
    f.pause(&["work", "home"]);
    let refused = f.start("gpt-6-luna").unwrap_err();
    assert!(
        refused.message.contains("codex is being checked"),
        "{}",
        refused.message
    );
    // Also when it is not the default. Its own limit may have been forgotten with its old sign-in.
    f.pause(&["codex"]);
    f.signs_in("work");
    f.switching(false);
    let refused = f.start("gpt-6-luna").unwrap_err();
    assert!(
        refused.message.contains("work is being checked"),
        "{}",
        refused.message
    );
    f.switching(true);
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("home"));
    // A default the person chose is theirs to use, whatever it bills.
    f.pause(&[]);
    f.settings
        .update(|s| {
            s.driver_default_accounts
                .insert("codex".into(), "codex".into());
        })
        .unwrap();
    assert_eq!(f.start("gpt-6-luna").as_deref(), Ok("codex"));
}

#[test]
fn how_an_account_signs_in_is_known_after_a_restart_and_until_its_settings_change() {
    use crate::providers::account_health::AccountKind;
    let f = fixture();
    f.set_probe("work", probe("apiKey", "gpt-6-luna"));
    f.check_again("work");
    f.check_again("home");
    f.providers.save_account_health();
    let restarted = Providers::open(f._dir.path(), BTreeMap::new());
    let kind = |id: &str| restarted.state.lock().unwrap().health.kind(id);
    let known = |api_key, current| Some(AccountKind { api_key, current });
    assert_eq!(kind("work"), known(true, true));
    assert_eq!(kind("home"), known(false, true));

    let kind = |id: &str| f.providers.state.lock().unwrap().health.kind(id);
    let change = |change: &dyn Fn(&mut ProviderInstance)| {
        let mut state = f.providers.state.lock().unwrap();
        let (version, secrets) = (state.settings_version, state.secrets.clone());
        let mut instances = state.instances.clone();
        change(
            instances
                .iter_mut()
                .find(|i| i.instance_id == "home")
                .unwrap(),
        );
        f.providers
            .apply_settings(&mut state, version, instances, secrets);
    };
    change(&|home| home.display_name = Some("Home".into()));
    for key in ["codeMode", "autoCompactWindow"] {
        change(&|home| {
            home.config.insert(key.into(), "off".into());
        });
        assert_eq!(kind("home"), known(false, true), "{key} says nothing");
    }
    change(&|home| home.environment = vec!["OPENAI_API_KEY".into()]);
    assert_eq!(kind("home"), known(false, false));
    assert_eq!(kind("work"), known(true, true));
}

#[test]
fn a_registry_agent_stays_with_its_own_kind() {
    let f = fixture();
    f.add(
        ACP_REGISTRY,
        "goose_a",
        Some("goose"),
        Some(probe("oauth", "m")),
    );
    f.add(
        ACP_REGISTRY,
        "kilo_a",
        Some("kilo"),
        Some(probe("oauth", "m")),
    );
    f.add(ACP_REGISTRY, "local_a", None, Some(probe("oauth", "m")));
    let selector = f.providers.account_selector_of("kilo_a").unwrap();
    assert_eq!(selector.acp_agent_id.as_deref(), Some("kilo"));
    assert_eq!(
        f.providers
            .select_omitted_account(&selector, Some("m"))
            .as_deref(),
        Ok("kilo_a")
    );
    // An agent started from a local command is a provider of its own: nothing to choose between.
    assert_eq!(f.providers.account_selector_of("local_a"), None);
}
