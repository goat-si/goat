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
        provider_sources: None,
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

/// The facts of an engine whose own files are in the returned home folder.
fn keyed_engine(
    driver: &str,
    files: &[(&str, &str)],
    env: &[(&str, &str)],
    stored: Option<bool>,
) -> TransferFacts {
    let home = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = home.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let p = probe(|a| {
        a.uses_gemini_api = Some(true);
        a.uses_stored_gemini_key = stored;
    });
    let read = |name: &str| match name {
        "HOME" => Some(home.path().display().to_string()),
        name => env
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| (*v).to_owned()),
    };
    facts_of(&instance(driver), None, Some(&p), None, read)
}

const PI: &str = ".pi/agent/auth.json";
const OPENCODE: &str = ".local/share/opencode/auth.json";

#[test]
fn a_stored_gemini_key_is_exact_and_rotating_it_changes_both_key_and_identity() {
    let pi = |key: &str| {
        let text = format!(r#"{{"google":{{"type":"api_key","key":"{key}"}}}}"#);
        keyed_engine("pi", &[(PI, &text)], &[], Some(true))
    };
    let opencode = |key: &str| {
        let text = format!(r#"{{"google":{{"type":"api","key":"{key}"}}}}"#);
        keyed_engine("opencode", &[(OPENCODE, &text)], &[], Some(true))
    };
    for facts in [&pi as &dyn Fn(&str) -> TransferFacts, &opencode] {
        let (one, two) = (facts(KEY), facts("AIza-test-key-two"));
        assert!(one.gemini_key == GeminiKey::Exact(KEY.into()));
        assert!(one.gemini_key != two.gemini_key);
        assert!(one.identity.is_some() && one.identity != two.identity);
    }
    // Every key that could be the one in use is covered, so a second one changes the answer.
    let env = [("GEMINI_API_KEY", "AIza-from-env")];
    let only_env = keyed_engine("pi", &[], &env, Some(true));
    assert!(only_env.gemini_key == GeminiKey::Exact("AIza-from-env".into()));
    let text = format!(r#"{{"google":{{"type":"api_key","key":"{KEY}"}}}}"#);
    let both = keyed_engine("pi", &[(PI, &text)], &env, Some(true));
    assert!(
        matches!(&both.gemini_key, GeminiKey::Exact(k) if k.contains(KEY) && k.contains("AIza-from-env"))
    );
}

#[test]
fn a_gemini_key_that_cannot_be_named_is_never_attested() {
    let good = format!(r#"{{"google":{{"type":"api_key","key":"{KEY}"}}}}"#);
    for (files, stored) in [
        // The engine did not say that its stored key is the one in use.
        (vec![(PI, good.as_str())], None),
        (vec![], Some(true)),
        (vec![(PI, "not json")], Some(true)),
        (
            vec![(PI, r#"{"google":{"type":"api_key","key":"!op read x"}}"#)],
            Some(true),
        ),
        (
            vec![(PI, r#"{"google":{"type":"api_key","key":"$WORK_KEY"}}"#)],
            Some(true),
        ),
        (
            vec![(
                PI,
                r#"{"google":{"type":"api_key","key":"k","env":{"A":"b"}}}"#,
            )],
            Some(true),
        ),
        (
            vec![(PI, r#"{"google":{"type":"oauth","access":"a"}}"#)],
            Some(true),
        ),
        (
            vec![
                (PI, good.as_str()),
                (
                    ".pi/agent/models.json",
                    r#"{"providers":{"google":{"apiKey":"other"}}}"#,
                ),
            ],
            Some(true),
        ),
    ] {
        let facts = keyed_engine("pi", &files, &[], stored);
        assert!(facts.gemini_key == GeminiKey::Unreadable, "{files:?}");
    }
    // Only the engines whose key store is known here.
    let omo = keyed_engine(
        "omo",
        &[(PI, &good)],
        &[("GEMINI_API_KEY", KEY)],
        Some(true),
    );
    assert!(omo.gemini_key == GeminiKey::Unreadable);
}

#[test]
fn an_engine_with_its_own_key_store_is_named_by_every_sign_in_in_it() {
    let store = |text: &str| keyed_engine("opencode", &[(OPENCODE, text)], &[], None).identity;
    let one = store(r#"{"openai":{"type":"oauth","refresh":"r","accountId":"acct-1"}}"#);
    assert!(one.is_some());
    // A renewed token is the same account.
    assert_eq!(
        one,
        store(r#"{"openai":{"type":"oauth","refresh":"r2","accountId":"acct-1"}}"#)
    );
    assert_ne!(
        one,
        store(r#"{"openai":{"type":"oauth","refresh":"r","accountId":"acct-2"}}"#)
    );
    assert_ne!(one, store(r#"{"openai":{"type":"api","key":"sk-1"}}"#));
    assert!(store(r#"{"anthropic":{"type":"oauth","refresh":"r"}}"#).is_none());
    assert!(store("{}").is_none());
}

#[test]
fn another_api_key_is_another_identity() {
    let p = probe(|a| a.auth_type = Some("apikey".into()));
    let codex = |key: Option<&str>| {
        let env = |name: &str| {
            (name == "OPENAI_API_KEY")
                .then(|| key.map(str::to_owned))
                .flatten()
        };
        facts_of(&instance("codex"), None, Some(&p), None, env).identity
    };
    assert!(codex(Some("sk-1")).is_some() && codex(Some("sk-1")) != codex(Some("sk-2")));
    assert!(codex(None).is_none(), "nothing names this key");

    let home = tempfile::tempdir().unwrap();
    let from_file = |key: &str| {
        std::fs::write(
            home.path().join("auth.json"),
            format!(r#"{{"OPENAI_API_KEY":"{key}"}}"#),
        )
        .unwrap();
        let mut i = instance("codex");
        i.config.insert(
            settings::HOME_PATH.into(),
            home.path().display().to_string(),
        );
        facts_of(&i, None, Some(&p), None, no_env).identity
    };
    assert!(from_file("sk-1").is_some() && from_file("sk-1") != from_file("sk-2"));
}

#[test]
fn a_pi_key_given_at_launch_is_never_taken_for_the_stored_one() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join(PI);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!(r#"{{"google":{{"type":"api_key","key":"{KEY}"}}}}"#),
    )
    .unwrap();
    let env = |name: &str| (name == "HOME").then(|| home.path().display().to_string());
    let pi = |args: &str, uses: bool| {
        let mut i = instance("pi");
        i.config.insert(settings::LAUNCH_ARGS.into(), args.into());
        let p = probe(|a| {
            a.uses_gemini_api = Some(uses);
            a.uses_stored_gemini_key = uses.then_some(true);
        });
        facts_of(&i, None, Some(&p), None, env)
    };
    assert!(pi("--thinking high", true).gemini_key == GeminiKey::Exact(KEY.into()));
    for args in [
        "--api-key other",
        "--api-key=other",
        "--extension /x.ts",
        "-e /x.ts",
    ] {
        for uses in [true, false] {
            let facts = pi(args, uses);
            assert!(facts.gemini_key == GeminiKey::NotRuledOut, "{args}");
            assert!(facts.identity.is_none(), "{args}");
        }
    }
    // The last check came before the key: a stored key counts at once.
    assert!(pi("", false).gemini_key == GeminiKey::Unreadable);
}

#[test]
fn a_header_in_pis_model_file_can_carry_the_key_and_a_hidden_claude_key_names_nobody() {
    let good = format!(r#"{{"google":{{"type":"api_key","key":"{KEY}"}}}}"#);
    for (models, exact) in [
        (
            r#"{"providers":{"google":{"headers":{"x-goog-api-key":"other"}}}}"#,
            false,
        ),
        (
            r#"{"providers":{"google":{"modelOverrides":{"m":{"headers":{"a":"b"}}}}}}"#,
            false,
        ),
        (
            r#"{"providers":{"google":{"models":[{"id":"m","headers":{"a":"b"}}]}}}"#,
            false,
        ),
        (r#"{"providers":{"google":{"models":[{"id":"m"}]}}}"#, true),
    ] {
        let files = [(PI, good.as_str()), (".pi/agent/models.json", models)];
        let facts = keyed_engine("pi", &files, &[], Some(true));
        assert_eq!(
            facts.gemini_key == GeminiKey::Exact(KEY.into()),
            exact,
            "{models}"
        );
    }

    let p = probe(|a| {
        a.auth_type = Some("claude.ai".into());
        a.email = Some("person@example.com".into());
        a.source = Some(ProviderAuthSource::ByokApiKey);
    });
    let claude = |env: &dyn Fn(&str) -> Option<String>| {
        facts_of(&instance("claudeAgent"), None, Some(&p), None, env).identity
    };
    assert!(claude(&no_env).is_none());
    assert!(claude(&|n| (n == "ANTHROPIC_API_KEY").then(|| "k".to_owned())).is_some());
}
