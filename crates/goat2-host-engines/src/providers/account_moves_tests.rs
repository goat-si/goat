use goat2_engine_api::AccountSignal;
use goat2_host_kit::settings::SettingsStore;
use serde_json::json;

use super::super::account_health::classify;
use super::*;

struct Fixture {
    providers: Providers,
    settings: Arc<SettingsStore>,
    _dir: tempfile::TempDir,
}

fn probe(auth: serde_json::Value) -> ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "status": "ready", "checkedAt": "2026-12-24T00:00:00Z", "auth": auth,
        "models": [{"slug": "gpt-6-luna", "name": "Luna", "isCustom": false}],
    }))
    .unwrap()
}

/// Codex accounts codex, work and home, each signed in as its own user.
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
    f.providers.state.lock().unwrap().instances.clear();
    for id in ["codex", "work", "home"] {
        f.add(id, "chatgpt", &format!("{id}@example.com"));
    }
    f
}

impl Fixture {
    fn add(&self, id: &str, kind: &str, email: &str) {
        let mut instance = ProviderInstance::default_slot("codex");
        instance.instance_id = id.to_owned();
        self.providers
            .state
            .lock()
            .unwrap()
            .instances
            .push(instance);
        self.check(
            id,
            json!({"status": "authenticated", "type": kind, "email": email}),
        );
    }
    fn check(&self, id: &str, auth: serde_json::Value) {
        let mut state = self.providers.state.lock().unwrap();
        state.probes.insert(id.to_owned(), probe(auth));
    }
    fn set(&self, change: impl FnOnce(&mut HostSettings)) {
        self.settings.update(change).unwrap();
    }
    fn next(&self, at_limit: &[&str]) -> Option<String> {
        let tried = at_limit.iter().map(|id| (*id).to_owned()).collect();
        self.providers
            .failover_account("codex", Some("gpt-6-luna"), &tried)
            .account
    }
    /// The provider reported this usage for the account.
    fn reading(&self, id: &str, mut usage: serde_json::Value) {
        usage["providerInstanceId"] = json!(id);
        usage["checkedAt"] = json!(goat2_engine_api::rfc3339_ms(goat2_engine_api::now_ms()));
        let account = usage["accountId"].as_str().map(str::to_owned);
        let usage = serde_json::from_value(usage).unwrap();
        let mut state = self.providers.state.lock().unwrap();
        state.usage_seq += 1;
        let entry = (state.usage_seq, UsageProducer::new("t".into(), 0), usage);
        state.usage.retain(|(of, _), _| of != id);
        state.usage.insert((id.to_owned(), account), entry);
    }
    fn limit(&self, id: &str) {
        let now = goat2_engine_api::now_ms();
        let signal = AccountSignal::from_error(None, &["usageLimitExceeded"], None, now).unwrap();
        let verdict = classify("codex", None, &signal, now).unwrap();
        let mut state = self.providers.state.lock().unwrap();
        state.health.record("codex", id, verdict, now);
    }
}

#[test]
fn a_limited_thread_goes_to_the_default_then_in_the_persons_order_and_never_back() {
    let f = fixture();
    f.set(|s| {
        s.provider_account_order
            .insert("codex".into(), vec!["home".into(), "work".into()]);
    });
    assert_eq!(f.next(&[]).as_deref(), Some("home"));
    f.set(|s| {
        s.driver_default_accounts
            .insert("codex".into(), "work".into());
    });
    assert_eq!(f.next(&[]).as_deref(), Some("work"), "the default first");
    assert_eq!(f.next(&["work"]).as_deref(), Some("home"));
    assert_eq!(
        f.next(&["work", "home"]),
        None,
        "each account is tried once"
    );
}

#[test]
fn accounts_that_cannot_take_work_are_passed_over() {
    let f = fixture();
    f.set(|s| {
        s.paused_accounts
            .insert("codex".into(), vec!["work".into()]);
    });
    assert_eq!(f.next(&[]).as_deref(), Some("home"));
    f.check("home", json!({"status": "unauthenticated"}));
    assert_eq!(f.next(&[]), None, "paused and signed out");
    f.set(|s| s.paused_accounts.clear());
    assert_eq!(f.next(&[]).as_deref(), Some("work"));
    f.limit("work");
    assert_eq!(f.next(&[]), None, "at its own limit");
}

