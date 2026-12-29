//! CodexEngineFactory::probe against goat2-fake-codex: the v1 probe sequence (initialize,
//! account/read, config/read, model/list pages) and its status, auth and model mapping.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::time::Duration;

use goat2_contracts::{
    ProviderOptionDescriptor, ServerProviderAuthStatus, ServerProviderCli, ServerProviderState,
};
use goat2_engine_api::EngineFactory;
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{load, write_temp};

/// initialize + initialized as recorded from codex 0.167.0 (the GOAT client identity), then the
/// config read for the cwd v1 takes the effective endpoint from.
fn handshake(codex_home: Option<&str>) -> Vec<Entry> {
    handshake_with_route(codex_home, json!({}))
}

fn handshake_with_route(codex_home: Option<&str>, route_config: Value) -> Vec<Entry> {
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries[..3].to_vec();
    if let Entry::EmitInbound { frame, .. } = &mut entries[1] {
        // The recording redacts the user agent; this is the shape codex 0.167.0 sends.
        frame["result"]["userAgent"] = json!("goat2/0.167.0 (Mac OS 26.1.0; arm64) vscode/0.0.0");
        if let Some(home) = codex_home {
            frame["result"]["codexHome"] = json!(home);
        }
    }
    entries.push(Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": 90, "method": "config/read", "params": {"cwd": "<cwd>", "includeLayers": false}}),
        wildcards: vec!["/params/cwd".into()],
    });
    entries.push(emit(
        json!({"id": 90, "result": {"config": route_config, "origins": {}}}),
    ));
    entries
}

fn emit(frame: Value) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: None,
    }
}

fn expect(frame: Value) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: Vec::new(),
    }
}

fn factory(entries: Vec<Entry>) -> CodexEngineFactory {
    let mut t = Transcript::new("probe");
    t.entries = entries;
    let path = write_temp(&t);
    CodexEngineFactory::new(CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string())],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
    })
}

/// Start the real deadline only after the fake has received the named request.
async fn probe_after_ready(
    mut f: CodexEngineFactory,
    method: &str,
    budget: Duration,
) -> (goat2_contracts::ProviderProbeResult, Duration) {
    struct ReadyMarker(std::path::PathBuf);
    impl Drop for ReadyMarker {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let marker = ReadyMarker(std::env::temp_dir().join(format!(
        "goat2-probe-ready-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    )));
    f.options
        .env_set
        .push(("GOAT2_FAKE_CODEX_READY_METHOD".into(), method.into()));
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_READY_PATH".into(),
        marker.0.clone().into_os_string(),
    ));
    tokio::time::pause();
    let probe = goat2_engine_codex::probe::probe_with(&f.options, budget);
    tokio::pin!(probe);
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            result = &mut probe => panic!("probe ended before {method}: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        if std::fs::read_to_string(&marker.0).is_ok_and(|s| s == "ready\n") {
            break;
        }
        assert!(
            std::time::Instant::now() < ready_by,
            "fake never received {method}"
        );
    }
    let started = std::time::Instant::now();
    tokio::time::resume();
    let result = probe.await;
    (result, started.elapsed())
}

fn model(slug: &str, default: bool, extra: Value) -> Value {
    let mut m = json!({"id": slug, "model": slug, "displayName": slug, "description": "", "hidden": false,
        "isDefault": default, "defaultReasoningEffort": "medium",
        "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": ""}, {"reasoningEffort": "medium", "description": ""}, {"reasoningEffort": "xhigh", "description": ""}]});
    if let (Some(m), Some(extra)) = (m.as_object_mut(), extra.as_object()) {
        m.extend(extra.clone());
    }
    m
}

fn select<'a>(
    m: &'a goat2_contracts::ServerProviderModel,
    id: &str,
) -> Option<&'a ProviderOptionDescriptor> {
    m.capabilities
        .as_ref()?
        .option_descriptors
        .as_ref()?
        .iter()
        .find(|d| match d {
            ProviderOptionDescriptor::Select { id: i, .. }
            | ProviderOptionDescriptor::Boolean { id: i, .. } => i == id,
        })
}

#[tokio::test]
async fn a_codex_without_a_login_reports_sign_in() {
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert!(p.installed);
    assert_eq!(p.version.as_deref(), Some("0.167.0"));
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(
        p.message.as_deref(),
        Some("Codex CLI is not authenticated. Run `codex login` and try again.")
    );
    assert!(p.models.is_empty());
}

#[tokio::test]
async fn an_api_key_login_lists_every_page_with_configured_defaults() {
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(json!({"id": 3, "result": {"config": {"service_tier": "fast", "openai_base_url": "http://127.0.0.1:8080/v1",
        "features": {"api_key_cyber_access_programs": false}}, "origins": {}}})));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(json!({"id": 4, "result": {"nextCursor": "page-2", "data": [
        model("gpt-6.1-terra", true, json!({"serviceTiers": [{"id": "priority", "name": "Fast", "description": "Faster"}],
            "availableAccessPrograms": {"cyber": ["daybreakBlue"]}}))]}})));
    e.push(expect(
        json!({"id": 5, "method": "model/list", "params": {"cursor": "page-2"}}),
    ));
    e.push(emit(json!({"id": 5, "result": {"nextCursor": null, "data": [model("gpt-6.2-sol", false, json!({}))]}})));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(p.auth.auth_type.as_deref(), Some("apiKey"));
    assert_eq!(p.auth.label.as_deref(), Some("OpenAI API Key"));
    assert_eq!(p.auth.endpoint.as_deref(), Some("http://127.0.0.1:8080"));
    let slugs: Vec<_> = p.models.iter().map(|m| m.slug.as_str()).collect();
    assert_eq!(slugs, ["gpt-6.1-terra", "gpt-6.2-sol"]);
    // Same major generation: preferred sol tier wins over Codex's own terra isDefault.
    assert_eq!(p.models[0].is_default, None);
    assert_eq!(p.models[1].is_default, Some(true));
    assert_eq!(p.models[0].name, "GPT-6.1-Terra");
    let Some(ProviderOptionDescriptor::Select {
        options,
        current_value,
        ..
    }) = select(&p.models[0], "reasoningEffort")
    else {
        panic!()
    };
    assert_eq!(
        options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(),
        ["Low", "Medium", "Extra High"]
    );
    assert_eq!(current_value.as_deref(), Some("medium"));
    // config service_tier "fast" selects the priority tier (v1 applyConfiguredCodexServiceTier).
    let Some(ProviderOptionDescriptor::Select { current_value, .. }) =
        select(&p.models[0], "serviceTier")
    else {
        panic!()
    };
    assert_eq!(current_value.as_deref(), Some("priority"));
    // An API key with the programs turned off offers no cyber access.
    assert!(select(&p.models[0], "cyberAccessProgram").is_none());
}

#[tokio::test]
async fn a_chatgpt_login_lists_again_after_codex_refreshes_its_catalog() {
    let home = std::env::temp_dir().join(format!("goat2-probe-home-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // A catalog written after the probe started (v1 requestCodexChatGptModels).
    std::fs::write(
        home.join("models_cache.json"),
        json!({"fetched_at": "2100-01-01T00:00:00Z"}).to_string(),
    )
    .unwrap();
    let mut e = handshake(Some(home.to_str().unwrap()));
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(json!({"id": 2, "result": {"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}})));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "error": {"code": -32603, "message": "no config"}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "result": {"data": [model("gpt-6-luna", true, json!({}))]}}),
    ));
    e.push(expect(
        json!({"id": 5, "method": "model/list", "params": {}}),
    ));
    e.push(emit(json!({"id": 5, "result": {"data": [model("gpt-6-luna", false, json!({})), model("gpt-6.1-terra", true, json!({}))]}})));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(
        p.auth.label.as_deref(),
        Some("ChatGPT Pro 200 Subscription")
    );
    assert_eq!(p.auth.email.as_deref(), Some("person@example.com"));
    assert_eq!(p.models.len(), 2, "the refreshed catalog");
    assert_eq!(p.models[1].is_default, Some(true));
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn a_missing_binary_reports_could_not_start() {
    let f = CodexEngineFactory::new(CodexEngineOptions {
        program: "/nonexistent/codex".into(),
        ..CodexEngineOptions::default()
    });
    let p = f.probe().await.unwrap();
    assert!(!p.installed);
    assert_eq!(p.cli, Some(ServerProviderCli::Missing));
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.binary_path, None);
    assert!(
        p.message
            .unwrap()
            .starts_with("Could not start Codex CLI (`/nonexistent/codex`).")
    );
}

#[tokio::test]
async fn a_route_away_from_openai_needs_no_openai_login() {
    // v1 CodexProvider.ts:520-525 and CodexProviderAccount.ts:156-170: Codex keeps
    // requiresOpenaiAuth for its built-in provider even when the config sends requests elsewhere.
    let mut e = handshake_with_route(None, json!({"openai_base_url": "http://127.0.0.1:9999/v1"}));
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {"openai_base_url": "http://127.0.0.1:9999/v1"}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "result": {"data": [model("local-model", true, json!({}))]}}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unknown);
    assert_eq!(p.auth.endpoint.as_deref(), Some("http://127.0.0.1:9999"));
    assert_eq!(p.models.len(), 1);
}

#[tokio::test]
async fn a_refused_model_list_is_a_failure_not_a_late_catalog() {
    // v1 propagates request failures (CodexProvider.ts:290-303,864-904); only the deadline makes
    // the catalog absent (warning).
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "error": {"code": -32603, "message": "catalog unavailable"}}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert!(p.installed);
    let message = p.message.unwrap();
    assert!(
        message.starts_with("Codex app-server provider probe failed: model/list"),
        "{message}"
    );
    assert!(message.contains("catalog unavailable"), "{message}");
}

/// An API-key login whose first model/list page is `page`.
fn api_key_catalog(page: Value) -> Vec<Entry> {
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(json!({"id": 4, "result": page})));
    e
}

