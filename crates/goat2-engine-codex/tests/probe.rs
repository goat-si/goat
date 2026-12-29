//! CodexEngineFactory::probe against goat2-fake-codex: the v1 probe sequence (initialize,
//! account/read, config/read, model/list pages) and its status, auth and model mapping.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    ProviderInstanceId, ProviderOptionDescriptor, ProviderUsageStatus, ServerProviderAuthStatus,
    ServerProviderCli, ServerProviderModel, ServerProviderState, UsageWindowKind,
};
use goat2_engine_api::{EngineFactory, ProbeOptions, ProbeUsageUpdate, ProviderTarget};
use goat2_engine_codex::transcript::Entry;
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{
    basic_handshake, default_target, emit, expect, expect_wild, fake_options, rpc, rpc_err,
    synthetic,
};

fn handshake(codex_home: Option<&str>) -> Vec<Entry> {
    handshake_with_route(codex_home, json!({}))
}

fn handshake_with_route(codex_home: Option<&str>, route_config: Value) -> Vec<Entry> {
    let mut entries = basic_handshake();
    if let Entry::EmitInbound { frame, .. } = &mut entries[1] {
        frame["result"]["userAgent"] = json!("goat2/0.167.0 (Mac OS 26.1.0; arm64) vscode/0.0.0");
        if let Some(home) = codex_home {
            frame["result"]["codexHome"] = json!(home);
        }
    }
    entries.push(expect_wild(
        json!({"id": 90, "method": "config/read", "params": {"cwd": "<cwd>", "includeLayers": false}}),
        &["/params/cwd"],
    ));
    entries.push(emit(
        json!({"id": 90, "result": {"config": route_config, "origins": {}}}),
    ));
    entries
}

fn factory(entries: Vec<Entry>) -> CodexEngineFactory {
    CodexEngineFactory::new(fake_options(&synthetic("probe", entries)))
}

fn account_rpc(account: Value, requires_auth: bool) -> [Entry; 2] {
    rpc(
        2,
        "account/read",
        json!({}),
        json!({"account": account, "requiresOpenaiAuth": requires_auth}),
    )
}

fn config_rpc(config: Value) -> [Entry; 2] {
    rpc(
        3,
        "config/read",
        json!({"includeLayers": false}),
        json!({"config": config, "origins": {}}),
    )
}

fn chatgpt_account() -> Value {
    json!({"type": "chatgpt", "email": "person@example.com", "planType": "pro"})
}

fn api_key_catalog(page: Value) -> Vec<Entry> {
    api_key_catalog_at(None, page)
}

fn api_key_catalog_at(home: Option<&str>, page: Value) -> Vec<Entry> {
    let mut e = handshake(home);
    e.extend(account_rpc(json!({"type": "apiKey"}), true));
    e.extend(config_rpc(json!({})));
    e.extend(rpc(4, "model/list", json!({}), page));
    e
}

/// Start the real deadline only after the fake has received `method`.
async fn await_fake_ready<O>(
    opts: &mut CodexEngineOptions,
    method: &str,
    release_after_ready: bool,
    make: impl AsyncFnOnce(&CodexEngineOptions) -> O,
) -> O {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let release = dir.path().join("release");
    opts.env_set
        .push(("GOAT2_FAKE_CODEX_READY_METHOD".into(), method.into()));
    opts.env_set.push((
        "GOAT2_FAKE_CODEX_READY_PATH".into(),
        ready.clone().into_os_string(),
    ));
    if release_after_ready {
        opts.env_set.push((
            "GOAT2_FAKE_CODEX_RELEASE_PATH".into(),
            release.clone().into_os_string(),
        ));
    }
    tokio::time::pause();
    let fut = make(opts);
    tokio::pin!(fut);
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            _ = &mut fut => panic!("probe ended before {method}"),
            _ = tokio::task::yield_now() => {}
        }
        if std::fs::read_to_string(&ready).is_ok_and(|s| s == "ready\n") {
            break;
        }
        if std::time::Instant::now() >= ready_by {
            panic!("fake never received {method}");
        }
    }
    if release_after_ready {
        std::fs::write(&release, b"continue").unwrap();
    }
    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(15), fut)
        .await
        .expect("probe settled within bound")
}

fn model(slug: &str, default: bool, extra: Value) -> Value {
    let mut m = json!({
        "id": slug, "model": slug, "displayName": slug, "description": "", "hidden": false,
        "isDefault": default, "defaultReasoningEffort": "medium",
        "supportedReasoningEfforts": [
            {"reasoningEffort": "low", "description": ""},
            {"reasoningEffort": "medium", "description": ""},
            {"reasoningEffort": "xhigh", "description": ""}
        ]
    });
    if let (Some(m), Some(extra)) = (m.as_object_mut(), extra.as_object()) {
        m.extend(extra.clone());
    }
    m
}

fn select<'a>(m: &'a ServerProviderModel, id: &str) -> Option<&'a ProviderOptionDescriptor> {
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

fn fresh_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("goat2-probe-home-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

struct FreshCodexHome(tempfile::TempDir);
impl FreshCodexHome {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("models_cache.json"),
            json!({"fetched_at": "2100-01-01T00:00:00Z"}).to_string(),
        )
        .unwrap();
        Self(dir)
    }
    fn as_str(&self) -> &str {
        self.0.path().to_str().unwrap()
    }
}