#[test]
fn a_second_entry_of_the_same_sign_in_is_no_way_out() {
    let f = fixture();
    for id in ["codex", "work", "home"] {
        f.check(
            id,
            json!({"status": "authenticated", "type": "chatgpt", "email": "me@example.com"}),
        );
        f.reading(id, json!({"accountId": "one", "windows": []}));
    }
    assert_eq!(f.next(&[]), None);
    f.reading("home", json!({"accountId": "two", "windows": []}));
    assert_eq!(f.next(&[]).as_deref(), Some("home"));
}

#[test]
fn an_api_key_takes_over_only_when_the_person_lets_it() {
    let f = fixture();
    for id in ["work", "home"] {
        f.check(id, json!({"status": "authenticated", "type": "apikey"}));
    }
    f.set(|s| {
        s.driver_default_accounts
            .insert("codex".into(), "work".into());
    });
    assert_eq!(f.next(&[]), None, "also not as the chosen default");
    f.set(|s| s.exclude_api_keys_from_auto_switch = false);
    assert_eq!(f.next(&[]).as_deref(), Some("work"));
}

#[test]
fn nothing_takes_over_with_switching_off_and_unchecked_accounts_are_named() {
    let f = fixture();
    f.set(|s| s.automatic_account_switching = false);
    assert_eq!(f.next(&[]), None);
    f.set(|s| s.automatic_account_switching = true);
    f.providers.state.lock().unwrap().probes.remove("work");
    let found = f
        .providers
        .failover_account("codex", None, &["home".to_owned()].into());
    assert_eq!(found.account, None);
    assert_eq!(found.unchecked, ["work"]);
}

#[test]
fn an_account_past_its_plan_takes_over_only_with_extra_credits_allowed() {
    let f = fixture();
    f.set(|s| {
        s.paused_accounts
            .insert("codex".into(), vec!["home".into()]);
    });
    let now = goat2_engine_api::now_ms();
    let spent = json!({
        "accountId": "w",
        "windows": [{"id": "primary", "kind": "session", "label": "Session", "usedPercent": 100.0,
            "resetsAt": goat2_engine_api::rfc3339_ms(now + 3_600_000)}],
        "credits": {"hasCredits": true, "unlimited": false, "balance": "20"},
    });
    f.reading("work", spent);
    assert_eq!(f.next(&[]), None);
    f.set(|s| s.codex_allow_extra_credits = true);
    assert_eq!(f.next(&[]).as_deref(), Some("work"));
}

#[test]
fn mid_stream_http_400_limit_fails_over_and_reopens_after_fresh_login() {
    let f = fixture();
    f.set(|s| {
        s.automatic_account_switching = true;
        s.provider_account_order
            .insert("codex".into(), vec!["work".into(), "home".into()]);
    });
    let now = goat2_engine_api::now_ms();
    let rfc = goat2_engine_api::rfc3339_ms(now + 3_600_000);
    let sig = AccountSignal::from_error(
        Some(400),
        &[&format!("Usage limit reached; resets at {rfc}")],
        None,
        now,
    )
    .unwrap();
    let v = classify("codex", None, &sig, now).unwrap();
    assert_eq!(v.reason, goat2_contracts::AccountClosedReason::RateLimited);
    f.providers
        .state
        .lock()
        .unwrap()
        .health
        .record("codex", "codex", v, now);
    assert_eq!(f.next(&[]).as_deref(), Some("work"));

    let spend =
        AccountSignal::from_error(Some(429), &["enforced_spend_limit_reached"], None, now).unwrap();
    let sv = classify("codex", None, &spend, now).unwrap();
    assert!(sv.terminal);
    f.providers
        .state
        .lock()
        .unwrap()
        .health
        .record("codex", "work", sv, now);
    assert_eq!(f.next(&[]).as_deref(), Some("home"));

    assert!(
        f.providers
            .state
            .lock()
            .unwrap()
            .health
            .clear_cooldowns_on_login("work")
    );
    assert_eq!(f.next(&[]).as_deref(), Some("work"));
}