#[tokio::test]
async fn a_malformed_model_entry_fails_instead_of_a_partial_catalog() {
    // v1 decodes the whole model/list response with its schema; one bad entry fails the probe.
    let page =
        json!({"data": [model("gpt-6.1-terra", true, json!({})), {"displayName": "no slug"}]});
    let p = factory(api_key_catalog(page)).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert!(p.models.is_empty(), "{:?}", p.models);
    let message = p.message.unwrap();
    assert!(message.contains("unreadable model"), "{message}");
}

/// Final review r1: `account/read` is checked whole against the pinned `GetAccountResponse` (v1
/// decodes it with Codex's schema), so a malformed answer fails the probe instead of showing a
/// signed-in or unknown account as Ready.
#[tokio::test]
async fn a_malformed_account_answer_fails_the_probe() {
    let cases = [
        (
            "no requiresOpenaiAuth",
            json!({"account": {"type": "apiKey"}}),
        ),
        (
            "empty account",
            json!({"account": {}, "requiresOpenaiAuth": true}),
        ),
        (
            "unknown account type",
            json!({"account": {"type": "magic"}, "requiresOpenaiAuth": true}),
        ),
        (
            "chatgpt without email",
            json!({"account": {"type": "chatgpt", "planType": "pro"}, "requiresOpenaiAuth": true}),
        ),
        (
            "chatgpt with a numeric plan",
            json!({"account": {"type": "chatgpt", "email": null, "planType": 3}, "requiresOpenaiAuth": true}),
        ),
        (
            "string requiresOpenaiAuth",
            json!({"account": null, "requiresOpenaiAuth": "yes"}),
        ),
        (
            "positional account",
            json!({"account": ["apiKey"], "requiresOpenaiAuth": true}),
        ),
        ("positional answer", json!([null, true])),
    ];
    for (name, answer) in cases {
        let mut e = handshake(None);
        e.push(expect(
            json!({"id": 2, "method": "account/read", "params": {}}),
        ));
        e.push(emit(json!({"id": 2, "result": answer})));
        let p = factory(e).probe().await.unwrap();
        assert_eq!(p.status, ServerProviderState::Error, "{name}");
        assert_ne!(
            p.auth.status,
            ServerProviderAuthStatus::Authenticated,
            "{name}"
        );
        assert!(p.models.is_empty(), "{name}");
        let message = p.message.unwrap();
        assert!(message.contains("unreadable account"), "{name}: {message}");
    }
}

/// Final review r2: the route read is used only when the answer matches the pinned
/// `ConfigReadResponse` (here it lacks `origins`), so an unverified custom route with no login
/// stays "sign in", as in v1; a mistyped config field the probe never reads does not matter.
#[tokio::test]
async fn a_route_from_a_malformed_config_answer_is_not_trusted() {
    let away = json!({"openai_base_url": "http://127.0.0.1:9999/v1"});
    let mut e = handshake_with_route(None, away.clone());
    if let Entry::EmitInbound { frame, .. } = e.last_mut().unwrap() {
        frame["result"].as_object_mut().unwrap().remove("origins");
    }
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);

    // The same route with an unrelated mistyped field is still read: no login needed.
    let mut with_noise = away;
    with_noise["approval_policy"] = json!(42);
    let mut e = handshake_with_route(None, with_noise);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "result": {"data": [model("gpt-6.1-terra", true, json!({}))]}}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.endpoint.as_deref(), Some("http://127.0.0.1:9999"));
}

#[tokio::test]
async fn a_positional_initialize_answer_fails_the_probe() {
    let mut e = handshake(None);
    if let Entry::EmitInbound { frame, .. } = &mut e[1] {
        frame["result"] = json!(["goat2/0.167.0", "/tmp/codex-home", "unix", "macos"]);
    }
    e.truncate(3);
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert!(p.message.unwrap().contains("initialize"));
}

#[tokio::test]
async fn an_initialize_answer_missing_a_required_field_fails_the_probe() {
    let mut e = handshake(None);
    if let Entry::EmitInbound { frame, .. } = &mut e[1] {
        frame["result"]
            .as_object_mut()
            .unwrap()
            .remove("platformOs");
    }
    // The probe stops after initialize; nothing else is expected.
    e.truncate(3);
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert!(p.models.is_empty());
}

#[tokio::test]
async fn a_malformed_cursor_fails_instead_of_ending_the_catalog() {
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))], "nextCursor": 7});
    let p = factory(api_key_catalog(page)).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert!(p.models.is_empty(), "{:?}", p.models);
    let message = p.message.unwrap();
    assert!(message.contains("unreadable nextCursor"), "{message}");
}

/// Review r3: an entry is checked against the whole pinned `Model` definition (v1 decodes the
/// response with Codex's schema), so a malformed nested field fails the catalog instead of
/// quietly dropping an option.
#[tokio::test]
async fn a_malformed_nested_model_field_fails_the_catalog() {
    let without = |key: &str| {
        let mut m = model("gpt-6.1-terra", true, json!({}));
        m.as_object_mut().unwrap().remove(key);
        m
    };
    let with = |extra: Value| model("gpt-6.1-terra", true, extra);
    let cases = [
        ("no displayName", without("displayName")),
        ("no description", without("description")),
        ("no hidden", without("hidden")),
        (
            "no supportedReasoningEfforts",
            without("supportedReasoningEfforts"),
        ),
        ("numeric displayName", with(json!({"displayName": 5}))),
        (
            "empty default effort",
            with(json!({"defaultReasoningEffort": ""})),
        ),
        (
            "effort without description",
            with(json!({"supportedReasoningEfforts": [{"reasoningEffort": "low"}]})),
        ),
        (
            "empty effort",
            with(
                json!({"supportedReasoningEfforts": [{"reasoningEffort": "", "description": ""}]}),
            ),
        ),
        (
            "tier without name",
            with(json!({"serviceTiers": [{"id": "priority", "description": ""}]})),
        ),
        ("null serviceTiers", with(json!({"serviceTiers": null}))),
        (
            "empty cyber program",
            with(json!({"availableAccessPrograms": {"cyber": ["standard", ""]}})),
        ),
        (
            "non-string modality",
            with(json!({"inputModalities": ["text", 123]})),
        ),
        (
            "empty multiAgentVersion",
            with(json!({"multiAgentVersion": ""})),
        ),
        (
            "numeric defaultServiceTier",
            with(json!({"defaultServiceTier": 1})),
        ),
        (
            "upgradeInfo without model",
            with(json!({"upgradeInfo": {}})),
        ),
        // Final review r4: an array never stands in for an object (serde would fill a struct
        // from it by position; the schema and v1's Schema.Struct refuse it).
        (
            "positional effort",
            with(json!({"supportedReasoningEfforts": [["", "medium"]]})),
        ),
        (
            "positional tier",
            with(json!({"serviceTiers": [["", "priority", "Fast"]]})),
        ),
        (
            "positional access programs",
            with(json!({"availableAccessPrograms": [["standard"]]})),
        ),
        ("positional nux", with(json!({"availabilityNux": ["hi"]}))),
        (
            "positional upgradeInfo",
            with(json!({"upgradeInfo": [null, "m", null, null, null]})),
        ),
        (
            "positional model entry",
            json!([
                "gpt-6.1-terra",
                "gpt-6.1-terra",
                "x",
                "",
                false,
                true,
                "medium",
                []
            ]),
        ),
    ];
    for (name, bad) in cases {
        let page = json!({"data": [model("gpt-6.1-ember", false, json!({})), bad]});
        let p = factory(api_key_catalog(page)).probe().await.unwrap();
        assert_eq!(p.status, ServerProviderState::Error, "{name}");
        assert!(p.models.is_empty(), "{name}: {:?}", p.models);
        let message = p.message.unwrap();
        assert!(message.contains("unreadable model"), "{name}: {message}");
    }
    // Unknown fields, forward-compatible extensible enum tokens, and nullable/defaulted ones
    // stay accepted without treating unknown strings as supported capabilities.
    let fine = with(
        json!({"someFutureField": {"x": 1}, "upgrade": null, "availableAccessPrograms": {"cyber": ["standard", "daybreakGreen"]},
        "serviceTiers": [{"id": "priority", "name": "Fast", "description": ""}],
        "inputModalities": ["text", "image", "audio", "video", "pdf", "futureModality"],
        "multiAgentVersion": "futureUnknown"}),
    );
    let p = factory(api_key_catalog(json!({"data": [fine]})))
        .probe()
        .await
        .unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.models.len(), 1);
    let caps = p.models[0].capabilities.as_ref().unwrap();
    assert_eq!(caps.supports_multi_agent, None);
    let modalities = caps.input_modalities.as_ref().unwrap();
    assert_eq!(modalities.video, Some(true));
    assert_eq!(modalities.pdf, Some(true));
    if let Some(ProviderOptionDescriptor::Select { options, .. }) =
        select(&p.models[0], "cyberAccessProgram")
    {
        assert!(!options.iter().any(|o| o.id == "daybreakGreen"));
    }
}

