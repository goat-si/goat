use goat2_contracts::{ServerProviderAuth, ServerProviderState};

use super::*;

const KEY: &str = "AIza-test-key-one";

fn instance(driver: &str) -> ProviderInstance {
    ProviderInstance::default_slot(driver)
}

fn probe(edit: impl FnOnce(&mut ServerProviderAuth)) -> ProviderProbeResult {
    let mut auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated);
    edit(&mut auth);
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: None,
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth,
        models: Vec::new(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: String::new(),
        message: None,
    }
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn antigravity(method: Option<&str>, key: Option<&str>) -> TransferFacts {
    let mut i = instance("antigravity");
    if let Some(method) = method {
        i.config
            .insert(settings::AUTH_METHOD.to_owned(), method.to_owned());
    }
    let mut secrets = BTreeMap::new();
    if let Some(key) = key {
        i.secret_config = vec![settings::API_KEY.to_owned()];
        secrets.insert(
            super::super::instances::secret_config_storage_key(settings::API_KEY),
            key.to_owned(),
        );
    }
    facts_of(&i, Some(&secrets), None, None, no_env)
}

#[test]
fn antigravity_reads_its_configured_method_and_exact_key() {
    let personal = antigravity(None, None);
    assert_eq!(personal.auth_kind.as_deref(), Some("oauth-personal"));
    assert!(personal.gemini_key == GeminiKey::None && personal.identity.is_none());

    for method in ["gemini-api-key", "agent-platform"] {
        let keyed = antigravity(Some(method), Some(KEY));
        assert!(keyed.gemini_key == GeminiKey::Exact(KEY.into()), "{method}");
        assert!(keyed.identity != antigravity(Some(method), Some("other")).identity);
    }
    assert!(antigravity(Some("gemini-api-key"), None).gemini_key == GeminiKey::Unreadable);
    assert!(antigravity(Some("agent-platform"), None).gemini_key == GeminiKey::None);
    // A key left over from another method is not in use.
    assert!(antigravity(Some("oauth-business"), Some(KEY)).gemini_key == GeminiKey::None);
}

#[test]
fn a_multi_provider_engine_is_clear_only_with_a_complete_list_and_no_key() {
    for driver in ["opencode", "pi", "omo", "acpRegistry", "brand-new"] {
        let i = instance(driver);
        let key_of = |uses: Option<bool>, env: fn(&str) -> Option<String>| {
            let p = probe(|a| a.uses_gemini_api = uses);
            facts_of(&i, None, Some(&p), None, env).gemini_key
        };
        assert!(key_of(None, no_env) == GeminiKey::NotRuledOut, "{driver}");
        assert!(key_of(Some(false), no_env) == GeminiKey::None, "{driver}");
        assert!(
            key_of(Some(true), no_env) == GeminiKey::Unreadable,
            "{driver}"
        );
        for name in GEMINI_KEY_ENV {
            let i = instance(driver);
            let p = probe(|a| a.uses_gemini_api = Some(false));
            let facts = facts_of(&i, None, Some(&p), None, |n| {
                (n == name).then(|| KEY.to_owned())
            });
            assert!(facts.gemini_key == GeminiKey::Unreadable, "{driver} {name}");
        }
        assert!(facts_of(&i, None, None, None, no_env).gemini_key == GeminiKey::NotRuledOut);
    }
}

#[test]
fn a_single_vendor_engine_ignores_an_inherited_key_but_not_its_own() {
    let env = |_: &str| Some(KEY.to_owned());
    let p = probe(|a| a.auth_type = Some("chatgpt".into()));
    let mut codex = instance("codex");
    assert!(facts_of(&codex, None, Some(&p), None, env).gemini_key == GeminiKey::None);
    codex.environment = vec!["GEMINI_API_KEY".into()];
    let secrets = BTreeMap::from([("GEMINI_API_KEY".to_owned(), KEY.to_owned())]);
    let facts = facts_of(&codex, Some(&secrets), Some(&p), None, no_env);
    assert!(facts.gemini_key == GeminiKey::Unreadable);
}

#[test]
fn a_blank_instance_variable_hides_the_inherited_key() {
    let mut i = instance("pi");
    i.environment = GEMINI_KEY_ENV.iter().map(|n| (*n).to_owned()).collect();
    let secrets = GEMINI_KEY_ENV
        .iter()
        .map(|n| ((*n).to_owned(), String::new()))
        .collect();
    let p = probe(|a| a.uses_gemini_api = Some(false));
    let facts = facts_of(&i, Some(&secrets), Some(&p), None, |_| Some(KEY.to_owned()));
    assert!(facts.gemini_key == GeminiKey::None);
}

#[test]
fn an_account_is_named_only_when_it_is_certain() {
    let codex = instance("codex");
    let p = probe(|a| {
        a.auth_type = Some("chatgpt".into());
        a.email = Some("Person@Example.com".into());
        a.plan_tier = Some("pro".into());
    });
    assert!(
        facts_of(&codex, None, Some(&p), None, no_env)
            .identity
            .is_none()
    );
    let one = facts_of(&codex, None, Some(&p), Some("acct-1"), no_env);
    let two = facts_of(&codex, None, Some(&p), Some("acct-2"), no_env);
    assert!(one.identity.is_some() && one.identity != two.identity);
    assert_eq!(one.plan.as_deref(), Some("pro"));

    let claude = instance("claudeAgent");
    let org = |id: &str| {
        let p = probe(|a| {
            a.auth_type = Some("claude.ai".into());
            a.email = Some("person@example.com".into());
            a.workspace_id = Some(id.into());
        });
        facts_of(&claude, None, Some(&p), None, no_env).identity
    };
    assert!(org("org-1").is_some() && org("org-1") != org("org-2"));

    // Without a signed-in check nothing is known.
    let mut signed_out = p.clone();
    signed_out.auth.status = ServerProviderAuthStatus::Unknown;
    for p in [None, Some(&signed_out)] {
        let facts = facts_of(&codex, None, p, Some("acct-1"), no_env);
        assert!(facts.identity.is_none() && facts.auth_kind.is_none() && facts.plan.is_none());
    }
}

#[test]
fn overrides_and_endpoints_are_reported() {
    let claude = instance("claudeAgent");
    let p = probe(|a| {
        a.auth_type = Some("claude.ai".into());
        a.source = Some(ProviderAuthSource::ByokApiKey);
        a.endpoint = Some("http://127.0.0.1:9".into());
    });
    let facts = facts_of(&claude, None, Some(&p), None, no_env);
    assert!(facts.key_override && facts.custom_endpoint);
    let p = probe(|a| {
        a.auth_type = Some("api_key".into());
        a.source = Some(ProviderAuthSource::ByokApiKey);
    });
    let facts = facts_of(&claude, None, Some(&p), None, no_env);
    assert!(!facts.key_override && !facts.custom_endpoint);
}

#[test]
fn debug_output_never_shows_a_key_or_an_account() {
    let shown = format!("{:?}", antigravity(Some("gemini-api-key"), Some(KEY)));
    assert!(!shown.contains(KEY), "{shown}");
}
