use std::sync::Arc;

use goat2_contracts::{AccountClosedReason as R, AccountHealthStatus as S};
use goat2_host_kit::settings::SettingsStore;
use serde_json::json;

use super::*;

struct Fixture {
    providers: Providers,
    settings: Arc<SettingsStore>,
    dir: tempfile::TempDir,
}

/// Codex accounts codex, work and home, each signed in as its own user.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let settings = Arc::new(SettingsStore::open(dir.path()));
    let providers = Providers::open(dir.path(), BTreeMap::new());
    providers.attach_settings_store(Arc::clone(&settings));
    {
        let mut state = providers.state.lock().unwrap();
        for id in ["codex", "work", "home"] {
            let mut instance = ProviderInstance::default_slot("codex");
            instance.instance_id = id.to_owned();
            state.instances.push(instance);
            state
                .probes
                .insert(id.to_owned(), signed_in(&format!("{id}@example.com")));
        }
    }
    Fixture {
        providers,
        settings,
        dir,
    }
}

fn signed_in(email: &str) -> ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "status": "ready", "checkedAt": "2026-12-22T00:00:00Z",
        "auth": {"status": "authenticated", "type": "chatgpt", "email": email},
        "models": [{"slug": "gpt-6-luna", "name": "Luna", "isCustom": false}],
    }))
    .unwrap()
}

impl Fixture {
    fn limit(&self, id: &str, text: &str) {
        let now = goat2_engine_api::now_ms();
        let signal = AccountSignal::from_error(None, &[text], None, now).unwrap();
        let verdict = classify("codex", None, &signal, now).unwrap();
        self.providers
            .state
            .lock()
            .unwrap()
            .health
            .record("codex", id, verdict, now);
    }
    /// The provider reported id's limits with account.
    fn reading(&self, id: &str, account: &str) {
        let usage = serde_json::from_value(json!({
            "providerInstanceId": id, "accountId": account, "checkedAt": "2026-12-22T00:00:00Z",
            "windows": [],
        }))
        .unwrap();
        let mut state = self.providers.state.lock().unwrap();
        state.usage_seq += 1;
        let entry = (state.usage_seq, UsageProducer::new("t".into(), 0), usage);
        state
            .usage
            .insert((id.to_owned(), Some(account.to_owned())), entry);
    }
    fn choose(&self) -> AccountSelectionDecision {
        let cut = uuid::Uuid::new_v4().to_string();
        let decision =
            self.providers
                .resolve_driver_account(&AccountSelector::driver("codex"), None, &cut);
        self.providers.end_account_walk(&cut);
        decision
    }
    fn chosen(&self) -> Option<String> {
        self.choose().chosen_instance_id
    }
}

#[test]
fn a_session_without_an_account_gets_the_default_then_the_next_open_one() {
    let f = fixture();
    assert_eq!(
        f.chosen().as_deref(),
        Some("codex"),
        "the built-in slot until a person chooses"
    );
    f.settings
        .update(|s| {
            s.automatic_account_switching = true;
            s.driver_default_accounts
                .insert("codex".into(), "work".into());
            s.provider_account_order
                .insert("codex".into(), vec!["home".into()]);
        })
        .unwrap();
    assert_eq!(f.chosen().as_deref(), Some("work"));
    f.limit("work", "usageLimitExceeded");
    let decision = f.choose();
    assert_eq!(decision.chosen_instance_id.as_deref(), Some("home"));
    assert_eq!(decision.skipped, [("work".to_owned(), R::QuotaExhausted)]);
    f.settings
        .update(|s| {
            s.paused_accounts
                .insert("codex".into(), vec!["home".into()]);
        })
        .unwrap();
    assert_eq!(f.chosen().as_deref(), Some("codex"));
    // The host's allowlist and an account that is off are respected.
    f.settings
        .update(|s| s.allowed_model_providers = vec!["work".into()])
        .unwrap();
    assert_eq!(f.chosen(), None);
}