#[cfg(unix)]
fn script(name: &str, body: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("goat2-probe-bin-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("codex");
    test_script::write_script(&path, body);
    path
}

#[cfg(unix)]
fn recording_codex(name: &str, record: &std::path::Path) -> PathBuf {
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
fn stdin_recording_codex(name: &str, record: &std::path::Path) -> PathBuf {
    script(
        name,
        &format!(
            "#!/bin/sh\ntee '{}' | '{}' \"$@\"\n",
            record.display(),
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    )
}

#[cfg(unix)]
fn overlay_target(
    home: PathBuf,
    shared: Option<PathBuf>,
    binary: Option<PathBuf>,
    args: Vec<String>,
) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: binary.map(|b| goat2_engine_api::LaunchSpec {
            binary: Some(b),
            args,
            env: Default::default(),
        }),
        home: Some(home),
        shared_home: shared,
        server_url: None,
        server_password: None,
    }
}

fn chatgpt_probe_entries(home: &str, rate_limits_reply: Option<Value>) -> Vec<Entry> {
    let mut e = handshake(Some(home));
    e.extend(account_rpc(chatgpt_account(), true));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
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
    e.push(emit(
        json!({"id": 4, "result": {"data": [model("gpt-6.1-terra", true, json!({}))]}}),
    ));
    e.extend(rpc(
        6,
        "model/list",
        json!({}),
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    e
}

async fn probe_chatgpt_limits(
    reply: Value,
) -> (goat2_contracts::ProviderProbeResult, ProbeUsageUpdate) {
    let home = FreshCodexHome::new();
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
    (outcome.probe, outcome.usage)
}

async fn probe_without_rate_limits(
    name: &str,
    entries: Vec<Entry>,
    expected_state: ServerProviderState,
    expected_usage: ProbeUsageUpdate,
) -> goat2_contracts::ProviderProbeResult {
    let mut f = factory(entries);
    let root = fresh_dir(name);
    let record = root.join("stdin.jsonl");
    #[cfg(unix)]
    {
        f.options.program = stdin_recording_codex(name, &record);
    }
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
        outcome.probe.status, expected_state,
        "{name}: {:?}",
        outcome.probe.message
    );
    assert_eq!(outcome.usage, expected_usage, "{name}");
    #[cfg(unix)]
    {
        let sent = std::fs::read_to_string(&record).unwrap();
        assert!(sent.contains("\"account/read\""), "{name}: {sent}");
        assert!(
            !sent.contains("account/rateLimits/read"),
            "{name}: unexpected rateLimits/read: {sent}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
    outcome.probe
}

#[tokio::test]
async fn a_codex_without_a_login_reports_sign_in() {
    let mut e = handshake(None);
    e.extend(account_rpc(Value::Null, true));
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
    e.extend(account_rpc(json!({"type": "apiKey"}), true));
    e.extend(config_rpc(json!({
        "service_tier": "fast",
        "openai_base_url": "http://127.0.0.1:8080/v1",
        "features": {"api_key_cyber_access_programs": false}
    })));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"nextCursor": "page-2", "data": [model("gpt-6.1-terra", true, json!({
            "serviceTiers": [{"id": "priority", "name": "Fast", "description": "Faster"}],
            "availableAccessPrograms": {"cyber": ["daybreakBlue"]}
        }))]}),
    ));
    e.extend(rpc(
        5,
        "model/list",
        json!({"cursor": "page-2"}),
        json!({"nextCursor": null, "data": [model("gpt-6.2-sol", false, json!({}))]}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(p.auth.auth_type.as_deref(), Some("apiKey"));
    assert_eq!(p.auth.label.as_deref(), Some("OpenAI API Key"));
    assert_eq!(p.auth.endpoint.as_deref(), Some("http://127.0.0.1:8080"));
    let slugs: Vec<_> = p.models.iter().map(|m| m.slug.as_str()).collect();
    assert_eq!(slugs, ["gpt-6.1-terra", "gpt-6.2-sol"]);
    assert_eq!(
        (p.models[0].is_default, p.models[1].is_default),
        (None, Some(true))
    );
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
    let Some(ProviderOptionDescriptor::Select { current_value, .. }) =
        select(&p.models[0], "serviceTier")
    else {
        panic!()
    };
    assert_eq!(current_value.as_deref(), Some("priority"));
    assert!(select(&p.models[0], "cyberAccessProgram").is_none());
}

#[tokio::test]
async fn a_chatgpt_login_lists_again_after_codex_refreshes_its_catalog() {
    let home = FreshCodexHome::new();
    let mut e = handshake(Some(home.as_str()));
    e.extend(account_rpc(chatgpt_account(), true));
    e.extend(rpc_err(
        3,
        "config/read",
        json!({"includeLayers": false}),
        -32603,
        "no config",
    ));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"data": [model("gpt-6-luna", true, json!({}))]}),
    ));
    e.extend(rpc(5, "model/list", json!({}), json!({"data": [model("gpt-6-luna", false, json!({})), model("gpt-6.1-terra", true, json!({}))]})));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(
        p.auth.label.as_deref(),
        Some("ChatGPT Pro 200 Subscription")
    );
    assert_eq!(p.auth.email.as_deref(), Some("person@example.com"));
    assert_eq!(p.models.len(), 2);
    assert_eq!(p.models[1].is_default, Some(true));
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
    let route = json!({"openai_base_url": "http://127.0.0.1:9999/v1"});
    let mut e = handshake_with_route(None, route.clone());
    e.extend(account_rpc(Value::Null, true));
    e.extend(config_rpc(route));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"data": [model("local-model", true, json!({}))]}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unknown);
    assert_eq!(p.auth.endpoint.as_deref(), Some("http://127.0.0.1:9999"));
    assert_eq!(p.models.len(), 1);
}