#[cfg(unix)]
fn script(name: &str, body: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("goat2-probe-bin-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("codex");
    test_script::write_script(&path, body);
    path
}

#[cfg(unix)]
#[tokio::test]
async fn a_missing_interpreter_is_not_a_missing_cli() {
    // v1: not found is also what a missing interpreter gives; only a missing command counts.
    let path = script("interp", "#!/nonexistent/interpreter\n");
    let f = CodexEngineFactory::new(CodexEngineOptions {
        program: path.clone(),
        ..CodexEngineOptions::default()
    });
    let p = f.probe().await.unwrap();
    assert!(p.installed, "{:?}", p.message);
    assert_ne!(p.cli, Some(ServerProviderCli::Missing));
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.binary_path.as_deref(), Some(path.to_str().unwrap()));
    assert!(
        p.message
            .unwrap()
            .starts_with("Codex app-server provider probe failed:")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_version_fallback_ends_its_whole_process_group() {
    // app-server fails at once, so the probe asks `codex --version`; that leaves a background
    // child, which must not outlive the probe.
    let pid_file = std::env::temp_dir().join(format!("goat2-probe-pid-{}", std::process::id()));
    let path = script(
        "version",
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then sleep 30 >/dev/null 2>&1 & echo $! > \"$PROBE_PID_FILE\"; echo \"codex-cli 9.9.9\"; exit 0; fi\nexit 1\n",
    );
    let f = CodexEngineFactory::new(CodexEngineOptions {
        program: path,
        env_set: vec![("PROBE_PID_FILE".into(), pid_file.clone().into_os_string())],
        ..CodexEngineOptions::default()
    });
    let p = f.probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.version.as_deref(), Some("9.9.9"));
    assert_eq!(p.cli, Some(ServerProviderCli::Present));
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks that the process exists.
    let alive = unsafe { libc::kill(pid, 0) == 0 };
    assert!(!alive, "the --version child {pid} outlived the probe");
}

#[cfg(unix)]
#[tokio::test]
async fn the_version_fallback_reads_stderr_and_omits_blank_output() {
    let stderr_cli = script(
        "version-stderr",
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"codex-cli 9.8.7\" >&2; exit 0; fi\nexit 1\n",
    );
    let f = CodexEngineFactory::new(CodexEngineOptions {
        program: stderr_cli,
        ..CodexEngineOptions::default()
    });
    let p = f.probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.version.as_deref(), Some("9.8.7"));
    assert_eq!(p.cli, Some(ServerProviderCli::Present));

    let empty_cli = script(
        "version-empty",
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then exit 0; fi\nexit 1\n",
    );
    let f_empty = CodexEngineFactory::new(CodexEngineOptions {
        program: empty_cli,
        ..CodexEngineOptions::default()
    });
    let p_empty = f_empty.probe().await.unwrap();
    assert_eq!(p_empty.status, ServerProviderState::Error);
    assert_eq!(p_empty.version, None);
}

#[tokio::test]
async fn a_stalled_config_read_does_not_cost_the_catalog() {
    // v1 runs config/read and model/list together under the discovery deadline
    // (CodexProvider.ts:535-600): models that answer at once count even when config never does.
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    // No answer to config/read.
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "result": {"data": [model("gpt-6.1-terra", true, json!({}))]}}),
    ));
    let f = factory(e);
    let (p, _) = probe_after_ready(f, "model/list", Duration::from_millis(2_500)).await;
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.models.len(), 1);
}

#[tokio::test]
async fn a_silent_codex_times_out() {
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    let f = factory(e);
    let (p, elapsed) = probe_after_ready(f, "account/read", Duration::from_millis(800)).await;
    assert!(elapsed < Duration::from_secs(5));
    assert!(p.installed);
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(
        p.message.as_deref(),
        Some("Timed out while checking Codex app-server provider status.")
    );
}