#[test]
fn work_moves_past_an_open_account_without_the_model() {
    let f = fixture();
    f.settings
        .update(|s| {
            s.driver_default_accounts
                .insert("codex".into(), "work".into());
            s.provider_account_order
                .insert("codex".into(), vec!["codex".into(), "home".into()]);
        })
        .unwrap();
    f.limit("work", "usageLimitExceeded");
    {
        let mut state = f.providers.state.lock().unwrap();
        let first = state.probes.get_mut("codex").unwrap();
        first.models[0].slug = "gpt-6-sol".into();
    }
    let selector = AccountSelector::driver("codex");
    let chosen = f
        .providers
        .select_omitted_account(&selector, Some("gpt-6-luna"));
    assert_eq!(chosen.as_deref(), Ok("home"));
}

/// A personal account and a Team workspace of one email are two accounts: neither is a duplicate, and work
/// moves from the used-up one to the other.
#[test]
fn two_codex_workspaces_of_one_email_are_two_accounts() {
    let f = fixture();
    let person = signed_in("me@example.com");
    {
        let mut state = f.providers.state.lock().unwrap();
        state.instances.retain(|i| i.instance_id != "home");
        for id in ["codex", "work"] {
            state.probes.insert(id.into(), person.clone());
        }
    }
    let duplicate = || {
        let state = f.providers.state.lock().unwrap();
        let work = state
            .instances
            .iter()
            .find(|i| i.instance_id == "work")
            .unwrap();
        f.providers
            .health_in(&state, &HostSettings::default(), work, &person.auth, None)
            .duplicate_of_instance_id
    };
    assert_eq!(duplicate(), None, "account ids not known yet");
    f.reading("codex", "personal");
    f.reading("work", "team");
    f.settings
        .update(|s| s.automatic_account_switching = true)
        .unwrap();
    assert_eq!(duplicate(), None);
    f.limit("codex", "usageLimitExceeded");
    assert_eq!(f.chosen().as_deref(), Some("work"));
    // The same workspace twice is one account.
    f.reading("work", "personal");
    assert_eq!(duplicate().unwrap().as_str(), "codex");
    assert_eq!(f.chosen(), None);
}

#[test]
fn a_second_sign_in_of_one_account_is_found_and_shown_on_the_later_entry() {
    let f = fixture();
    f.reading("codex", "acct");
    f.reading("home", "acct");
    let same = signed_in("CODEX@example.com");
    let find = |driver, auth: &ServerProviderAuth, account| {
        f.providers
            .find_duplicate_sibling(driver, "home", auth, account)
    };
    assert_eq!(
        find("codex", &same.auth, Some("acct")).as_deref(),
        Some("codex")
    );
    assert_eq!(find("codex", &same.auth, Some("other")), None);
    assert_eq!(find("codex", &same.auth, None), None);
    let new = signed_in("new@example.com");
    assert_eq!(find("codex", &new.auth, Some("acct")), None);
    assert_eq!(find("claudeAgent", &same.auth, Some("acct")), None);
    let mut state = f.providers.state.lock().unwrap();
    state.probes.insert("home".into(), same);
    let settings = HostSettings::default();
    let shown = |id: &str| {
        let instance = state
            .instances
            .iter()
            .find(|i| i.instance_id == id)
            .unwrap();
        f.providers
            .listed_health(&state, &settings, instance, &state.probes[id].auth)
    };
    let home = shown("home").unwrap();
    assert_eq!(home.duplicate_of_instance_id.unwrap().as_str(), "codex");
    assert_eq!(home.status, S::Open);
    assert_eq!(shown("codex"), None, "a plain open account sends nothing");
}