#[tokio::test]
async fn a_refused_model_list_is_a_failure_not_a_late_catalog() {
    let mut e = handshake(None);
    e.extend(account_rpc(json!({"type": "apiKey"}), true));
    e.extend(config_rpc(json!({})));
    e.extend(rpc_err(
        4,
        "model/list",
        json!({}),
        -32603,
        "catalog unavailable",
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

#[tokio::test]
async fn a_malformed_model_entry_or_cursor_fails_instead_of_a_partial_catalog() {
    for (page, needle) in [
        (
            json!({"data": [model("gpt-6.1-terra", true, json!({})), {"displayName": "no slug"}]}),
            "unreadable model",
        ),
        (
            json!({"data": [model("gpt-6.1-terra", true, json!({}))], "nextCursor": 7}),
            "unreadable nextCursor",
        ),
    ] {
        let p = factory(api_key_catalog(page)).probe().await.unwrap();
        assert_eq!(p.status, ServerProviderState::Error);
        assert!(p.models.is_empty(), "{:?}", p.models);
        assert!(p.message.unwrap().contains(needle));
    }
}

#[tokio::test]
async fn a_malformed_account_answer_fails_the_probe() {
    for (name, answer) in [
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
            "chatgpt numeric plan",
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
    ] {
        let mut e = handshake(None);
        e.extend(rpc(2, "account/read", json!({}), answer));
        let p = factory(e).probe().await.unwrap();
        assert_eq!(p.status, ServerProviderState::Error, "{name}");
        assert_ne!(
            p.auth.status,
            ServerProviderAuthStatus::Authenticated,
            "{name}"
        );
        assert!(p.models.is_empty(), "{name}");
        assert!(p.message.unwrap().contains("unreadable account"), "{name}");
    }
}

#[tokio::test]
async fn a_route_from_a_malformed_config_answer_is_not_trusted() {
    let away = json!({"openai_base_url": "http://127.0.0.1:9999/v1"});
    let mut e = handshake_with_route(None, away.clone());
    if let Entry::EmitInbound { frame, .. } = e.last_mut().unwrap() {
        frame["result"].as_object_mut().unwrap().remove("origins");
    }
    e.extend(account_rpc(Value::Null, true));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);

    let mut with_noise = away;
    with_noise["approval_policy"] = json!(42);
    let mut e = handshake_with_route(None, with_noise);
    e.extend(account_rpc(Value::Null, true));
    e.extend(config_rpc(json!({})));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.endpoint.as_deref(), Some("http://127.0.0.1:9999"));
}

#[tokio::test]
async fn malformed_initialize_answers_fail_the_probe() {
    for positional in [true, false] {
        let mut e = handshake(None);
        if let Entry::EmitInbound { frame, .. } = &mut e[1] {
            if positional {
                frame["result"] = json!(["goat2/0.167.0", "/tmp/codex-home", "unix", "macos"]);
            } else {
                frame["result"]
                    .as_object_mut()
                    .unwrap()
                    .remove("platformOs");
            }
        }
        e.truncate(3);
        let p = factory(e).probe().await.unwrap();
        assert_eq!(p.status, ServerProviderState::Error);
        assert!(p.models.is_empty());
        if positional {
            assert!(p.message.unwrap().contains("initialize"));
        }
    }
}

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
        assert!(p.message.unwrap().contains("unreadable model"), "{name}");
    }
    let fine = with(json!({
        "someFutureField": {"x": 1}, "upgrade": null,
        "availableAccessPrograms": {"cyber": ["standard", "daybreakGreen"]},
        "serviceTiers": [{"id": "priority", "name": "Fast", "description": ""}],
        "inputModalities": ["text", "image", "audio", "video", "pdf", "futureModality"],
        "multiAgentVersion": "futureUnknown"
    }));
    let p = factory(api_key_catalog(json!({"data": [fine]})))
        .probe()
        .await
        .unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let caps = p.models[0].capabilities.as_ref().unwrap();
    assert_eq!(caps.supports_multi_agent, None);
    let modalities = caps.input_modalities.as_ref().unwrap();
    assert_eq!((modalities.video, modalities.pdf), (Some(true), Some(true)));
    if let Some(ProviderOptionDescriptor::Select { options, .. }) =
        select(&p.models[0], "cyberAccessProgram")
    {
        assert!(!options.iter().any(|o| o.id == "daybreakGreen"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_missing_interpreter_is_not_a_missing_cli() {
    let path = script("interp", "#!/nonexistent/interpreter\n");
    let p = CodexEngineFactory::new(CodexEngineOptions {
        program: path.clone(),
        ..Default::default()
    })
    .probe()
    .await
    .unwrap();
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
    let pid_file = std::env::temp_dir().join(format!("goat2-probe-pid-{}", std::process::id()));
    let path = script(
        "version",
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then sleep 30 >/dev/null 2>&1 & echo $! > \"$PROBE_PID_FILE\"; echo \"codex-cli 9.9.9\"; exit 0; fi\nexit 1\n",
    );
    let f = CodexEngineFactory::new(CodexEngineOptions {
        program: path,
        env_set: vec![("PROBE_PID_FILE".into(), pid_file.clone().into_os_string())],
        ..Default::default()
    });
    let p = f.probe().await.unwrap();
    assert_eq!(
        (p.status, p.version.as_deref(), p.cli),
        (
            ServerProviderState::Error,
            Some("9.9.9"),
            Some(ServerProviderCli::Present)
        )
    );
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks that the process exists.
    assert!(
        unsafe { libc::kill(pid, 0) != 0 },
        "the --version child {pid} outlived the probe"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_version_fallback_reads_stderr_and_omits_blank_output() {
    for (name, body, expected) in [
        (
            "version-stderr",
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"codex-cli 9.8.7\" >&2; exit 0; fi\nexit 1\n",
            Some("9.8.7"),
        ),
        (
            "version-empty",
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then exit 0; fi\nexit 1\n",
            None,
        ),
    ] {
        let f = CodexEngineFactory::new(CodexEngineOptions {
            program: script(name, body),
            ..Default::default()
        });
        let p = f.probe().await.unwrap();
        assert_eq!(p.status, ServerProviderState::Error);
        assert_eq!(p.version.as_deref(), expected);
    }
}

#[tokio::test]
async fn a_stalled_config_read_does_not_cost_the_catalog() {
    let mut e = handshake(None);
    e.extend(account_rpc(json!({"type": "apiKey"}), true));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    let mut f = factory(e);
    let p = await_fake_ready(&mut f.options, "model/list", false, async |o| {
        goat2_engine_codex::probe::probe_with(o, Duration::from_millis(2_500)).await
    })
    .await;
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.models.len(), 1);
}

#[tokio::test]
async fn a_silent_codex_times_out() {
    let mut e = handshake(None);
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    let mut f = factory(e);
    let p = await_fake_ready(&mut f.options, "account/read", false, async |o| {
        goat2_engine_codex::probe::probe_with(o, Duration::from_millis(800)).await
    })
    .await;
    assert!(p.installed);
    assert_eq!(p.status, ServerProviderState::Error);
    assert_eq!(
        p.message.as_deref(),
        Some("Timed out while checking Codex app-server provider status.")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn broken_path_shim_falls_back_to_working_codex() {
    let dir = fresh_dir("broken-path-shim");
    let (broken, good, replacement) = (
        dir.join("broken"),
        dir.join("good"),
        dir.join("replacement"),
    );
    for d in [&broken, &good, &replacement] {
        std::fs::create_dir_all(d).unwrap();
    }
    test_script::write_script(
        &broken.join("codex"),
        &format!(
            "#!/bin/sh\necho spawn >> '{}'\necho 'Error: Missing optional dependency @openai/codex-darwin-arm64' >&2\necho 'Node.js v26.12.1' >&2\nexit 1\n",
            dir.join("broken-spawns").display()
        ),
    );
    let exec_fake = format!(
        "#!/bin/sh\nexec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_goat2-fake-codex")
    );
    test_script::write_script(&good.join("codex"), &exec_fake);
    test_script::write_script(&replacement.join("codex"), &exec_fake);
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
    assert_eq!(f.probe().await.unwrap().status, ServerProviderState::Ready);
    assert_eq!(
        std::fs::read_to_string(dir.join("broken-spawns")).unwrap(),
        spawns
    );
    let mut other = f.options.clone();
    other
        .env_set
        .push(("CODEX_TEST_INSTANCE".into(), "other".into()));
    assert_eq!(
        CodexEngineFactory::new(other).probe().await.unwrap().status,
        ServerProviderState::Ready
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("broken-spawns"))
            .unwrap()
            .lines()
            .count(),
        2
    );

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
    assert_eq!(
        f.probe().await.unwrap().binary_path.as_deref(),
        good.join("codex").to_str()
    );
    std::fs::remove_file(broken.join("codex")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_goat2-fake-codex"), broken.join("codex"))
        .unwrap();
    assert_eq!(
        f.probe().await.unwrap().binary_path.as_deref(),
        broken.join("codex").to_str()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_broken_program_does_not_search_path() {
    let dir = fresh_dir("explicit-broken");
    let (broken, good) = (dir.join("broken"), dir.join("good"));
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
    let (first, second) = (dir.join("first"), dir.join("second"));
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
    let msg = f.probe().await.unwrap().message.unwrap();
    assert!(
        msg.contains("Missing optional dependency @openai/codex-darwin-arm64")
            && !msg.contains("Node.js v")
            && msg.contains("candidate #1")
            && msg.contains("candidate #2"),
        "{msg}"
    );
    std::fs::remove_file(second.join("codex")).unwrap();
    let msg = f.probe().await.unwrap().message.unwrap();
    assert!(
        msg.contains("Error: Missing optional dependency @openai/codex-darwin-arm64")
            && !msg.contains("Node.js v"),
        "{msg}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn healthy_first_path_candidate_is_started_only_once() {
    let dir = fresh_dir("healthy-first");
    let (first, second) = (dir.join("first"), dir.join("second"));
    for (folder, marker) in [(&first, "first-spawns"), (&second, "second-spawns")] {
        std::fs::create_dir_all(folder).unwrap();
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

#[cfg(unix)]
#[tokio::test]
async fn an_instance_probe_runs_codex_in_its_own_overlay_home() {
    let root = fresh_dir("overlay");
    let (shared, instance) = (root.join("shared"), root.join("instance"));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::write(shared.join("auth.json"), "{}").unwrap();
    std::fs::create_dir_all(&instance).unwrap();
    let record = root.join("record");
    let f = factory(api_key_catalog(
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    let target = overlay_target(
        instance.clone(),
        Some(shared.clone()),
        Some(recording_codex("overlay", &record)),
        vec!["--instance-arg".into()],
    );
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let lines: Vec<String> = std::fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(lines[0], instance.display().to_string());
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
    assert!(!instance.join("auth.json").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn a_second_account_on_windows_is_checked_and_asks_for_its_own_sign_in() {
    let root = tempfile::tempdir().unwrap();
    let (shared, second) = (root.path().join("shared"), root.path().join("second"));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::write(shared.join("auth.json"), "{\"account\": \"first\"}").unwrap();
    let mut entries = handshake(None);
    entries.extend(account_rpc(Value::Null, true));
    let mut f = factory(entries);
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_EXPECT_HOME".into(),
        second.clone().into_os_string(),
    ));
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        home: Some(second.clone()),
        shared_home: Some(shared.clone()),
        ..default_target("codex_2")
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

#[cfg(unix)]
#[tokio::test]
async fn the_default_instance_probe_keeps_the_shared_home() {
    let root = fresh_dir("default");
    let record = root.join("record");
    let mut f = factory(api_key_catalog(
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    f.options.program = recording_codex("default", &record);
    let p = f.probe_instance(&default_target("codex")).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let first = std::fs::read_to_string(&record).unwrap();
    assert_eq!(
        first.lines().next().unwrap_or(""),
        std::env::var("CODEX_HOME").unwrap_or_default()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_home_that_cannot_be_laid_out_fails_without_naming_it() {
    let root = fresh_dir("conflict");
    let (shared, instance) = (root.join("shared"), root.join("instance"));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::create_dir_all(&instance).unwrap();
    std::fs::write(instance.join("config.toml"), "mine").unwrap();
    let p = factory(Vec::new())
        .probe_instance(&overlay_target(
            instance.clone(),
            Some(shared),
            None,
            Vec::new(),
        ))
        .await
        .unwrap();
    assert_eq!(p.status, ServerProviderState::Error);
    let msg = p.message.unwrap();
    assert!(
        msg.starts_with("Failed to materialize the Codex shadow home:")
            && msg.contains("config.toml")
            && !msg.contains(root.to_str().unwrap()),
        "{msg}"
    );
    assert_eq!(
        std::fs::read_to_string(instance.join("config.toml")).unwrap(),
        "mine"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_probe_redacts_its_home_and_asks_to_sign_in_this_instance() {
    let root = fresh_dir("redact");
    std::fs::create_dir_all(root.join("shared")).unwrap();
    let instance = root.join("instance");
    std::fs::create_dir_all(&instance).unwrap();
    let target = |record: PathBuf, name: &str| {
        overlay_target(
            instance.clone(),
            Some(root.join("shared")),
            Some(recording_codex(name, &record)),
            Vec::new(),
        )
    };
    let mut e = handshake(None);
    e.extend(account_rpc(Value::Null, true));
    let p = factory(e)
        .probe_instance(&target(root.join("r1"), "redact1"))
        .await
        .unwrap();
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(
        p.message.as_deref(),
        Some(
            "Codex CLI is not authenticated for this provider instance. Sign in to this instance and try again."
        )
    );
    let mut e = handshake(None);
    e.extend(rpc_err(
        2,
        "account/read",
        json!({}),
        -32603,
        &format!("cannot read {}/auth.json", instance.display()),
    ));
    let p = factory(e)
        .probe_instance(&target(root.join("r2"), "redact2"))
        .await
        .unwrap();
    let msg = p.message.unwrap();
    assert!(
        msg.contains("<instance home>/auth.json") && !msg.contains(instance.to_str().unwrap()),
        "{msg}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_environment_cannot_move_the_shared_home() {
    let root = fresh_dir("shared-env");
    let (shared, instance) = (root.join("shared"), root.join("instance"));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("config.toml"), "").unwrap();
    std::fs::create_dir_all(root.join("elsewhere")).unwrap();
    std::fs::create_dir_all(&instance).unwrap();
    let record = root.join("record");
    let mut f = factory(api_key_catalog(
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ));
    f.options
        .env_set
        .push(("CODEX_HOME".into(), shared.clone().into_os_string()));
    let mut target = overlay_target(
        instance.clone(),
        None,
        Some(recording_codex("shared-env", &record)),
        Vec::new(),
    );
    target.launch.as_mut().unwrap().env.insert(
        "CODEX_HOME".into(),
        root.join("elsewhere").display().to_string(),
    );
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(
        std::fs::read_link(instance.join("config.toml")).unwrap(),
        shared.join("config.toml")
    );
    assert_eq!(
        std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
        instance.display().to_string()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_binary_inside_its_home_is_reported_without_the_path() {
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
    let target = overlay_target(
        instance.clone(),
        Some(root.join("shared")),
        Some(binary),
        Vec::new(),
    );
    let p = factory(api_key_catalog(
        json!({"data": [model("gpt-6.1-terra", true, json!({}))]}),
    ))
    .probe_instance(&target)
    .await
    .unwrap();
    assert_eq!(
        (p.status, p.binary_path.as_deref()),
        (
            ServerProviderState::Ready,
            Some("<instance home>/bin/codex")
        )
    );
    std::fs::write(root.join("shared/config.toml"), "").unwrap();
    std::fs::write(instance.join("config.toml"), "mine").unwrap();
    let p = factory(Vec::new()).probe_instance(&target).await.unwrap();
    assert_eq!(
        (p.status, p.binary_path.as_deref()),
        (
            ServerProviderState::Error,
            Some("<instance home>/bin/codex")
        )
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_catalog_never_shows_its_home() {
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
    let target = overlay_target(
        instance.clone(),
        Some(root.join("shared")),
        Some(recording_codex("catalog", &root.join("record"))),
        Vec::new(),
    );
    let p = factory(api_key_catalog(page))
        .probe_instance(&target)
        .await
        .unwrap();
    let shown = serde_json::to_string(&p).unwrap();
    assert!(
        !shown.contains(&home) && shown.contains("<instance home>/tiers"),
        "{shown}"
    );
    assert_eq!(
        (p.models.len(), p.models[0].slug.as_str()),
        (1, "gpt-6.1-terra")
    );
    assert!(p.models[0].name.contains("<instance home>"));
    assert_eq!(p.status, ServerProviderState::Warning);
    assert_eq!(
        p.message.as_deref(),
        Some("1 Codex model(s) named this instance's private home and are not listed.")
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[tokio::test]
async fn workspace_probe_reads_skills_without_a_prompt() {
    let scratch = tempfile::tempdir().unwrap();
    let (private, shared) = (
        scratch.path().join("private"),
        scratch.path().join("shared"),
    );
    let cwd = std::env::current_dir().unwrap().display().to_string();
    let mut entries = basic_handshake();
    entries.extend(rpc(
        90,
        "skills/list",
        json!({"cwds": [cwd], "forceReload": true}),
        json!({"data": [
            {"cwd": "/another-worktree", "skills": [{"name": "other", "path": "/other/SKILL.md", "enabled": true}]},
            {"cwd": cwd, "skills": [{"name": "review", "path": private.join("skills/review/SKILL.md"), "enabled": true}]}
        ]}),
    ));
    let mut f = factory(entries);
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
    let result = await_fake_ready(&mut f.options, "skills/list", true, async |o| {
        goat2_engine_codex::probe::probe_workspace(o, &target, &cwd).await
    })
    .await
    .unwrap();
    assert!(result.slash_commands.is_none());
    let skills = result.skills.unwrap();
    assert_eq!((skills.len(), skills[0].name.as_str()), (1, "review"));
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
    let scratch = tempfile::tempdir().unwrap();
    let private = scratch.path().join("private");
    let cwd = std::env::current_dir().unwrap().display().to_string();
    let mut entries = basic_handshake();
    entries.extend(rpc(
        90,
        "skills/list",
        json!({"cwds": [cwd], "forceReload": true}),
        json!({"data": [
            {"cwd": "/other-a", "skills": [{"name": "private", "path": private.join("skills/private/SKILL.md"), "enabled": true}]},
            {"cwd": "/other-b", "skills": [{"name": "shared", "path": "/shared/SKILL.md", "enabled": true}]}
        ]}),
    ));
    let mut f = factory(entries);
    f.options.env_set.push((
        "GOAT2_FAKE_CODEX_EXPECT_HOME".into(),
        private.clone().into_os_string(),
    ));
    let target = ProviderTarget {
        home: Some(private.clone()),
        shared_home: Some(scratch.path().join("shared")),
        ..default_target("codex")
    };
    let skills = await_fake_ready(&mut f.options, "skills/list", true, async |o| {
        goat2_engine_codex::probe::probe_workspace(o, &target, &cwd).await
    })
    .await
    .unwrap()
    .skills
    .unwrap();
    assert_eq!(
        skills
            .iter()
            .map(|s| (s.name.as_str(), s.path.as_str()))
            .collect::<Vec<_>>(),
        [
            ("private", "codex://skill/private"),
            ("shared", "/shared/SKILL.md")
        ]
    );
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
    assert!(
        goat2_engine_codex::probe::probe_workspace(&options, &default_target("codex"), "/")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn machine_probe_publishes_skills_list_metadata() {
    let home = FreshCodexHome::new();
    let cwd = std::env::current_dir().unwrap().display().to_string();
    let mut entries = chatgpt_probe_entries(
        home.as_str(),
        Some(
            json!({"id": 5, "result": {"rateLimits": {"limitId": "codex", "primary": null, "secondary": null}}}),
        ),
    );
    entries.extend(rpc(
        70,
        "skills/list",
        json!({"cwds": [cwd], "forceReload": true}),
        json!({"data": [{"cwd": cwd, "skills": [{"name": "audit", "path": "/shared/audit/SKILL.md", "enabled": true, "interface": {"displayName": "Audit", "shortDescription": "Inspect"}}]}]}),
    ));
    let mut f = factory(entries);
    let target = default_target("codex");
    let outcome = await_fake_ready(&mut f.options, "skills/list", true, async |o| {
        goat2_engine_codex::probe::probe_instance_full_with(o, &target, Duration::from_secs(20))
            .await
    })
    .await;
    let skills = outcome.probe.skills.unwrap();
    assert_eq!(
        (
            skills.len(),
            skills[0].name.as_str(),
            skills[0].display_name.as_deref(),
            skills[0].short_description.as_deref()
        ),
        (1, "audit", Some("Audit"), Some("Inspect"))
    );
}

#[tokio::test]
async fn chatgpt_probe_full_maps_session_weekly_and_limit_id_selection() {
    // 1. Session + weekly windows.
    let (_, usage) = probe_chatgpt_limits(json!({
        "id": 5, "result": {
            "accountId": "acct-pro-1",
            "rateLimits": {
                "limitId": "codex", "planType": "pro",
                "primary": {"usedPercent": 42, "resetsAt": 1795953600, "windowDurationMins": 300},
                "secondary": {"usedPercent": 15, "resetsAt": 1796558400, "windowDurationMins": 10080}
            }
        }
    }))
    .await;
    let ProbeUsageUpdate::Snapshot(snap) = usage else {
        panic!("expected Snapshot, got {usage:?}")
    };
    assert_eq!(
        (
            &snap.provider_instance_id,
            snap.account_id.as_deref(),
            &snap.status
        ),
        (&ProviderInstanceId::new("codex"), Some("acct-pro-1"), &None)
    );
    assert!(!snap.checked_at.is_empty());
    assert_eq!(snap.windows.len(), 2);
    assert_eq!(
        (
            &snap.windows[0].kind,
            snap.windows[0].label.as_str(),
            snap.windows[0].used_percent,
            snap.windows[0].window_duration_mins
        ),
        (&UsageWindowKind::Session, "Session", 42.0, Some(300))
    );
    assert_eq!(
        (
            &snap.windows[1].kind,
            snap.windows[1].label.as_str(),
            snap.windows[1].used_percent,
            snap.windows[1].window_duration_mins
        ),
        (&UsageWindowKind::Weekly, "Weekly", 15.0, Some(10080))
    );

    // 2. Weekly-only.
    let (_, usage) = probe_chatgpt_limits(json!({
        "id": 5, "result": {
            "accountId": "acct-weekly",
            "rateLimits": {"limitId": "codex", "planType": "plus", "primary": null, "secondary": {"usedPercent": 28, "resetsAt": 1796558400, "windowDurationMins": 10080}}
        }
    }))
    .await;
    let ProbeUsageUpdate::Snapshot(snap) = usage else {
        panic!("{usage:?}")
    };
    assert_eq!(
        (
            snap.account_id.as_deref(),
            snap.windows.len(),
            &snap.windows[0].kind,
            snap.windows[0].used_percent
        ),
        (Some("acct-weekly"), 1, &UsageWindowKind::Weekly, 28.0)
    );

    // 3. Prefers rateLimitsByLimitId["codex"] over non-codex rateLimits; non-codex-only stays Unchanged.
    let (_, usage) = probe_chatgpt_limits(json!({
        "id": 5, "result": {
            "accountId": "acct-codex",
            "rateLimits": {"limitId": "gpt-5", "primary": {"usedPercent": 99, "windowDurationMins": 300}},
            "rateLimitsByLimitId": {
                "codex": {"limitId": "codex", "primary": {"usedPercent": 18, "windowDurationMins": 300}},
                "gpt-5": {"limitId": "gpt-5", "primary": {"usedPercent": 99, "windowDurationMins": 300}}
            }
        }
    }))
    .await;
    let ProbeUsageUpdate::Snapshot(snap) = usage else {
        panic!("{usage:?}")
    };
    assert_eq!(
        (snap.windows.len(), snap.windows[0].used_percent),
        (1, 18.0)
    );

    let (_, usage) = probe_chatgpt_limits(json!({
        "id": 5, "result": {
            "accountId": "acct-other",
            "rateLimits": {"limitId": "codex_other", "primary": {"usedPercent": 77, "windowDurationMins": 300}},
            "rateLimitsByLimitId": {"codex_other": {"limitId": "codex_other", "primary": {"usedPercent": 77, "windowDurationMins": 300}}}
        }
    }))
    .await;
    assert_eq!(usage, ProbeUsageUpdate::Unchanged);
}

#[tokio::test]
async fn chatgpt_probe_full_marks_usage_unavailable_on_rate_limits_error_and_timeout() {
    let (probe, usage) = probe_chatgpt_limits(json!({
        "id": 5, "error": {"code": -32603, "message": "rate limits unavailable"}
    }))
    .await;
    let ProbeUsageUpdate::Snapshot(snap) = usage else {
        panic!("{usage:?}")
    };
    assert_eq!(
        (
            &snap.provider_instance_id,
            &snap.account_id,
            snap.windows.is_empty(),
            &snap.status,
            snap.status_detail.as_deref(),
            &snap.checked_at
        ),
        (
            &ProviderInstanceId::new("codex"),
            &None,
            true,
            &Some(ProviderUsageStatus::Unavailable),
            Some("Codex rate-limits request failed"),
            &probe.checked_at
        )
    );

    let home = FreshCodexHome::new();
    let target = default_target("codex");
    let mut f = factory(chatgpt_probe_entries(home.as_str(), None));
    let outcome = await_fake_ready(&mut f.options, "account/rateLimits/read", true, async |o| {
        goat2_engine_codex::probe::probe_instance_full_with(o, &target, Duration::from_millis(800))
            .await
    })
    .await;
    assert_eq!(
        outcome.probe.status,
        ServerProviderState::Ready,
        "{:?}",
        outcome.probe.message
    );
    let ProbeUsageUpdate::Snapshot(snap) = outcome.usage else {
        panic!("{:?}", outcome.usage)
    };
    assert_eq!(
        (&snap.status, snap.status_detail.as_deref()),
        (
            &Some(ProviderUsageStatus::Unavailable),
            Some("Codex rate-limits request timed out")
        )
    );
}

#[tokio::test]
async fn api_key_and_unauthenticated_probes_clear_usage_without_reading_rate_limits() {
    let page = json!({"data": [model("gpt-6.1-terra", true, json!({}))]});
    probe_without_rate_limits(
        "apikey-no-limits",
        api_key_catalog(page),
        ServerProviderState::Ready,
        ProbeUsageUpdate::Clear,
    )
    .await;

    let mut e = handshake(None);
    e.extend(account_rpc(Value::Null, true));
    let p = probe_without_rate_limits(
        "unauth-no-limits",
        e,
        ServerProviderState::Error,
        ProbeUsageUpdate::Clear,
    )
    .await;
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);
}

#[tokio::test]
async fn non_openai_unreadable_config_or_no_openai_auth_skips_rate_limits() {
    for (name, route, req_auth, cfg_reply) in [
        (
            "proxy-base-url",
            json!({"openai_base_url": "https://proxy.example/v1"}),
            true,
            None,
        ),
        (
            "custom-provider",
            json!({"model_provider": "ollama"}),
            true,
            None,
        ),
        (
            "unreadable-config",
            json!({}),
            true,
            Some(json!({"id": 3, "error": {"code": -32000, "message": "config unavailable"}})),
        ),
        (
            "no-openai-auth",
            json!({}),
            false,
            Some(json!({"id": 3, "result": {"config": {}, "origins": {}}})),
        ),
    ] {
        let home = FreshCodexHome::new();
        let mut e = handshake_with_route(Some(home.as_str()), route.clone());
        e.extend(account_rpc(chatgpt_account(), req_auth));
        e.push(expect(
            json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
        ));
        e.push(emit(cfg_reply.unwrap_or_else(
            || json!({"id": 3, "result": {"config": route, "origins": {}}}),
        )));
        e.extend(rpc(
            4,
            "model/list",
            json!({}),
            json!({"data": [model("local-model", true, json!({}))], "nextCursor": null}),
        ));
        e.extend(rpc(
            5,
            "model/list",
            json!({}),
            json!({"data": [model("local-model", true, json!({}))], "nextCursor": null}),
        ));
        probe_without_rate_limits(
            name,
            e,
            ServerProviderState::Ready,
            ProbeUsageUpdate::Unchanged,
        )
        .await;
    }
}

#[tokio::test]
async fn the_probe_names_a_route_away_from_openai_as_the_model_route() {
    let target = default_target("codex");
    let route = json!({"openai_base_url": "http://127.0.0.1:9999/v1"});
    let mut e = handshake_with_route(None, route.clone());
    e.extend(account_rpc(Value::Null, true));
    e.extend(config_rpc(route));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"data": [model("local-model", true, json!({}))]}),
    ));
    let f = factory(e);
    assert_eq!(f.model_route(&target), None);
    let outcome = f
        .probe_instance_full(&target, &ProbeOptions::default())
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

    let mut native_e = handshake(None);
    native_e.extend(account_rpc(Value::Null, true));
    let native = factory(native_e);
    native
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .unwrap();
    assert_eq!(native.model_route(&target), None);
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
                {"slug": "gpt-6.2-sol", "context_window": 872_000, "auto_compact_token_limit": 784_800},
                {"slug": "compact-only-model", "context_window": null, "auto_compact_token_limit": 244_800},
                {"slug": "explicit-wire-model", "context_window": 999_000, "auto_compact_token_limit": 800_000},
                {"slug": "zero-and-overflow-model", "context_window": 0, "auto_compact_token_limit": max_safe + 1},
                {"slug": "max-safe-model", "context_window": max_safe},
                "corrupt-non-object-entry",
                {"slug": "negative-ctx-valid-compact", "context_window": -100, "auto_compact_token_limit": 180_000}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let catalog = json!([
        model(
            "gpt-6.2-sol",
            true,
            json!({"additionalSpeedTiers": ["fast"], "serviceTiers": [{"id": "priority", "name": "Fast", "description": "2x speed"}]})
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
    e.extend(account_rpc(chatgpt_account(), true));
    e.extend(rpc_err(
        3,
        "config/read",
        json!({"includeLayers": false}),
        -32603,
        "no config",
    ));
    e.extend(rpc(
        4,
        "model/list",
        json!({}),
        json!({"data": catalog.clone()}),
    ));
    e.extend(rpc(5, "model/list", json!({}), json!({"data": catalog})));
    let p = factory(e).probe().await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    let caps_of = |slug: &str| {
        p.models
            .iter()
            .find(|m| m.slug == slug)
            .unwrap()
            .capabilities
            .as_ref()
            .unwrap()
    };
    assert_eq!(
        (
            caps_of("gpt-6.2-sol").context_window_tokens,
            caps_of("gpt-6.2-sol").supports_fast_mode
        ),
        (Some(872_000), Some(true))
    );
    assert_eq!(
        (
            caps_of("compact-only-model").context_window_tokens,
            caps_of("compact-only-model").supports_fast_mode
        ),
        (Some(244_800), None)
    );
    assert_eq!(
        caps_of("explicit-wire-model").context_window_tokens,
        Some(512_000)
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

    // API key login also uses models_cache.json; corrupt JSON falls back gracefully.
    let api_p = factory(api_key_catalog_at(
        Some(dir.to_str().unwrap()),
        json!({"data": [model("gpt-6.2-sol", true, json!({}))]}),
    ))
    .probe()
    .await
    .unwrap();
    assert_eq!(
        api_p.models[0]
            .capabilities
            .as_ref()
            .unwrap()
            .context_window_tokens,
        Some(872_000)
    );

    std::fs::write(&cache, "{not-valid-json").unwrap();
    let corrupt_p = factory(api_key_catalog_at(
        Some(dir.to_str().unwrap()),
        json!({"data": [model("gpt-6.2-sol", true, json!({}))]}),
    ))
    .probe()
    .await
    .unwrap();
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