/// A fresh empty folder (canonical, so symlink targets compare on macOS).
fn fresh_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("goat2-probe-home-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// The fake codex behind a wrapper that records the CODEX_HOME and arguments it was started with.
#[cfg(unix)]
fn recording_codex(name: &str, record: &std::path::Path) -> std::path::PathBuf {
    script(
        name,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\" > '{}'\nprintf '%s\\n' \"$@\" >> '{}'\nexec '{}' \"$@\"\n",
            record.display(),
            record.display(),
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    )
}

#[cfg(unix)]
#[tokio::test]
async fn broken_path_shim_falls_back_to_working_codex() {
    let dir = fresh_dir("broken-path-shim");
    let broken = dir.join("broken");
    let good = dir.join("good");
    let replacement = dir.join("replacement");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::create_dir_all(&good).unwrap();
    std::fs::create_dir_all(&replacement).unwrap();
    test_script::write_script(
        &broken.join("codex"),
        &format!(
            "#!/bin/sh\necho spawn >> '{}'\necho 'Error: Missing optional dependency @openai/codex-darwin-arm64' >&2\necho 'Node.js v26.12.1' >&2\nexit 1\n",
            dir.join("broken-spawns").display()
        ),
    );
    test_script::write_script(
        &good.join("codex"),
        &format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    test_script::write_script(
        &replacement.join("codex"),
        &format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let mut f = factory(api_key_catalog(
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    f.options.program = "codex".into();
    f.options.env_set.push((
        "PATH".into(),
        std::env::join_paths([&broken, &good, &replacement]).unwrap(),
    ));
    let result = f.probe().await.unwrap();
    assert_eq!(
        result.status,
        ServerProviderState::Ready,
        "{:?}",
        result.message
    );
    assert_eq!(result.binary_path.as_deref(), good.join("codex").to_str());
    let spawns = std::fs::read_to_string(dir.join("broken-spawns")).unwrap();
    let again = f.probe().await.unwrap();
    assert_eq!(
        again.status,
        ServerProviderState::Ready,
        "{:?}",
        again.message
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("broken-spawns")).unwrap(),
        spawns
    );
    let mut other = f.options.clone();
    other
        .env_set
        .push(("CODEX_TEST_INSTANCE".into(), "other".into()));
    let other = CodexEngineFactory::new(other).probe().await.unwrap();
    assert_eq!(other.status, ServerProviderState::Ready);
    assert_eq!(
        std::fs::read_to_string(dir.join("broken-spawns"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    // The preferred binary can break while remaining executable.
    test_script::write_script(&good.join("codex"), "#!/missing/interpreter\n");
    let repaired = f.probe().await.unwrap();
    assert_eq!(repaired.status, ServerProviderState::Ready);
    assert_eq!(
        repaired.binary_path.as_deref(),
        replacement.join("codex").to_str()
    );
    std::fs::remove_file(replacement.join("codex")).unwrap();
    std::fs::remove_file(good.join("codex")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_goat2-fake-codex"), good.join("codex")).unwrap();
    let after_removal = f.probe().await.unwrap();
    assert_eq!(
        after_removal.status,
        ServerProviderState::Ready,
        "{:?}",
        after_removal.message
    );
    assert_eq!(
        after_removal.binary_path.as_deref(),
        good.join("codex").to_str()
    );
    // Repair the first shim while the fallback remains healthy.
    std::fs::remove_file(broken.join("codex")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_goat2-fake-codex"), broken.join("codex"))
        .unwrap();
    let restored = f.probe().await.unwrap();
    assert_eq!(restored.status, ServerProviderState::Ready);
    assert_eq!(
        restored.binary_path.as_deref(),
        broken.join("codex").to_str()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_broken_program_does_not_search_path() {
    let dir = fresh_dir("explicit-broken");
    let broken = dir.join("broken");
    let good = dir.join("good");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::create_dir_all(&good).unwrap();
    test_script::write_script(
        &broken.join("codex"),
        "#!/bin/sh\necho broken >&2\nexit 1\n",
    );
    test_script::write_script(
        &good.join("codex"),
        &format!(
            "#!/bin/sh\necho spawn >> '{}'\nexit 0\n",
            dir.join("unexpected").display()
        ),
    );
    let mut f = factory(api_key_catalog(json!({"data": []})));
    f.options.program = broken.join("codex");
    f.options
        .env_set
        .push(("PATH".into(), good.into_os_string()));
    let result = f.probe().await.unwrap();
    assert_eq!(result.status, ServerProviderState::Error);
    assert!(result.message.unwrap().contains("broken"));
    assert!(!dir.join("unexpected").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn all_broken_path_candidates_are_reported() {
    let dir = fresh_dir("all-broken");
    let first = dir.join("first");
    let second = dir.join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    test_script::write_script(
        &first.join("codex"),
        "#!/bin/sh\necho 'Error: Missing optional dependency @openai/codex-darwin-arm64' >&2\necho 'Node.js v26.12.1' >&2\nexit 1\n",
    );
    test_script::write_script(
        &second.join("codex"),
        "#!/bin/sh\necho broken >&2\nexit 1\n",
    );
    let mut f = factory(api_key_catalog(json!({"data": []})));
    f.options.program = "codex".into();
    f.options.env_set.push((
        "PATH".into(),
        std::env::join_paths([&first, &second]).unwrap(),
    ));
    let result = f.probe().await.unwrap();
    assert_eq!(result.status, ServerProviderState::Error);
    let message = result.message.unwrap();
    assert!(
        message.contains("Missing optional dependency @openai/codex-darwin-arm64"),
        "{message}"
    );
    assert!(!message.contains("Node.js v"), "{message}");
    assert!(
        message.contains("candidate #1") && message.contains("candidate #2"),
        "{message}"
    );
    std::fs::remove_file(second.join("codex")).unwrap();
    let single = f.probe().await.unwrap();
    assert_eq!(single.status, ServerProviderState::Error);
    let message = single.message.unwrap();
    assert!(
        message.contains("Error: Missing optional dependency @openai/codex-darwin-arm64"),
        "{message}"
    );
    assert!(!message.contains("Node.js v"), "{message}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn healthy_first_path_candidate_is_started_only_once() {
    let dir = fresh_dir("healthy-first");
    let first = dir.join("first");
    let second = dir.join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    for (folder, marker) in [(&first, "first-spawns"), (&second, "second-spawns")] {
        test_script::write_script(
            &folder.join("codex"),
            &format!(
                "#!/bin/sh\necho spawn >> '{}'\nexec '{}' \"$@\"\n",
                dir.join(marker).display(),
                env!("CARGO_BIN_EXE_goat2-fake-codex")
            ),
        );
    }
    let mut f = factory(api_key_catalog(
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    f.options.program = "codex".into();
    f.options.env_set.push((
        "PATH".into(),
        std::env::join_paths([&first, &second]).unwrap(),
    ));
    let result = f.probe().await.unwrap();
    assert_eq!(
        result.status,
        ServerProviderState::Ready,
        "{:?}",
        result.message
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("first-spawns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(!dir.join("second-spawns").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

/// v1 CodexHomeLayout: a second instance probes in its own auth overlay over the shared home,
/// with CODEX_HOME set to it and the bundled-marketplace override before its own arguments.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_probe_runs_codex_in_its_own_overlay_home() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::{LaunchSpec, ProviderTarget};
    let root = fresh_dir("overlay");
    let shared = root.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::write(shared.join("auth.json"), "{}").unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    let record = root.join("record");
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))]});
    let f = factory(api_key_catalog(page));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: Some(LaunchSpec {
            binary: Some(recording_codex("overlay", &record)),
            args: vec!["--instance-arg".into()],
            env: Default::default(),
        }),
        home: Some(instance.clone()),
        shared_home: Some(shared.clone()),
        server_url: None,
        server_password: None,
    };
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let lines: Vec<String> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(lines[0], instance.display().to_string(), "CODEX_HOME");
    let marketplace = format!(
        "marketplaces.openai-bundled.source={}",
        serde_json::to_string(
            instance
                .join(".tmp/bundled-marketplaces/openai-bundled")
                .to_str()
                .unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        lines[1..],
        [
            "app-server",
            "-c",
            "thread_unload_delay_secs=0",
            "-c",
            marketplace.as_str(),
            "--instance-arg"
        ]
    );
    assert_eq!(
        std::fs::read_link(instance.join("config.toml")).unwrap(),
        shared.join("config.toml")
    );
    assert!(
        !instance.join("auth.json").exists(),
        "the account file stays private"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// goat-si/goat2-releases#2: on Windows the check of a second account failed before Codex started.
/// It now runs in the account's own home and asks for a sign-in while the first one stays signed in.
#[cfg(windows)]
#[tokio::test]
async fn a_second_account_on_windows_is_checked_and_asks_for_its_own_sign_in() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::ProviderTarget;
    let root = tempfile::tempdir().unwrap();
    let (shared, second) = (root.path().join("shared"), root.path().join("second"));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::write(shared.join("auth.json"), "{\"account\": \"first\"}").unwrap();
    let mut entries = handshake(None);
    entries.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    entries.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    let mut f = factory(entries);
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_EXPECT_HOME".into(),
        second.clone().into_os_string(),
    ));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: None,
        home: Some(second.clone()),
        shared_home: Some(shared.clone()),
        server_url: None,
        server_password: None,
    };
    let checked = f.probe_instance(&target).await.unwrap();
    assert_eq!(
        checked.auth.status,
        ServerProviderAuthStatus::Unauthenticated,
        "{:?}",
        checked.message
    );
    assert!(second.join("sessions").is_dir());
    assert!(!second.join("auth.json").exists());
    assert_eq!(
        std::fs::read_to_string(shared.join("auth.json")).unwrap(),
        "{\"account\": \"first\"}"
    );
}

/// The default instance (no private home) runs exactly as the factory's probe: the driver sets
/// no CODEX_HOME of its own.
#[cfg(unix)]
#[tokio::test]
async fn the_default_instance_probe_keeps_the_shared_home() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::ProviderTarget;
    let root = fresh_dir("default");
    let record = root.join("record");
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))]});
    let mut f = factory(api_key_catalog(page));
    f.options.program = recording_codex("default", &record);
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let first = std::fs::read_to_string(&record).unwrap();
    let inherited = std::env::var("CODEX_HOME").unwrap_or_default();
    assert_eq!(first.lines().next().unwrap_or(""), inherited);
    std::fs::remove_dir_all(&root).unwrap();
}

/// v1: a home that cannot be laid out stops the instance ("Failed to materialize the Codex
/// shadow home."); the message names no path.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_home_that_cannot_be_laid_out_fails_without_naming_it() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::ProviderTarget;
    let root = fresh_dir("conflict");
    let shared = root.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    std::fs::write(instance.join("config.toml"), "mine").unwrap();
    let f = factory(Vec::new());
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: None,
        home: Some(instance.clone()),
        shared_home: Some(shared),
        server_url: None,
        server_password: None,
    };
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    let message = p.message.unwrap();
    assert!(
        message.starts_with("Failed to materialize the Codex shadow home:"),
        "{message}"
    );
    assert!(message.contains("config.toml"), "{message}");
    assert!(!message.contains(root.to_str().unwrap()), "{message}");
    assert_eq!(
        std::fs::read_to_string(instance.join("config.toml")).unwrap(),
        "mine"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// Review r1: an overlay instance is never told to run `codex login` in another home (that would
/// sign in another account), and Codex's error text naming the private home is redacted.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_probe_redacts_its_home_and_asks_to_sign_in_this_instance() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::{LaunchSpec, ProviderTarget};
    let root = fresh_dir("redact");
    std::fs::create_dir_all(root.join("shared")).unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    let target = |record: &std::path::Path, name: &str| ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: Some(LaunchSpec {
            binary: Some(recording_codex(name, record)),
            args: Vec::new(),
            env: Default::default(),
        }),
        home: Some(instance.clone()),
        shared_home: Some(root.join("shared")),
        server_url: None,
        server_password: None,
    };
    // No login: the instance's own sign-in, no path, no `codex login` hint.
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    let p = factory(e)
        .probe_instance(&target(&root.join("r1"), "redact1"))
        .await
        .unwrap();
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(
        p.message.as_deref(),
        Some(
            "Codex CLI is not authenticated for this provider instance. Sign in to this instance and try again."
        )
    );
    // An RPC error naming the private home.
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(json!({"id": 2, "error": {"code": -32603,
        "message": format!("cannot read {}/auth.json", instance.display())}})));
    let p = factory(e)
        .probe_instance(&target(&root.join("r2"), "redact2"))
        .await
        .unwrap();
    let message = p.message.unwrap();
    assert!(message.contains("<instance home>/auth.json"), "{message}");
    assert!(!message.contains(instance.to_str().unwrap()), "{message}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// Review r1: the shared home comes from the factory's settings; an instance's own CODEX_HOME
/// cannot move it (v1 resolves the shared home from settings, CodexHomeLayout.ts:49).
#[cfg(unix)]
#[tokio::test]
async fn an_instance_environment_cannot_move_the_shared_home() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::{LaunchSpec, ProviderTarget};
    let root = fresh_dir("shared-env");
    let shared = root.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::create_dir_all(root.join("elsewhere")).unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    let record = root.join("record");
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))]});
    let mut f = factory(api_key_catalog(page));
    f.options
        .env_set
        .push(("CODEX_HOME".into(), shared.clone().into_os_string()));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: Some(LaunchSpec {
            binary: Some(recording_codex("shared-env", &record)),
            args: Vec::new(),
            env: [(
                "CODEX_HOME".to_string(),
                root.join("elsewhere").display().to_string(),
            )]
            .into(),
        }),
        home: Some(instance.clone()),
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(
        std::fs::read_link(instance.join("config.toml")).unwrap(),
        shared.join("config.toml")
    );
    let first = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        first.lines().next().unwrap(),
        instance.display().to_string()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// Review r2: an executable inside the private home is reported without its path.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_binary_inside_its_home_is_reported_without_the_path() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::{LaunchSpec, ProviderTarget};
    let root = fresh_dir("binary");
    std::fs::create_dir_all(root.join("shared")).unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(instance.join("bin")).unwrap();
    let binary = instance.join("bin/codex");
    test_script::write_script(
        &binary,
        &format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: Some(LaunchSpec {
            binary: Some(binary.clone()),
            args: Vec::new(),
            env: Default::default(),
        }),
        home: Some(instance.clone()),
        shared_home: Some(root.join("shared")),
        server_url: None,
        server_password: None,
    };
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))]});
    let p = factory(api_key_catalog(page))
        .probe_instance(&target)
        .await
        .unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.binary_path.as_deref(), Some("<instance home>/bin/codex"));
    // The layout-failure branch too.
    std::fs::write(root.join("shared/config.toml"), "").unwrap();
    std::fs::write(instance.join("config.toml"), "mine").unwrap();
    let p = factory(Vec::new()).probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.binary_path.as_deref(), Some("<instance home>/bin/codex"));
    std::fs::remove_dir_all(&root).unwrap();
}