#[test]
fn a_signed_out_default_gives_its_place_to_the_next_open_account() {
    let f = fixture();
    // An Aside account that is signed out still runs some models: used when no other one is ready.
    for (id, chosen) in [("codex", "work"), ("work", "home"), ("home", "codex")] {
        let text = "This Aside account is signed out.";
        let row = refresh::status_only(ServerProviderState::Warning, text);
        f.providers
            .state
            .lock()
            .unwrap()
            .probes
            .insert(id.into(), row);
        assert_eq!(f.chosen().as_deref(), Some(chosen));
    }
    let f = fixture();
    let default = || {
        f.settings
            .get()
            .driver_default_accounts
            .get("codex")
            .cloned()
    };
    let promote = |id| {
        f.providers
            .promote_next_open_default_after_logout("codex", id)
    };
    assert_eq!(promote("work"), None, "not the default");
    assert_eq!(default(), None);
    f.limit("work", "usageLimitExceeded");
    assert_eq!(
        promote("codex").as_deref(),
        Some("home"),
        "work cannot take work now"
    );
    assert_eq!(default().as_deref(), Some("home"));
    // Nobody left: the choice is cleared instead of pointing at a signed-out account.
    for id in ["codex", "work"] {
        f.providers.state.lock().unwrap().probes.remove(id);
    }
    assert_eq!(promote("home"), None);
    assert_eq!(default(), None);
}

/// The row of an entry with an open sign-in can be of the account before.
#[test]
fn the_default_does_not_move_by_itself_to_an_entry_that_is_signing_in() {
    let f = fixture();
    let default = || {
        f.settings
            .get()
            .driver_default_accounts
            .get("codex")
            .cloned()
    };
    let sign_in = |id: &str, phase| {
        let mut open = super::super::auth::idle_auth(id, Vec::new());
        open.phase = phase;
        let mut state = f.providers.state.lock().unwrap();
        state.auth.insert(id.to_owned(), open);
    };
    sign_in("work", ProviderAuthPhase::Verifying);
    let promote = |id| {
        f.providers
            .promote_next_open_default_after_logout("codex", id)
    };
    assert_eq!(promote("codex").as_deref(), Some("home"));
    assert_eq!(default().as_deref(), Some("home"));
    // Nobody else is left: the choice is cleared, and new work still finds the open account.
    for id in ["codex", "home"] {
        let mut state = f.providers.state.lock().unwrap();
        state.probes.get_mut(id).unwrap().auth.status = ServerProviderAuthStatus::Unauthenticated;
    }
    assert_eq!(promote("home"), None);
    assert_eq!(default(), None);
    assert_eq!(f.chosen().as_deref(), Some("work"));
}

#[test]
fn cooldowns_survive_a_restart_and_an_unreadable_file_is_kept_aside() {
    let f = fixture();
    f.limit("work", "usageLimitExceeded retry after 3h");
    f.providers.save_account_health();
    let path = f.dir.path().join(HEALTH_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("work") && !text.contains('@'), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(load(f.dir.path()).to_file_json(), text_json(&text));
    std::fs::write(&path, "{ broken").unwrap();
    assert_eq!(load(f.dir.path()), CooldownBook::default());
    assert!(!path.exists());
    let kept = std::fs::read_dir(f.dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().contains("unreadable"));
    assert!(kept);
}

#[test]
fn fresh_login_clears_blocked_and_rate_limit_cooldowns_immediately() {
    let f = fixture();
    f.limit("codex", "enforced_spend_limit_reached");
    let before = f.providers.usage_epoch("codex");
    assert!(clear_cooldowns_in(&mut f.providers.locked(), "codex"));
    assert_eq!(f.providers.usage_epoch("codex"), before + 1);
    assert_eq!(f.chosen().as_deref(), Some("codex"));

    f.limit("work", "rateLimitExceeded retry after 2h");
    let mut state = f.providers.locked();
    state.probes.get_mut("work").unwrap().auth.status = ServerProviderAuthStatus::Unauthenticated;
    let inst = state.instances[1].clone();
    let fresh = signed_in("work@example.com").auth;
    note_sign_in(&mut state, &inst, &fresh);
    state.probes.get_mut("work").unwrap().auth = fresh;
    let health = f.providers.health_in(
        &state,
        &HostSettings::default(),
        &inst,
        &state.probes["work"].auth,
        None,
    );
    assert_eq!(health.status, S::Open);
}

fn text_json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

impl CooldownBook {
    fn to_file_json(&self) -> serde_json::Value {
        serde_json::to_value(self.to_file()).unwrap()
    }
}