/// Review r3: the catalog never shows the private home. Names and option labels are redacted;
/// a model whose id names the home is left out (its id is what a turn sends back), and the
/// probe says so with a warning.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_catalog_never_shows_its_home() {
    use goat2_contracts::ProviderInstanceId;
    use goat2_engine_api::{LaunchSpec, ProviderTarget};
    let root = fresh_dir("catalog");
    std::fs::create_dir_all(root.join("shared")).unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    let home = instance.display().to_string();
    let page = json!({"data": [
        model("gpt-6.1-terra", true, json!({
            "displayName": format!("terra from {home}"),
            "serviceTiers": [{"id": "priority", "name": "Fast", "description": format!("cached in {home}/tiers")}]
        })),
        model(&format!("{home}/models/local"), false, json!({"displayName": "local"})),
    ]});
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: Some(LaunchSpec {
            binary: Some(recording_codex("catalog", &root.join("record"))),
            args: Vec::new(),
            env: Default::default(),
        }),
        home: Some(instance.clone()),
        shared_home: Some(root.join("shared")),
        server_url: None,
        server_password: None,
    };
    let p = factory(api_key_catalog(page))
        .probe_instance(&target)
        .await
        .unwrap();
    let shown = serde_json::to_string(&p).unwrap();
    assert!(!shown.contains(&home), "{shown}");
    assert!(shown.contains("<instance home>/tiers"), "{shown}");
    assert_eq!(p.models.len(), 1);
    assert_eq!(p.models[0].slug, "gpt-6.1-terra");
    assert!(
        p.models[0].name.contains("<instance home>"),
        "{}",
        p.models[0].name
    );
    assert_eq!(p.status, ServerProviderState::Warning);
    assert_eq!(
        p.message.as_deref(),
        Some("1 Codex model(s) named this instance's private home and are not listed.")
    );
    std::fs::remove_dir_all(&root).unwrap();
}

struct FreshCodexHome(std::path::PathBuf);

impl FreshCodexHome {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "goat2-probe-limits-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("models_cache.json"),
            json!({"fetched_at": "2100-01-01T00:00:00Z"}).to_string(),
        )
        .unwrap();
        Self(dir)
    }

    fn as_str(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for FreshCodexHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn default_target(instance_id: &str) -> goat2_engine_api::ProviderTarget {
    goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new(instance_id),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[tokio::test]
async fn workspace_probe_reads_skills_without_a_prompt() {
    struct Markers(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf);
    impl Drop for Markers {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_file(&self.1);
            let _ = std::fs::remove_dir_all(&self.2);
        }
    }
    let suffix = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let scratch = std::path::PathBuf::from(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .unwrap(),
    )
    .join(".cache/goat2/scratch/pc-codex")
    .join(suffix);
    std::fs::create_dir_all(&scratch).unwrap();
    let markers = Markers(
        scratch.join("ready"),
        scratch.join("release"),
        scratch.clone(),
    );
    let private = scratch.join("private");
    let shared = scratch.join("shared");
    let cwd = std::env::current_dir().unwrap().display().to_string();
    let transcript = load("codex-0.167.0/basic.json");
    let mut entries = transcript.entries[..3].to_vec();
    entries.push(expect(
        json!({"id":90,"method":"skills/list","params":{"cwds":[cwd],"forceReload":true}}),
    ));
    entries.push(emit(json!({"id":90,"result":{"data":[
        {"cwd":"/another-worktree","skills":[{"name":"other","path":"/other/SKILL.md","enabled":true}]},
        {"cwd":cwd,"skills":[{"name":"review","path":private.join("skills/review/SKILL.md"),"enabled":true}]}
    ]}})));
    let mut f = factory(entries);
    f.options
        .env_set
        .push(("GOAT2_FAKE_CODEX_READY_METHOD".into(), "skills/list".into()));
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_READY_PATH".into(),
        markers.0.clone().into_os_string(),
    ));
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_RELEASE_PATH".into(),
        markers.1.clone().into_os_string(),
    ));
    #[cfg(unix)]
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_EXPECT_HOME".into(),
        private.clone().into_os_string(),
    ));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut target = default_target("codex");
    #[cfg(unix)]
    {
        target.home = Some(private.clone());
        target.shared_home = Some(shared);
    }
    #[cfg(not(unix))]
    let _ = shared;
    tokio::time::pause();
    let probe = goat2_engine_codex::probe::probe_workspace(&f.options, &target, &cwd);
    tokio::pin!(probe);
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! { result = &mut probe => panic!("workspace probe ended before readiness: {result:?}"), _ = tokio::task::yield_now() => {} }
        if std::fs::read_to_string(&markers.0).is_ok_and(|s| s == "ready\n") {
            break;
        }
        assert!(
            std::time::Instant::now() < ready_by,
            "fake did not receive skills/list"
        );
    }
    std::fs::write(&markers.1, b"continue").unwrap();
    tokio::time::resume();
    let result = probe.await.unwrap();
    assert!(result.slash_commands.is_none());
    let skills = result.skills.unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "review");
    #[cfg(unix)]
    {
        assert_eq!(skills[0].path, "codex://skill/review");
        assert!(
            !serde_json::to_string(&skills)
                .unwrap()
                .contains(&private.to_string_lossy().to_string())
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_probe_fallback_flattens_and_redacts_private_home() {
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = Scratch(
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/pc-codex")
            .join(format!("fallback-{}", std::process::id())),
    );
    std::fs::create_dir_all(&root.0).unwrap();
    let private = root.0.join("private");
    let ready = root.0.join("ready");
    let release = root.0.join("release");
    let cwd = std::env::current_dir().unwrap().display().to_string();
    let mut entries = load("codex-0.167.0/basic.json").entries[..3].to_vec();
    entries.push(expect(
        json!({"id":90,"method":"skills/list","params":{"cwds":[cwd],"forceReload":true}}),
    ));
    entries.push(emit(json!({"id":90,"result":{"data":[
        {"cwd":"/other-a","skills":[{"name":"private","path":private.join("skills/private/SKILL.md"),"enabled":true}]},
        {"cwd":"/other-b","skills":[{"name":"shared","path":"/shared/SKILL.md","enabled":true}]}
    ]}})));
    let mut f = factory(entries);
    for (key, value) in [
        (
            "GOAT2_FAKE_CODEX_READY_METHOD",
            std::ffi::OsString::from("skills/list"),
        ),
        (
            "GOAT2_FAKE_CODEX_READY_PATH",
            ready.clone().into_os_string(),
        ),
        (
            "GOAT2_FAKE_CODEX_RELEASE_PATH",
            release.clone().into_os_string(),
        ),
        (
            "GOAT2_FAKE_CODEX_EXPECT_HOME",
            private.clone().into_os_string(),
        ),
    ] {
        f.options.env_set.push((key.into(), value));
    }
    let mut target = default_target("codex");
    target.home = Some(private.clone());
    target.shared_home = Some(root.0.join("shared"));
    tokio::time::pause();
    let probe = goat2_engine_codex::probe::probe_workspace(&f.options, &target, &cwd);
    tokio::pin!(probe);
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! { result = &mut probe => panic!("workspace probe ended before readiness: {result:?}"), _ = tokio::task::yield_now() => {} }
        if std::fs::read_to_string(&ready).is_ok_and(|s| s == "ready\n") {
            break;
        }
        assert!(
            std::time::Instant::now() < ready_by,
            "fake did not receive skills/list"
        );
    }
    std::fs::write(release, b"continue").unwrap();
    tokio::time::resume();
    let skills = probe.await.unwrap().skills.unwrap();
    assert_eq!(
        skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["private", "shared"]
    );
    assert_eq!(skills[0].path, "codex://skill/private");
    assert_eq!(skills[1].path, "/shared/SKILL.md");
    assert!(
        !serde_json::to_string(&skills)
            .unwrap()
            .contains(&private.to_string_lossy().to_string())
    );
}

#[tokio::test]
async fn workspace_probe_start_failure_is_reported() {
    let options = CodexEngineOptions {
        program: "/definitely-missing-codex".into(),
        ..Default::default()
    };
    let result =
        goat2_engine_codex::probe::probe_workspace(&options, &default_target("codex"), "/").await;
    assert!(result.is_err());
}

/// The fake codex behind a wrapper that tees every outbound JSON-RPC line GOAT sends to `record`.
#[cfg(unix)]
fn stdin_recording_codex(name: &str, record: &std::path::Path) -> std::path::PathBuf {
    script(
        name,
        &format!(
            "#!/bin/sh\ntee '{}' | '{}' \"$@\"\n",
            record.display(),
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    )
}

/// Start the real deadline only after the fake has received the named request.
async fn probe_instance_full_after_ready(
    mut f: CodexEngineFactory,
    target: &goat2_engine_api::ProviderTarget,
    method: &str,
    budget: Duration,
) -> (goat2_engine_api::ProbeOutcome, Duration) {
    struct ReadyMarker(std::path::PathBuf, std::path::PathBuf);
    impl Drop for ReadyMarker {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_file(&self.1);
        }
    }
    let ready = std::env::temp_dir().join(format!(
        "goat2-probe-full-ready-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let marker = ReadyMarker(ready.clone(), ready.with_extension("release"));
    f.options
        .env_set
        .push(("GOAT2_FAKE_CODEX_READY_METHOD".into(), method.into()));
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_READY_PATH".into(),
        marker.0.clone().into_os_string(),
    ));
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_RELEASE_PATH".into(),
        marker.1.clone().into_os_string(),
    ));
    tokio::time::pause();
    let probe = goat2_engine_codex::probe::probe_instance_full_with(&f.options, target, budget);
    tokio::pin!(probe);
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            result = &mut probe => panic!("probe ended before {method}: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        if std::fs::read_to_string(&marker.0).is_ok_and(|s| s == "ready\n") {
            break;
        }
        assert!(
            std::time::Instant::now() < ready_by,
            "fake never received {method}"
        );
    }
    let started = std::time::Instant::now();
    std::fs::write(&marker.1, b"continue").unwrap();
    tokio::time::resume();
    let result = probe.await;
    (result, started.elapsed())
}

fn chatgpt_probe_entries(home: &str, rate_limits_reply: Option<Value>) -> Vec<Entry> {
    let mut e = handshake(Some(home));
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(json!({
        "id": 2,
        "result": {
            "account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"},
            "requiresOpenaiAuth": true
        }
    })));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    // Both requests are in flight concurrently. Hold each response until both requests
    // have arrived, then hold the model response until the rate-limit request arrives.
    // This prevents either branch from overtaking the transcript's expected order.
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 5, "method": "account/rateLimits/read"}),
    ));
    if let Some(reply) = rate_limits_reply {
        e.push(emit(reply));
    }
    e.push(emit(json!({
        "id": 4,
        "result": {"data": [model("gpt-6.1-terra", true, json!({}))]}
    })));
    e.push(expect(
        json!({"id": 6, "method": "model/list", "params": {}}),
    ));
    e.push(emit(json!({
        "id": 6,
        "result": {"data": [model("gpt-6.1-terra", true, json!({}))]}
    })));
    e
}

#[tokio::test]
async fn machine_probe_publishes_skills_list_metadata() {
    let home = FreshCodexHome::new("machine-skills");
    let cwd = std::env::current_dir().unwrap().display().to_string();
    let mut entries = chatgpt_probe_entries(
        home.as_str(),
        Some(
            json!({"id":5,"result":{"rateLimits":{"limitId":"codex","primary":null,"secondary":null}}}),
        ),
    );
    entries.push(expect(
        json!({"id": 70, "method":"skills/list", "params":{"cwds":[cwd],"forceReload":true}}),
    ));
    entries.push(emit(json!({"id":70,"result":{"data":[{"cwd":cwd,"skills":[{"name":"audit","path":"/shared/audit/SKILL.md","enabled":true,"interface":{"displayName":"Audit","shortDescription":"Inspect"}}]}]}})));
    let (outcome, _) = probe_instance_full_after_ready(
        factory(entries),
        &default_target("codex"),
        "skills/list",
        Duration::from_secs(20),
    )
    .await;
    let skills = outcome.probe.skills.unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "audit");
    assert_eq!(skills[0].display_name.as_deref(), Some("Audit"));
    assert_eq!(skills[0].short_description.as_deref(), Some("Inspect"));
}

#[tokio::test]
async fn chatgpt_probe_full_returns_session_and_weekly_rate_limits() {
    use goat2_contracts::{ProviderInstanceId, UsageWindowKind};
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    let home = FreshCodexHome::new("chatgpt-limits");
    let reply = json!({
        "id": 5,
        "result": {
            "accountId": "acct-pro-1",
            "rateLimits": {
                "limitId": "codex",
                "planType": "pro",
                "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300},
                "secondary": {"usedPercent": 15, "resetsAt": 1796558400, "windowDurationMins": 10080}
            }
        }
    });
    let outcome = factory(chatgpt_probe_entries(home.as_str(), Some(reply)))
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    assert_eq!(outcome.probe.models.len(), 1);
    let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
        panic!("expected Snapshot, got {:?}", outcome.usage);
    };
    assert_eq!(snap.provider_instance_id, ProviderInstanceId::new("codex"));
    assert_eq!(snap.account_id.as_deref(), Some("acct-pro-1"));
    assert_eq!(snap.status, None);
    assert!(!snap.checked_at.is_empty());
    assert_eq!(snap.windows.len(), 2);
    assert_eq!(snap.windows[0].kind, UsageWindowKind::Session);
    assert_eq!(snap.windows[0].label, "Session");
    assert_eq!(snap.windows[0].used_percent, 42.0);
    assert_eq!(snap.windows[0].window_duration_mins, Some(300));
    assert_eq!(snap.windows[1].kind, UsageWindowKind::Weekly);
    assert_eq!(snap.windows[1].label, "Weekly");
    assert_eq!(snap.windows[1].used_percent, 15.0);
    assert_eq!(snap.windows[1].window_duration_mins, Some(10080));
}

#[tokio::test]
async fn chatgpt_probe_full_returns_weekly_only_rate_limits() {
    use goat2_contracts::UsageWindowKind;
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    let home = FreshCodexHome::new("chatgpt-weekly-only");
    let reply = json!({
        "id": 5,
        "result": {
            "accountId": "acct-weekly",
            "rateLimits": {
                "limitId": "codex",
                "planType": "plus",
                "primary": null,
                "secondary": {"usedPercent": 28, "resetsAt": 1796558400, "windowDurationMins": 10080}
            }
        }
    });
    let outcome = factory(chatgpt_probe_entries(home.as_str(), Some(reply)))
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
        panic!("expected Snapshot, got {:?}", outcome.usage);
    };
    assert_eq!(snap.account_id.as_deref(), Some("acct-weekly"));
    assert_eq!(snap.status, None);
    assert_eq!(snap.windows.len(), 1);
    assert_eq!(snap.windows[0].kind, UsageWindowKind::Weekly);
    assert_eq!(snap.windows[0].label, "Weekly");
    assert_eq!(snap.windows[0].used_percent, 28.0);
}

#[tokio::test]
async fn chatgpt_probe_full_marks_usage_unavailable_on_rate_limits_error() {
    use goat2_contracts::{ProviderInstanceId, ProviderUsageStatus};
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    let home = FreshCodexHome::new("chatgpt-limits-err");
    let reply = json!({
        "id": 5,
        "error": {"code": -32603, "message": "rate limits unavailable"}
    });
    let outcome = factory(chatgpt_probe_entries(home.as_str(), Some(reply)))
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    assert_eq!(outcome.probe.models.len(), 1);
    let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
        panic!("expected Snapshot, got {:?}", outcome.usage);
    };
    assert_eq!(snap.provider_instance_id, ProviderInstanceId::new("codex"));
    assert_eq!(snap.account_id, None);
    assert!(snap.windows.is_empty());
    assert_eq!(snap.status, Some(ProviderUsageStatus::Unavailable));
    assert_eq!(
        snap.status_detail.as_deref(),
        Some("Codex rate-limits request failed")
    );
    assert_eq!(snap.checked_at, outcome.probe.checked_at);
}

#[tokio::test]
async fn chatgpt_probe_full_marks_usage_unavailable_on_rate_limits_timeout() {
    use goat2_contracts::{ProviderInstanceId, ProviderUsageStatus};
    use goat2_engine_api::ProbeUsageUpdate;

    let home = FreshCodexHome::new("chatgpt-limits-timeout");
    let target = default_target("codex");
    let f = factory(chatgpt_probe_entries(home.as_str(), None));
    let (outcome, elapsed) = probe_instance_full_after_ready(
        f,
        &target,
        "account/rateLimits/read",
        Duration::from_millis(800),
    )
    .await;
    assert!(elapsed < Duration::from_secs(5), "elapsed: {elapsed:?}");
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    assert_eq!(outcome.probe.models.len(), 1);
    let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
        panic!("expected Snapshot, got {:?}", outcome.usage);
    };
    assert_eq!(snap.provider_instance_id, ProviderInstanceId::new("codex"));
    assert_eq!(snap.account_id, None);
    assert!(snap.windows.is_empty());
    assert_eq!(snap.status, Some(ProviderUsageStatus::Unavailable));
    assert_eq!(
        snap.status_detail.as_deref(),
        Some("Codex rate-limits request timed out")
    );
}

#[tokio::test]
async fn api_key_and_unauthenticated_probes_clear_usage_without_reading_rate_limits() {
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    // API-key account: Clear, and no account/rateLimits/read sent.
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))]});
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut f = factory(api_key_catalog(page));
    #[cfg(unix)]
    let api_root = fresh_dir("apikey-no-limits");
    #[cfg(unix)]
    let api_record = api_root.join("stdin.jsonl");
    #[cfg(unix)]
    {
        f.options.program = stdin_recording_codex("apikey-no-limits", &api_record);
    }
    let outcome = f
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    assert_eq!(outcome.usage, ProbeUsageUpdate::Clear);
    #[cfg(unix)]
    {
        let sent = std::fs::read_to_string(&api_record).unwrap();
        assert!(sent.contains("\"account/read\""), "{sent}");
        assert!(
            !sent.contains("account/rateLimits/read"),
            "unexpected rateLimits/read: {sent}"
        );
        std::fs::remove_dir_all(&api_root).unwrap();
    }

    // Unauthenticated account: Clear, and no account/rateLimits/read sent.
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut f = factory(e);
    #[cfg(unix)]
    let unauth_root = fresh_dir("unauth-no-limits");
    #[cfg(unix)]
    let unauth_record = unauth_root.join("stdin.jsonl");
    #[cfg(unix)]
    {
        f.options.program = stdin_recording_codex("unauth-no-limits", &unauth_record);
    }
    let outcome = f
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(outcome.probe.status, ServerProviderState::Error);
    assert_eq!(
        outcome.probe.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(outcome.usage, ProbeUsageUpdate::Clear);
    #[cfg(unix)]
    {
        let sent = std::fs::read_to_string(&unauth_record).unwrap();
        assert!(sent.contains("\"account/read\""), "{sent}");
        assert!(
            !sent.contains("account/rateLimits/read"),
            "unexpected rateLimits/read: {sent}"
        );
        std::fs::remove_dir_all(&unauth_root).unwrap();
    }
}

#[tokio::test]
async fn non_openai_route_probes_leave_usage_unchanged_without_reading_rate_limits() {
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    let cases = [
        (
            "proxy-base-url",
            json!({"openai_base_url": "https://proxy.example/v1"}),
        ),
        ("custom-provider", json!({"model_provider": "ollama"})),
    ];

    for (name, route_config) in cases {
        let home = FreshCodexHome::new(name);
        let mut e = handshake_with_route(Some(home.as_str()), route_config.clone());
        e.push(expect(
            json!({"id": 2, "method": "account/read", "params": {}}),
        ));
        e.push(emit(json!({
            "id": 2,
            "result": {
                "account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"},
                "requiresOpenaiAuth": true
            }
        })));
        e.push(expect(
            json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
        ));
        e.push(emit(
            json!({"id": 3, "result": {"config": route_config, "origins": {}}}),
        ));
        e.push(expect(
            json!({"id": 4, "method": "model/list", "params": {}}),
        ));
        e.push(emit(json!({
            "id": 4,
            "result": {"data": [model("local-model", true, json!({}))]}
        })));
        e.push(expect(
            json!({"id": 5, "method": "model/list", "params": {}}),
        ));
        e.push(emit(json!({
            "id": 5,
            "result": {"data": [model("local-model", true, json!({}))]}
        })));

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut f = factory(e);
        #[cfg(unix)]
        let root = fresh_dir(name);
        #[cfg(unix)]
        let record = root.join("stdin.jsonl");
        #[cfg(unix)]
        {
            f.options.program = stdin_recording_codex(name, &record);
        }
        let outcome = f
            .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
            .await
            .unwrap();
        assert_eq!(
            outcome.probe.status,
            ServerProviderState::Ready,
            "{name}: {:?}",
            outcome.probe.message
        );
        assert_eq!(outcome.usage, ProbeUsageUpdate::Unchanged, "{name}");
        #[cfg(unix)]
        {
            let sent = std::fs::read_to_string(&record).unwrap();
            assert!(sent.contains("\"account/read\""), "{name}: {sent}");
            assert!(
                !sent.contains("account/rateLimits/read"),
                "{name}: unexpected rateLimits/read: {sent}"
            );
            std::fs::remove_dir_all(&root).unwrap();
        }
    }
}

#[tokio::test]
async fn chatgpt_probe_full_prefers_codex_limit_id_and_preserves_main_on_non_codex_only() {
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    // (a) rateLimits has non-codex limitId while rateLimitsByLimitId has "codex":
    //     uses "codex" windows, not "gpt-5".
    let home = FreshCodexHome::new("chatgpt-by-id-codex");
    let reply = json!({
        "id": 5,
        "result": {
            "accountId": "acct-codex",
            "rateLimits": {
                "limitId": "gpt-5",
                "primary": {"usedPercent": 99, "windowDurationMins": 300}
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 18, "windowDurationMins": 300}
                },
                "gpt-5": {
                    "limitId": "gpt-5",
                    "primary": {"usedPercent": 99, "windowDurationMins": 300}
                }
            }
        }
    });
    let outcome = factory(chatgpt_probe_entries(home.as_str(), Some(reply)))
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
        panic!("expected Snapshot, got {:?}", outcome.usage);
    };
    assert_eq!(snap.windows.len(), 1);
    assert_eq!(snap.windows[0].used_percent, 18.0);

    // (b) rateLimits has only non-codex limitId and no "codex" entry:
    //     returns Unchanged so an earlier main allowance is never clobbered.
    let home = FreshCodexHome::new("chatgpt-non-codex-only");
    let reply = json!({
        "id": 5,
        "result": {
            "accountId": "acct-other",
            "rateLimits": {
                "limitId": "codex_other",
                "primary": {"usedPercent": 77, "windowDurationMins": 300}
            },
            "rateLimitsByLimitId": {
                "codex_other": {
                    "limitId": "codex_other",
                    "primary": {"usedPercent": 77, "windowDurationMins": 300}
                }
            }
        }
    });
    let outcome = factory(chatgpt_probe_entries(home.as_str(), Some(reply)))
        .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    assert_eq!(outcome.usage, ProbeUsageUpdate::Unchanged);
}

#[tokio::test]
async fn unreadable_config_or_no_openai_auth_skips_rate_limits_and_leaves_usage_unchanged() {
    use goat2_engine_api::{ProbeOptions, ProbeUsageUpdate};

    for (name, requires_openai_auth, config_reply) in [
        (
            "unreadable-config",
            true,
            json!({"id": 3, "error": {"code": -32000, "message": "config unavailable"}}),
        ),
        (
            "no-openai-auth-required",
            false,
            json!({"id": 3, "result": {"config": {}, "origins": {}}}),
        ),
    ] {
        let home = FreshCodexHome::new(name);
        let mut e = handshake(Some(home.as_str()));
        e.push(expect(
            json!({"id": 2, "method": "account/read", "params": {}}),
        ));
        e.push(emit(json!({
            "id": 2,
            "result": {
                "account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"},
                "requiresOpenaiAuth": requires_openai_auth
            }
        })));
        e.push(expect(
            json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
        ));
        e.push(emit(config_reply));
        e.push(expect(
            json!({"id": 4, "method": "model/list", "params": {}}),
        ));
        e.push(emit(json!({
            "id": 4,
            "result": {"data": [model("gpt-6-astra", true, json!({}))], "nextCursor": null}
        })));
        // A ChatGPT login lists again once Codex refreshed models_cache.json (FreshCodexHome's is
        // fresh; v1 requestCodexChatGptModels), as in the other ChatGPT probes above.
        e.push(expect(
            json!({"id": 5, "method": "model/list", "params": {}}),
        ));
        e.push(emit(json!({
            "id": 5,
            "result": {"data": [model("gpt-6-astra", true, json!({}))], "nextCursor": null}
        })));

        let mut f = factory(e);
        let root = fresh_dir(name);
        let record = root.join("stdin.jsonl");
        #[cfg(unix)]
        {
            f.options.program = stdin_recording_codex(name, &record);
        }
        // No `sh`/`tee` wrapper on Windows: the fake logs every stdin line itself.
        #[cfg(not(unix))]
        f.options.env_set.push((
            "GOAT2_FAKE_CODEX_STDIN_LOG".into(),
            record.clone().into_os_string(),
        ));
        let outcome = f
            .probe_instance_full(&default_target("codex"), &ProbeOptions::default())
            .await
            .unwrap();
        assert_eq!(
            outcome.probe.status,
            ServerProviderState::Ready,
            "{name}: {:?}",
            outcome.probe.message
        );
        assert_eq!(outcome.usage, ProbeUsageUpdate::Unchanged, "{name}");
        #[cfg(unix)]
        {
            let sent = std::fs::read_to_string(&record).unwrap();
            assert!(sent.contains("\"account/read\""), "{name}: {sent}");
            assert!(
                !sent.contains("account/rateLimits/read"),
                "{name}: unexpected rateLimits/read: {sent}"
            );
            std::fs::remove_dir_all(&root).unwrap();
        }
    }
}

/// P1 backlog 2026-12-03 (provider route health): the factory remembers the model endpoint an
/// instance's last probe read when it leaves OpenAI (a local model proxy), so the host can check it
/// is up; an instance on OpenAI's own route has none.
#[tokio::test]
async fn the_probe_names_a_route_away_from_openai_as_the_model_route() {
    let target = goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let mut e = handshake_with_route(None, json!({"openai_base_url": "http://127.0.0.1:9999/v1"}));
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {"openai_base_url": "http://127.0.0.1:9999/v1"}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "result": {"data": [model("local-model", true, json!({}))]}}),
    ));
    let f = factory(e);
    assert_eq!(
        f.model_route(&target),
        None,
        "nothing before the first probe"
    );
    let outcome = f
        .probe_instance_full(&target, &goat2_engine_api::ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    assert_eq!(
        f.model_route(&target).as_deref(),
        Some("http://127.0.0.1:9999/v1")
    );

    let native = factory({
        let mut e = handshake(None);
        e.push(expect(
            json!({"id": 2, "method": "account/read", "params": {}}),
        ));
        e.push(emit(
            json!({"id": 2, "result": {"account": null, "requiresOpenaiAuth": true}}),
        ));
        e
    });
    native
        .probe_instance_full(&target, &goat2_engine_api::ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(
        native.model_route(&target),
        None,
        "OpenAI's own route is not a model route to check"
    );
}

#[tokio::test]
async fn probe_falls_back_to_models_cache_context_limits_and_priority_fast_mode() {
    let dir = fresh_dir("models-cache-limits");
    let cache = dir.join("models_cache.json");
    let max_safe = goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
    std::fs::write(
        &cache,
        json!({
            "fetched_at": "2100-01-01T00:00:00Z",
            "models": [
                {
                    "slug": "gpt-6.2-sol",
                    "context_window": 872_000,
                    "auto_compact_token_limit": 784_800
                },
                {
                    "slug": "compact-only-model",
                    "context_window": null,
                    "auto_compact_token_limit": 244_800
                },
                {
                    "slug": "explicit-wire-model",
                    "context_window": 999_000,
                    "auto_compact_token_limit": 800_000
                },
                {
                    "slug": "zero-and-overflow-model",
                    "context_window": 0,
                    "auto_compact_token_limit": max_safe + 1
                },
                {
                    "slug": "max-safe-model",
                    "context_window": max_safe
                },
                "corrupt-non-object-entry",
                {
                    "slug": "negative-ctx-valid-compact",
                    "context_window": -100,
                    "auto_compact_token_limit": 180_000
                }
            ]
        })
        .to_string(),
    )
    .unwrap();

    // 1. ChatGPT login: model/list omits contextWindow (codex 0.180.0) and pairs priority + fast.
    let catalog = json!([
        model(
            "gpt-6.2-sol",
            true,
            json!({
                "additionalSpeedTiers": ["fast"],
                "serviceTiers": [{"id": "priority", "name": "Fast", "description": "2x speed"}]
            })
        ),
        model("compact-only-model", false, json!({})),
        model(
            "explicit-wire-model",
            false,
            json!({"contextWindow": 512_000})
        ),
        model("zero-and-overflow-model", false, json!({})),
        model("max-safe-model", false, json!({})),
        model("negative-ctx-valid-compact", false, json!({})),
        model("uncached-model", false, json!({}))
    ]);
    let mut e = handshake(Some(dir.to_str().unwrap()));
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(json!({
        "id": 2,
        "result": {"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}
    })));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "error": {"code": -32603, "message": "no config"}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(json!({"id": 4, "result": {"data": catalog.clone()}})));
    e.push(expect(
        json!({"id": 5, "method": "model/list", "params": {}}),
    ));
    e.push(emit(json!({"id": 5, "result": {"data": catalog}})));

    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let caps_of = |slug: &str| {
        p.models
            .iter()
            .find(|m| m.slug == slug)
            .unwrap_or_else(|| panic!("missing model {slug}"))
            .capabilities
            .as_ref()
            .expect("capabilities")
    };
    assert_eq!(caps_of("gpt-6.2-sol").context_window_tokens, Some(872_000));
    assert_eq!(caps_of("gpt-6.2-sol").supports_fast_mode, Some(true));
    assert_eq!(
        caps_of("compact-only-model").context_window_tokens,
        Some(244_800)
    );
    assert_eq!(caps_of("compact-only-model").supports_fast_mode, None);
    assert_eq!(
        caps_of("explicit-wire-model").context_window_tokens,
        Some(512_000),
        "model/list contextWindow takes precedence over models_cache.json"
    );
    assert_eq!(
        caps_of("zero-and-overflow-model").context_window_tokens,
        None
    );
    assert_eq!(
        caps_of("max-safe-model").context_window_tokens,
        Some(max_safe)
    );
    assert_eq!(
        caps_of("negative-ctx-valid-compact").context_window_tokens,
        Some(180_000)
    );
    assert_eq!(caps_of("uncached-model").context_window_tokens, None);

    // 2. API key login also falls back to models_cache.json in codex_home.
    let mut api_e = handshake(Some(dir.to_str().unwrap()));
    api_e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    api_e.push(emit(json!({
        "id": 2,
        "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}
    })));
    api_e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    api_e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    api_e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    api_e.push(emit(
        json!({"id": 4, "result": {"data": [model("gpt-6.2-sol", true, json!({}))]}}),
    ));
    let api_p = factory(api_e).probe().await.unwrap();
    assert_eq!(
        api_p.models[0]
            .capabilities
            .as_ref()
            .unwrap()
            .context_window_tokens,
        Some(872_000)
    );

    // 3. Corrupt models_cache.json falls back gracefully without failing the probe.
    std::fs::write(&cache, "{not-valid-json").unwrap();
    let mut corrupt_e = handshake(Some(dir.to_str().unwrap()));
    corrupt_e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    corrupt_e.push(emit(json!({
        "id": 2,
        "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}
    })));
    corrupt_e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    corrupt_e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    corrupt_e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    corrupt_e.push(emit(
        json!({"id": 4, "result": {"data": [model("gpt-6.2-sol", true, json!({}))]}}),
    ));
    let corrupt_p = factory(corrupt_e).probe().await.unwrap();
    assert_eq!(corrupt_p.status, ServerProviderState::Ready);
    assert_eq!(
        corrupt_p.models[0]
            .capabilities
            .as_ref()
            .unwrap()
            .context_window_tokens,
        None
    );

    let _ = std::fs::remove_dir_all(&dir);
}
