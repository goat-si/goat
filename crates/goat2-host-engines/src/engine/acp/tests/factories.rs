//! Built-in driver factories (Grok, Antigravity), local ACP commands, session pages, MiniMax
//! usage and the Grok dual-slot toggle.

use super::*;

#[tokio::test]
async fn grok_factory_enables_in_app_api_key_auth() {
    let dir = tempfile::tempdir().unwrap();
    let factory = grok_factory(dir.path(), Some(Path::new("/goat2-no/grok")));
    assert!(factory.setup().can_authenticate);
    let target = ProviderTarget {
        instance_id: "grok".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let methods = factory.auth_methods(&target).await.unwrap();
    assert_eq!(methods.len(), 3);
    assert_eq!(methods[0].id, "api-key");
    assert_eq!(methods[1].id, "grok-unified-oauth");
    assert_eq!(methods[2].id, "grok-legacy-sub-oauth");

    // Per-instance stored key isolation: saving a key for "grok" must not leak into "grok-2".
    let auth = factory.flavor().grok_auth().expect("grok auth");
    auth.save_key("grok", "xai-key-default").unwrap();
    auth.save_key("grok-2", "xai-key-second").unwrap();
    let make_spec = |id: &str| SessionSpec {
        host_generation: 0,
        process_generation: 0,
        ..SessionSpec::new(
            "t".into(),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: id.into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: id.into(),
                    model: "default".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
            goat2_engine_api::McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    };
    let target_2 = ProviderTarget {
        instance_id: "grok-2".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let target_3 = ProviderTarget {
        instance_id: "grok-3".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let cmd_default = factory
        .for_target(Some(&target))
        .unwrap()
        .flavor()
        .launch(&make_spec("grok"))
        .unwrap();
    let cmd_second = factory
        .for_target(Some(&target_2))
        .unwrap()
        .flavor()
        .launch(&make_spec("grok-2"))
        .unwrap();
    let cmd_third = factory
        .for_target(Some(&target_3))
        .unwrap()
        .flavor()
        .launch(&make_spec("grok-3"))
        .unwrap();
    fn key_in(cmd: &LaunchCommand) -> Option<&str> {
        cmd.env
            .iter()
            .rev()
            .find(|(k, _)| k == "XAI_API_KEY")
            .map(|(_, v)| v.as_str())
    }
    assert_eq!(key_in(&cmd_default), Some("xai-key-default"));
    assert_eq!(key_in(&cmd_second), Some("xai-key-second"));
    assert_eq!(key_in(&cmd_third), None);
}

#[tokio::test]
async fn antigravity_factory_wires_all_four_auth_modes_and_dynamic_updates() {
    let dir = tempfile::tempdir().unwrap();
    let auth = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::OauthBusiness,
        api_key: String::new(),
        gcp_project: "corp-proj".into(),
        gcp_location: "us-central1".into(),
        ..Default::default()
    };
    let _explicit =
        antigravity_factory_with_auth(dir.path(), Some(Path::new("/goat2-no/agy")), auth);
    let profile = antigravity_profile(dir.path());
    let settings = std::fs::read_to_string(profile.join("antigravity-acp/settings.json")).unwrap();
    assert!(settings.contains("oauth-business"), "{settings}");
    assert!(settings.contains("corp-proj"), "{settings}");
    assert!(settings.contains("us-central1"), "{settings}");

    // Dynamic config updates reach an already-built antigravity_factory via for_target.
    let dir2 = tempfile::tempdir().unwrap();
    let factory = antigravity_factory(dir2.path(), Some(Path::new("/goat2-no/agy")));
    let config = BTreeMap::from([
        ("authMethod".to_owned(), "gemini-api-key".to_owned()),
        ("apiKey".to_owned(), "AIza-dynamic-key".to_owned()),
    ]);
    update_antigravity_auth(dir2.path(), ANTIGRAVITY, &config);
    let target = ProviderTarget {
        instance_id: ANTIGRAVITY.into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let methods = factory.auth_methods(&target).await.unwrap();
    assert_eq!(methods[0].id, "gemini-api-key");
    let dynamic_settings = std::fs::read_to_string(
        antigravity_profile(dir2.path()).join("antigravity-acp/settings.json"),
    )
    .unwrap();
    assert!(
        dynamic_settings.contains("gemini-api-key"),
        "{dynamic_settings}"
    );
}

#[cfg(unix)]
fn omp_fixture(path: &Path, models: &[&str]) -> BTreeMap<String, String> {
    let script = format!(
        r##"#!/usr/bin/env python3
import json, sys
models = {models}
model = models[0]
def options():
    choices = lambda xs: [dict(value=x, name=x) for x in xs]
    high = 'claude-only' if model.startswith('anthropic/') else 'xhigh' if model.startswith('openai-codex/') else model
    return [dict(id='mode', name='Mode', category='mode', type='select', currentValue='default', options=choices(['default', 'plan'])),
            dict(id='model', name='Model', category='model', type='select', currentValue=model, options=choices(models)),
            dict(id='thinking', name='Thinking', category='thought_level', type='select', currentValue='low', options=choices(['low', high]))]
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg: continue
    method = msg.get('method')
    if method == 'initialize': result = dict(protocolVersion=1, agentCapabilities={{}}, agentInfo=dict(name='fake', version='1'), authMethods=[])
    elif method == 'session/new': result = dict(sessionId='s', configOptions=options())
    elif method == 'session/set_config_option':
        value = msg['params']['value']
        with open({log:?}, 'a') as f: f.write(value + '\n')
        if value == 'refused' or value.startswith('refused-'):
            print(json.dumps(dict(jsonrpc='2.0', id=msg['id'], error=dict(code=-32602, message='refused'))), flush=True)
            continue
        model = value
        result = dict(configOptions=options())
    elif method == 'session/delete': result = {{}}
    else: continue
    print(json.dumps(dict(jsonrpc='2.0', id=msg['id'], result=result)), flush=True)
"##,
        log = path.with_file_name("writes").to_string_lossy(),
        models = serde_json::json!(models)
    );
    write_test_script(path, &script);
    BTreeMap::from([
        ("source".into(), "local".into()),
        ("commandPath".into(), path.to_string_lossy().into_owned()),
    ])
}

#[cfg(unix)]
fn omp_target(id: &str) -> ProviderTarget {
    ProviderTarget {
        instance_id: id.into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn omp_host_probe_discovers_model_specific_options() {
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = counting_source(dir.path(), serde_json::json!([]));
    let slugs = [
        "anthropic/claude-opus-5-5",
        "openai-codex/gpt-6.3-astra",
        "refused",
    ];
    let generic = omp_fixture(&dir.path().join("custom-agent"), &slugs);
    let other = source
        .factory_for_instance("generic", None, &generic)
        .unwrap();
    let row = other.probe_instance(&omp_target("generic")).await.unwrap();
    assert_eq!(row.models.len(), 3);
    assert!(
        !dir.path().join("writes").exists(),
        "generic agent must not switch models"
    );

    let config = omp_fixture(&dir.path().join("omp"), &slugs);
    let engine = source
        .factory_for_instance("test", Some("omp"), &config)
        .unwrap();
    let row = engine.probe_instance(&omp_target("test")).await.unwrap();
    let models = serde_json::to_value(&row.models).unwrap();
    let models = models.as_array().unwrap();
    assert_eq!(
        models
            .iter()
            .map(|m| m["slug"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "anthropic/claude-opus-5-5",
            "openai-codex/gpt-6.3-astra",
            "refused"
        ]
    );
    let descriptors = |model: &serde_json::Value| {
        model["capabilities"]["optionDescriptors"]
            .as_array()
            .unwrap()
            .clone()
    };
    let expected_mode = serde_json::json!({"type":"select", "id":"mode", "label":"Mode", "options":[{"id":"default", "label":"default"},{"id":"plan", "label":"plan"}], "currentValue":"default"});
    let expected_thinking = |second| serde_json::json!({"type":"select", "id":"thinking", "label":"Thinking", "options":[{"id":"low", "label":"low"},{"id":second, "label":second}], "currentValue":"low", "role":"reasoning"});
    assert_eq!(
        descriptors(&models[0]),
        vec![expected_mode.clone(), expected_thinking("claude-only")]
    );
    assert_eq!(
        descriptors(&models[1]),
        vec![expected_mode.clone(), expected_thinking("xhigh")]
    );
    assert_eq!(descriptors(&models[2]), vec![expected_mode]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("writes"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "openai-codex/gpt-6.3-astra",
            "refused",
            "anthropic/claude-opus-5-5"
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn omp_host_probe_follow_up_is_isolated_and_stops_after_completion() {
    use futures_util::{FutureExt, StreamExt};
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("writes");
    let (source, _) = counting_source(dir.path(), serde_json::json!([]));
    let models: Vec<_> = (0..51).map(|i| format!("model-{i}")).collect();
    let slugs: Vec<_> = models.iter().map(String::as_str).collect();
    let config = omp_fixture(&dir.path().join("omp"), &slugs);
    let engine = source
        .factory_for_instance("a", Some("omp"), &config)
        .unwrap();
    let other = source
        .factory_for_instance("b", Some("omp"), &config)
        .unwrap();
    let mut events = std::pin::pin!(
        source
            .probe_changes()
            .filter(|id| futures_util::future::ready(id == "a" || id == "b"))
    );
    let mut next = || events.next().now_or_never().flatten();

    let target = omp_target("a");
    let mut row = engine.probe_instance(&target).await.unwrap();
    let mut passes = 1;
    while let Some(id) = next() {
        assert_eq!(id, "a");
        assert!(passes < 50);
        row = engine.probe_instance(&target).await.unwrap();
        passes += 1;
    }
    assert!(passes >= 3);
    let rows = serde_json::to_value(&row.models).unwrap();
    for (i, slug) in slugs.iter().enumerate() {
        assert_eq!(
            rows[i]["capabilities"]["optionDescriptors"][1]["options"][1]["id"],
            *slug
        );
    }
    let writes = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        writes
            .lines()
            .filter(|m| *m != slugs[0])
            .collect::<Vec<_>>(),
        &slugs[1..]
    );
    assert_eq!(writes.lines().filter(|m| *m == slugs[0]).count(), passes);
    // The same binding reuses its completed sweep. A different instance or
    // environment must start at the first candidate, even with identical slugs.
    let cached = engine.probe_instance(&target).await.unwrap();
    assert_eq!(cached.models, row.models);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), writes);
    assert!(next().is_none());
    let mut changed = target;
    changed.launch = Some(goat2_engine_api::LaunchSpec {
        env: BTreeMap::from([("OMP_TEST_PROFILE".into(), "different".into())]),
        ..Default::default()
    });
    for (factory, target) in [(other, omp_target("b")), (engine, changed)] {
        std::fs::write(&log, "").unwrap();
        factory.probe_instance(&target).await.unwrap();
        assert_eq!(next().as_deref(), Some(target.instance_id.as_str()));
        assert_eq!(
            std::fs::read_to_string(&log).unwrap().lines().next(),
            Some(slugs[1])
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn omp_host_probe_discovers_gpt_after_wholly_refused_first_batch() {
    use futures_util::{FutureExt, StreamExt};
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = counting_source(dir.path(), serde_json::json!([]));
    let mut models = vec!["anthropic/claude-opus-5-5".to_owned()];
    models.extend((0..24).map(|i| format!("refused-{i}")));
    models.push("openai-codex/gpt-6.3-astra".to_owned());
    let slugs: Vec<_> = models.iter().map(String::as_str).collect();
    let config = omp_fixture(&dir.path().join("omp"), &slugs);
    let engine = source
        .factory_for_instance("omp-refused", Some("omp"), &config)
        .unwrap();
    let mut events = std::pin::pin!(
        source
            .probe_changes()
            .filter(|id| futures_util::future::ready(id == "omp-refused"))
    );
    let mut next = || events.next().now_or_never().flatten();

    let target = omp_target("omp-refused");
    let first_row = engine.probe_instance(&target).await.unwrap();
    assert_eq!(first_row.models.len(), 26);
    // Batch 1 only saw 24 refused models, yet must still schedule follow-up for GPT at #25.
    assert_eq!(next().as_deref(), Some("omp-refused"));
    let row = engine.probe_instance(&target).await.unwrap();
    assert!(next().is_none());

    let serialized = serde_json::to_value(&row.models).unwrap();
    let gpt = serialized
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["slug"] == "openai-codex/gpt-6.3-astra")
        .expect("gpt model present");
    let thinking = gpt["capabilities"]["optionDescriptors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "thinking")
        .expect("gpt thinking descriptor discovered after refused batch");
    assert_eq!(thinking["role"], "reasoning");
    assert_eq!(thinking["options"][1]["id"], "xhigh");
}

#[cfg(unix)]
#[tokio::test]
async fn omp_host_probe_outer_deadline_and_cancellation_protect_model_restoration() {
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = counting_source(dir.path(), serde_json::json!([]));
    let log = dir.path().join("writes");
    let persisted = dir.path().join("current_model");
    let stalled = dir.path().join("stalled");
    let probe1_ready = dir.path().join("probe1_ready");
    let probe1_release = dir.path().join("probe1_release");
    std::fs::write(&persisted, "anthropic/claude-opus-5-5").unwrap();

    // Fake OMP that persists active model on disk, stalls without replying on `slow-model`
    // while still answering a subsequent restore write, and optionally pauses on `session/new`
    // when OMP_HOLD_GATE=1.
    let agent = dir.path().join("omp");
    let script = format!(
        r##"#!/usr/bin/env python3
import json, os, pathlib, sys, time
models = ["anthropic/claude-opus-5-5", "openai-codex/gpt-6.3-astra", "slow-model"]
persisted = pathlib.Path({persisted:?})
log = pathlib.Path({log:?})
stalled = pathlib.Path({stalled:?})
ready = pathlib.Path({probe1_ready:?})
release = pathlib.Path({probe1_release:?})
model = persisted.read_text().strip()
def options():
    choices = lambda xs: [dict(value=x, name=x) for x in xs]
    high = 'claude-only' if model.startswith('anthropic/') else 'xhigh'
    return [dict(id='mode', name='Mode', category='mode', type='select', currentValue='default', options=choices(['default', 'plan'])),
            dict(id='model', name='Model', category='model', type='select', currentValue=model, options=choices(models)),
            dict(id='thinking', name='Thinking', category='thought_level', type='select', currentValue='low', options=choices(['low', high]))]
for line in sys.stdin:
    msg = json.loads(line)
    if 'id' not in msg: continue
    method = msg.get('method')
    if method == 'initialize':
        result = dict(protocolVersion=1, agentCapabilities={{}}, agentInfo=dict(name='fake', version='1'), authMethods=[])
    elif method == 'session/new':
        if os.environ.get('OMP_HOLD_GATE') == '1':
            ready.write_text('ready')
            while not release.exists():
                # discipline-allow: test-fixed-sleep bounded poll tick in fake child waiting for release gate
                time.sleep(0.02)
        model = persisted.read_text().strip()
        with log.open('a') as f: f.write('open:' + model + '\n')
        result = dict(sessionId='s', configOptions=options())
    elif method == 'session/set_config_option':
        value = msg['params']['value']
        with log.open('a') as f: f.write('set:' + value + '\n')
        if value == 'slow-model' and os.environ.get('OMP_STALL_SLOW') == '1':
            stalled.write_text('stalled')
            continue
        model = value
        persisted.write_text(model)
        result = dict(configOptions=options())
    elif method == 'session/delete':
        result = {{}}
    else:
        continue
    print(json.dumps(dict(jsonrpc='2.0', id=msg['id'], result=result)), flush=True)
"##
    );
    write_test_script(&agent, &script);
    let config = BTreeMap::from([
        ("source".into(), "local".into()),
        ("commandPath".into(), agent.to_string_lossy().into_owned()),
    ]);
    let engine = source
        .factory_for_instance("omp-cancel", Some("omp"), &config)
        .unwrap();

    // Part 1: Cancel a probe mid-discovery after switching to GPT while `slow-model` is in-flight.
    // RestoreGuard + ProbeCancelGuard must restore Claude BEFORE a queued second probe opens OMP.
    let mut stalling = omp_target("omp-cancel");
    stalling.launch = Some(goat2_engine_api::LaunchSpec {
        env: BTreeMap::from([("OMP_STALL_SLOW".into(), "1".into())]),
        ..Default::default()
    });
    let mut probe_fut = Box::pin(engine.probe_instance(&stalling));
    // Poll until fake OMP confirms GPT was set and `slow-model` is in-flight.
    let wait_stalled = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            tokio::select! {
                _ = &mut probe_fut => panic!("stalling probe should not finish before cancellation"),
                // discipline-allow: test-fixed-sleep bounded poll tick waiting for fake child stalled marker
                _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {
                    if stalled.exists() {
                        break;
                    }
                }
            }
        }
    })
    .await;
    assert!(
        wait_stalled.is_ok(),
        "timed out waiting for slow-model stall"
    );
    assert_eq!(
        std::fs::read_to_string(&persisted).unwrap().trim(),
        "openai-codex/gpt-6.3-astra"
    );
    // Drop (cancel) probe 1 mid-discovery, then immediately run probe 2.
    drop(probe_fut);

    // Part 2: Probe 2 with a tight outer deadline (< restore+delete+close reserve) must wait for
    // probe 1's restoration, see Claude as the persisted model on open, and skip switching models.
    let clean = omp_target("omp-cancel");
    let tight_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(11);
    let row = engine
        .probe_instance_within(&clean, tight_deadline)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&persisted).unwrap().trim(),
        "anthropic/claude-opus-5-5"
    );
    let events: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    // Exact order: open(claude) -> set(gpt) -> set(slow-model) -> restore set(claude) -> probe2 open(claude) with NO switches!
    assert_eq!(
        events,
        vec![
            "open:anthropic/claude-opus-5-5",
            "set:openai-codex/gpt-6.3-astra",
            "set:slow-model",
            "set:anthropic/claude-opus-5-5",
            "open:anthropic/claude-opus-5-5",
        ]
    );
    assert_eq!(row.models[0].slug, "anthropic/claude-opus-5-5");

    // Part 3: Verify a probe that waits on the per-instance lock accounts for lock wait against
    // its outer deadline instead of computing a fresh budget after acquiring the lock.
    std::fs::write(&log, "").unwrap();
    let mut held = omp_target("omp-cancel");
    held.launch = Some(goat2_engine_api::LaunchSpec {
        env: BTreeMap::from([("OMP_HOLD_GATE".into(), "1".into())]),
        ..Default::default()
    });
    let engine1 = Arc::clone(&engine);
    let first = tokio::spawn(async move { engine1.probe_instance(&held).await });
    let waited = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !probe1_ready.exists() {
            // discipline-allow: test-fixed-sleep bounded poll tick waiting for fake child ready marker
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "timed out waiting for probe 1 to hold turn");

    // Start probe 2 while probe 1 holds the lock, with an outer deadline that leaves < 12s after
    // probe 1 releases.
    let engine2 = Arc::clone(&engine);
    let second_target = omp_target("omp-cancel");
    let second_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(11);
    let second = tokio::spawn(async move {
        engine2
            .probe_instance_within(&second_target, second_deadline)
            .await
    });
    // Yield so probe 2 starts waiting on `turn`, then release probe 1.
    tokio::task::yield_now().await;
    std::fs::write(&probe1_release, "go").unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    // Probe 2 had no discovery budget left after waiting on the lock, so it opened cleanly
    // without switching away from Claude.
    let lock_wait_events: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lock_wait_events.last().map(String::as_str),
        Some("open:anthropic/claude-opus-5-5"),
        "probe 2 must not switch models when outer deadline has no reserve left: {lock_wait_events:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&persisted).unwrap().trim(),
        "anthropic/claude-opus-5-5"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn local_presets_and_custom_local_acp_commands_wire_end_to_end() {
    // 1. Built-in presets map cleanly via registry_agent_settings and *_from_config.
    let omp = registry_agent_settings("omp");
    assert_eq!(omp.source, Source::Local);
    assert_eq!(omp.command_path, "omp");
    assert_eq!(omp.command_args, ["acp", "--approval-mode", "always-ask"]);

    let minimax = registry_agent_settings_from_config(
        Some("minimax-code"),
        &BTreeMap::from([("readMiniMaxCodeQuota".to_owned(), "true".to_owned())]),
    );
    assert_eq!(minimax.source, Source::Local);
    assert_eq!(minimax.command_path, "mcode");
    assert_eq!(minimax.command_args, ["acp"]);
    assert!(minimax.is_minimax_code());
    assert!(minimax.read_mini_max_code_quota);

    // 2. Custom local ACP command (no acpAgentId) resolves and probes end-to-end without network.
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("custom-local-acp");
    write_test_script(
        &agent,
        r#"#!/usr/bin/env python3
import json, sys

if sys.argv[1:] != ["acp", "--mode", "fast"]:
    sys.exit(2)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    if method == "initialize":
        result = {
            "protocolVersion": 1,
            "agentCapabilities": {},
            "agentInfo": {"name": "custom", "version": "0.1.0"},
            "authMethods": [],
        }
    elif method == "session/new":
        result = {"sessionId": "local-s1"}
    elif method == "session/delete":
        result = {}
    else:
        continue
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
    sys.stdout.flush()
"#,
    );

    let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
    let config = BTreeMap::from([
        ("source".to_owned(), "local".to_owned()),
        (
            "commandPath".to_owned(),
            agent.to_string_lossy().into_owned(),
        ),
        ("commandArgs".to_owned(), "acp --mode fast".to_owned()),
        ("authMethodId".to_owned(), "local-auth".to_owned()),
        ("distribution".to_owned(), "binary".to_owned()),
    ]);
    let parsed = registry_agent_settings_from_config(None, &config);
    assert_eq!(parsed.source, Source::Local);
    assert_eq!(parsed.command_args, ["acp", "--mode", "fast"]);
    assert_eq!(parsed.auth_method_id, "local-auth");
    assert_eq!(parsed.distribution, DistributionPreference::Binary);

    let engine = source
        .factory_for_instance("my-local", None, &config)
        .expect("local engine");
    let target = ProviderTarget {
        instance_id: "my-local".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let probed = engine.probe_instance(&target).await.unwrap();
    assert!(probed.installed, "{probed:?}");
    assert_eq!(probed.status, ServerProviderState::Ready, "{probed:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn listed_session_pages_stay_with_their_instance_and_launch() {
    let dir = tempfile::tempdir().unwrap();
    let python = std::process::Command::new("sh")
        .args(["-c", "command -v python3"])
        .output()
        .unwrap();
    let python = String::from_utf8(python.stdout).unwrap();
    let agent = dir.path().join("listing-acp");
    // Lists 300 sessions named after its --name; any cursor it did not hand out is an error.
    write_test_script(
        &agent,
        &format!(
            r#"#!{python}
import json, sys
name = sys.argv[sys.argv.index("--name") + 1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    reply = {{"jsonrpc": "2.0", "id": req_id}}
    if method == "initialize":
        reply["result"] = {{"protocolVersion": 1, "agentCapabilities": {{"sessionCapabilities": {{"list": {{}}}}}}, "authMethods": []}}
    elif method == "session/list":
        if (msg.get("params") or {{}}).get("cursor") is None:
            reply["result"] = {{"sessions": [{{"sessionId": "%s-%d" % (name, i), "cwd": msg["params"]["cwd"]}} for i in range(300)]}}
        else:
            reply["error"] = {{"code": -32602, "message": "unknown cursor"}}
    else:
        reply["result"] = {{}}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#,
            python = python.trim()
        ),
    );
    let config = |name: &str| {
        BTreeMap::from([
            ("source".to_owned(), "local".to_owned()),
            (
                "commandPath".to_owned(),
                agent.to_string_lossy().into_owned(),
            ),
            ("commandArgs".to_owned(), format!("acp --name {name}")),
        ])
    };
    let target = |id: &str| ProviderTarget {
        instance_id: id.into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
    let engine = source
        .factory_for_instance("inst-a", None, &config("a"))
        .expect("local engine");
    source.factory_for_instance("inst-b", None, &config("b"));
    let cwd = dir.path();

    let page = engine
        .list_sessions(&target("inst-a"), cwd, None)
        .await
        .unwrap();
    assert_eq!(page.sessions.len(), 256);
    assert_eq!(page.sessions[0].session_id, "a-0");
    let token = page.next_cursor.unwrap();
    let rest = engine
        .list_sessions(&target("inst-a"), cwd, Some(&token))
        .await
        .unwrap();
    assert_eq!(rest.sessions[0].session_id, "a-256");

    // The same engine serving another instance never reads instance A's pages, even once B
    // holds pages of its own: the token reaches B's agent as a cursor it does not know.
    let first_b = engine
        .list_sessions(&target("inst-b"), cwd, None)
        .await
        .unwrap();
    assert_eq!(first_b.sessions[0].session_id, "b-0");
    assert_ne!(first_b.next_cursor.as_deref(), Some(token.as_str()));
    let other = engine
        .list_sessions(&target("inst-b"), cwd, Some(&token))
        .await;
    assert!(
        matches!(&other, Err(ListSessionsError::Agent(detail)) if detail.contains("unknown cursor")),
        "{other:?}"
    );

    // Instance A under other settings starts over: its old token is not served, even once
    // the new store holds pages.
    source.factory_for_instance("inst-a", None, &config("a2"));
    let restarted = engine
        .list_sessions(&target("inst-a"), cwd, None)
        .await
        .unwrap();
    assert_eq!(restarted.sessions[0].session_id, "a2-0");
    let changed = engine
        .list_sessions(&target("inst-a"), cwd, Some(&token))
        .await;
    assert!(
        matches!(&changed, Err(ListSessionsError::Agent(detail)) if detail.contains("unknown cursor")),
        "{changed:?}"
    );

    // A deleted instance's pages are forgotten.
    let page = engine
        .list_sessions(&target("inst-b"), cwd, None)
        .await
        .unwrap();
    engine.clear_deleted_instance("inst-b");
    let gone = engine
        .list_sessions(&target("inst-b"), cwd, page.next_cursor.as_deref())
        .await;
    assert!(matches!(gone, Err(ListSessionsError::Agent(_))), "{gone:?}");
}

#[test]
fn checked_row_forwards_minimax_usage_to_sink_and_clears_on_sign_out() {
    use goat2_engine_acp::probe::minimax::UsageWindow;

    #[derive(Default)]
    struct RecordingSink {
        epoch: u64,
        recorded: Mutex<Vec<(u64, goat2_contracts::ProviderUsageSnapshot)>>,
        cleared: Mutex<Vec<(String, u64)>>,
    }
    impl RegistryUsageSink for RecordingSink {
        fn usage_epoch(&self, _instance_id: &str) -> u64 {
            self.epoch
        }
        fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot) {
            self.recorded.lock().unwrap().push((epoch, usage));
        }
        fn clear(&self, instance_id: &str, epoch: u64) {
            self.cleared
                .lock()
                .unwrap()
                .push((instance_id.to_owned(), epoch));
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
    let sink = Arc::new(RecordingSink {
        epoch: 7,
        ..Default::default()
    });
    source.set_usage_sink(sink.clone());

    let engine = source.factory("minimax-code");
    let settings = RegistrySettings {
        source: Source::Local,
        command_path: "mcode".into(),
        command_args: vec!["acp".into()],
        read_mini_max_code_quota: true,
        ..RegistrySettings::default()
    };
    let target = ProviderTarget {
        instance_id: "acpRegistry_minimax_code".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let base_provider = ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".into()),
        installed_version: None,
        cli: None,
        binary_path: Some("/usr/local/bin/mcode".into()),
        status: ServerProviderState::Ready,
        auth: goat2_contracts::ServerProviderAuth {
            can_logout: Some(false),
            ..goat2_contracts::ServerProviderAuth::with_status(
                ServerProviderAuthStatus::Authenticated,
            )
        },
        models: Vec::new(),
        provider_sources: None,
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-11-30T00:00:00Z".into(),
        message: None,
    };

    // 1. Reading forwards snapshot with converted windows to the usage sink.
    let reading = RegistryStatus {
        provider: base_provider.clone(),
        inspection: ProbeInspection::Ready {
            version: Some("1.0.0".into()),
        },
        probe: None,
        error: None,
        usage: Some(QuotaReading::Reading(UsageLimits {
            checked_at: "2026-11-30T00:00:01Z".into(),
            windows: vec![
                UsageWindow {
                    id: "5h".into(),
                    kind: "session".into(),
                    label: "5h window".into(),
                    used_percent: 42.5,
                    window_duration_mins: 300,
                    resets_at: Some("2026-11-30T05:00:00Z".into()),
                },
                UsageWindow {
                    id: "weekly".into(),
                    kind: "weekly".into(),
                    label: "Weekly".into(),
                    used_percent: 12.0,
                    window_duration_mins: 10080,
                    resets_at: None,
                },
            ],
        })),
    };
    let _ = engine.checked_row(&source.inner, &settings, &target, reading, None, 7);
    {
        let recorded = sink.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, 7);
        assert_eq!(
            recorded[0].1.provider_instance_id.as_str(),
            "acpRegistry_minimax_code"
        );
        assert_eq!(recorded[0].1.checked_at, "2026-11-30T00:00:01Z");
        assert_eq!(recorded[0].1.windows.len(), 2);
        assert_eq!(
            recorded[0].1.windows[0].kind,
            goat2_contracts::UsageWindowKind::Session
        );
        assert_eq!(recorded[0].1.windows[0].used_percent, 42.5);
        assert_eq!(recorded[0].1.windows[0].window_duration_mins, Some(300));
        assert_eq!(
            recorded[0].1.windows[1].kind,
            goat2_contracts::UsageWindowKind::Weekly
        );
    }

    // 2. KeepLast neither records nor clears.
    let keep_last = RegistryStatus {
        provider: base_provider.clone(),
        inspection: ProbeInspection::Ready {
            version: Some("1.0.0".into()),
        },
        probe: None,
        error: None,
        usage: Some(QuotaReading::KeepLast),
    };
    let _ = engine.checked_row(&source.inner, &settings, &target, keep_last, None, 7);
    assert_eq!(sink.recorded.lock().unwrap().len(), 1);
    assert!(sink.cleared.lock().unwrap().is_empty());

    // 3. SignedOut clears usage for that instance with the captured epoch.
    let signed_out = RegistryStatus {
        provider: base_provider,
        inspection: ProbeInspection::Ready {
            version: Some("1.0.0".into()),
        },
        probe: None,
        error: None,
        usage: Some(QuotaReading::SignedOut),
    };
    let _ = engine.checked_row(&source.inner, &settings, &target, signed_out, None, 7);
    assert_eq!(
        sink.cleared.lock().unwrap().as_slice(),
        [("acpRegistry_minimax_code".to_owned(), 7)]
    );
}

#[test]
fn grok_factory_dual_slot_toggle_persists_both_slots_and_marks_idle_stale() {
    use goat2_engine_api::ProgramStatus;

    let dir = tempfile::tempdir().unwrap();
    let factory = grok_factory(dir.path(), Some(Path::new("/opt/grok-unified/grok")));
    let auth = factory.flavor().grok_auth().expect("grok auth");

    // Persist independent credentials in both isolated slots.
    auth.slots()
        .save_slot_record(
            GrokAuthSlot::Unified,
            "grok",
            Some("Unified Plan".into()),
            Some("u@example.com".into()),
        )
        .unwrap();
    auth.slots()
        .save_slot_record(
            GrokAuthSlot::LegacySub,
            "grok",
            Some("Legacy Grok Sub".into()),
            Some("l@example.com".into()),
        )
        .unwrap();

    let target = ProviderTarget {
        instance_id: "grok".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let spec = SessionSpec {
        host_generation: 0,
        process_generation: 0,
        instance: Some(target.clone()),
        ..SessionSpec::new(
            "thr-grok-host".into(),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "grok".into(),
                    model: "grok-build".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            goat2_engine_api::McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    };

    // Initial config: Slot A (Unified), Private Inference off.
    update_grok_config(dir.path(), "grok", &BTreeMap::new());
    let scoped_a = factory.for_target(Some(&target)).unwrap();
    let cmd_a = scoped_a.flavor().launch(&spec).unwrap();
    assert_eq!(cmd_a.program, PathBuf::from("/opt/grok-unified/grok"));
    assert!(
        cmd_a.env.contains(&(
            "GROK_HOME".to_owned(),
            dir.path()
                .join("auth")
                .join("grok-unified")
                .to_string_lossy()
                .into_owned()
        ))
    );
    assert!(!scoped_a.flavor().is_private_inference());
    let monitor_a = scoped_a
        .flavor()
        .session_program_status_check(&spec)
        .expect("slot staleness monitor");
    assert_eq!(monitor_a(), ProgramStatus::Current);

    // Toggle ON legacy Grok subscription + custom legacy binary + Private Inference.
    let legacy_cfg = BTreeMap::from([
        (
            crate::providers::settings::GROK_LEGACY_SUB.to_owned(),
            "true".to_owned(),
        ),
        (
            crate::providers::settings::GROK_LEGACY_BINARY_PATH.to_owned(),
            "/opt/grok-legacy/grok".to_owned(),
        ),
        (
            crate::providers::settings::GROK_PRIVATE_INFERENCE.to_owned(),
            "true".to_owned(),
        ),
    ]);
    update_grok_config(dir.path(), "grok", &legacy_cfg);

    // Existing Slot A session is marked Stale for idle recycling while in-flight turns stay pinned.
    assert_eq!(monitor_a(), ProgramStatus::Stale);

    let scoped_b = factory.for_target(Some(&target)).unwrap();
    let cmd_b = scoped_b.flavor().launch(&spec).unwrap();
    assert_eq!(cmd_b.program, PathBuf::from("/opt/grok-legacy/grok"));
    assert!(
        cmd_b.env.contains(&(
            "GROK_HOME".to_owned(),
            dir.path()
                .join("auth")
                .join("grok-legacy-sub")
                .to_string_lossy()
                .into_owned()
        ))
    );
    assert!(scoped_b.flavor().is_private_inference());

    // Switching back to Unified preserves BOTH slots with zero re-login.
    update_grok_config(dir.path(), "grok", &BTreeMap::new());
    let dual = auth.dual_slot_status("grok");
    assert!(dual.unified.signed_in);
    assert!(dual.legacy_sub.signed_in);
    remove_grok_config(dir.path(), "grok");
}

#[test]
fn antigravity_system_login_toggle_updates_launch_env_and_marks_live_sessions_stale() {
    use goat2_engine_acp::agents::antigravity_auth::AntigravityCredentialStorage;
    use goat2_engine_api::ProgramStatus;

    let dir = tempfile::tempdir().unwrap();
    let user_home = dir.path().join("home");
    let real_data_dir = user_home.join(".goat2");
    std::fs::create_dir_all(&real_data_dir).unwrap();

    // Fresh ~/.goat2 defaults to SystemCli; scratch tempdirs default to IsolatedProfile.
    assert!(default_antigravity_uses_system_login(
        &real_data_dir,
        Some(&user_home)
    ));
    assert!(!default_antigravity_uses_system_login(
        dir.path(),
        Some(&user_home)
    ));

    // Existing isolated GOAT OAuth token preserves IsolatedProfile on upgrade unless opted in.
    let legacy_data_dir = user_home.join(".goat2-legacy");
    let isolated_tok = instance_directories(&legacy_data_dir, ANTIGRAVITY)
        .profile
        .join("antigravity-acp")
        .join("antigravity-oauth-token");
    std::fs::create_dir_all(isolated_tok.parent().unwrap()).unwrap();
    std::fs::write(&isolated_tok, r#"{"access_token":"existing"}"#).unwrap();
    assert!(!default_antigravity_uses_system_login(
        &legacy_data_dir,
        Some(&user_home)
    ));
    let explicit_on = BTreeMap::from([(
        crate::providers::settings::USE_SYSTEM_LOGIN.to_owned(),
        "true".to_owned(),
    )]);
    assert!(antigravity_uses_system_login_with_home(
        &legacy_data_dir,
        Some(&user_home),
        &explicit_on
    ));

    // Toggle useSystemLogin live on a factory: existing session monitor flips Stale and next
    // launch drops AGY_CLI_FORCE_FILE_TOKEN_STORAGE.
    let factory = antigravity_factory(dir.path(), Some(Path::new("/usr/local/bin/agy")));
    let target = ProviderTarget {
        instance_id: "antigravity".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let spec = SessionSpec {
        host_generation: 0,
        process_generation: 0,
        instance: Some(target.clone()),
        ..SessionSpec::new(
            "thr-agy-host".into(),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "antigravity".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "antigravity".into(),
                    model: "antigravity-default".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            goat2_engine_api::McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    };
    let scoped_isolated = factory.for_target(Some(&target)).unwrap();
    assert_eq!(
        scoped_isolated.flavor().antigravity_credential_storage(),
        AntigravityCredentialStorage::IsolatedProfile
    );
    let cmd_isolated = scoped_isolated.flavor().launch(&spec).unwrap();
    assert!(
        cmd_isolated
            .env
            .iter()
            .any(|(k, v)| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" && v == "1")
    );
    let monitor = scoped_isolated
        .flavor()
        .session_program_status_check(&spec)
        .expect("antigravity staleness monitor");
    assert_eq!(monitor(), ProgramStatus::Current);

    update_antigravity_auth(dir.path(), "antigravity", &explicit_on);
    assert_eq!(monitor(), ProgramStatus::Stale);

    let scoped_system = factory.for_target(Some(&target)).unwrap();
    assert_eq!(
        scoped_system.flavor().antigravity_credential_storage(),
        AntigravityCredentialStorage::SystemCli
    );
    let cmd_system = scoped_system.flavor().launch(&spec).unwrap();
    assert!(
        !cmd_system
            .env
            .iter()
            .any(|(k, _)| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
    );
    assert!(!cmd_system.env.iter().any(|(k, _)| k == "SSH_CONNECTION"));

    // Added instance always stays IsolatedProfile even if global default is SystemCli.
    let extra_home = dir.path().join("extra-home");
    let extra_target = ProviderTarget {
        instance_id: "antigravity-2".into(),
        launch: None,
        home: Some(extra_home),
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let scoped_extra = factory.for_target(Some(&extra_target)).unwrap();
    assert_eq!(
        scoped_extra.flavor().antigravity_credential_storage(),
        AntigravityCredentialStorage::IsolatedProfile
    );
    remove_antigravity_auth(dir.path(), "antigravity", None);
}

#[test]
fn default_antigravity_storage_choice_persists_across_system_token_sync_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let user_home = root.path().join("home");
    let fresh_data_dir = user_home.join(".goat2-dev");
    std::fs::create_dir_all(&fresh_data_dir).unwrap();

    // Fresh home install selects SystemCli and persists the one-time choice.
    assert!(default_antigravity_uses_system_login(
        &fresh_data_dir,
        Some(&user_home)
    ));
    // Copying a file-backed system CLI token into the profile must NOT flip it back to Isolated.
    let profile_acp = antigravity_profile(&fresh_data_dir).join("antigravity-acp");
    std::fs::create_dir_all(&profile_acp).unwrap();
    let system_cli_dir = user_home.join(".gemini").join("antigravity-cli");
    std::fs::create_dir_all(&system_cli_dir).unwrap();
    std::fs::write(
        system_cli_dir.join("antigravity-oauth-token"),
        r#"{"access_token":"sys-tok"}"#,
    )
    .unwrap();
    assert_eq!(
        goat2_engine_acp::agents::antigravity_auth::sync_system_login_file_into_profile(
            &profile_acp,
            &user_home,
        ),
        Ok(true)
    );
    assert!(profile_acp.join("antigravity-oauth-token").is_file());
    // Repeated resolution & simulated restart still choose SystemCli.
    assert!(default_antigravity_uses_system_login(
        &fresh_data_dir,
        Some(&user_home)
    ));
    assert!(antigravity_uses_system_login_with_home(
        &fresh_data_dir,
        Some(&user_home),
        &BTreeMap::new(),
    ));

    // Existing isolated install persists IsolatedProfile even if the token is later removed on sign-out.
    let legacy_data_dir = user_home.join(".goat2");
    let legacy_acp = antigravity_profile(&legacy_data_dir).join("antigravity-acp");
    std::fs::create_dir_all(&legacy_acp).unwrap();
    let legacy_token = legacy_acp.join("antigravity-oauth-token");
    std::fs::write(&legacy_token, r#"{"access_token":"legacy-tok"}"#).unwrap();
    assert!(!default_antigravity_uses_system_login(
        &legacy_data_dir,
        Some(&user_home)
    ));
    std::fs::remove_file(&legacy_token).unwrap();
    assert!(!default_antigravity_uses_system_login(
        &legacy_data_dir,
        Some(&user_home)
    ));
}

/// Runs a Grok slot sign-in with `script` standing in for `grok`; returns its last phase and
/// whether the slot reads as signed in afterwards.
#[cfg(unix)]
async fn grok_slot_sign_in_with(script: &str) -> (goat2_contracts::ProviderAuthPhase, bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("grok-login-stand-in");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let factory = grok_factory(dir.path(), Some(&bin));
    let target = ProviderTarget {
        instance_id: "grok".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut last = factory
        .auth_start(&target, Some("grok-unified-oauth".into()), tx)
        .await
        .unwrap()
        .phase;
    while let Some(state) = tokio::time::timeout(std::time::Duration::from_secs(20), rx.recv())
        .await
        .expect("the sign-in ends in time")
    {
        last = state.phase;
        if matches!(
            last,
            goat2_contracts::ProviderAuthPhase::Succeeded
                | goat2_contracts::ProviderAuthPhase::Failed
                | goat2_contracts::ProviderAuthPhase::Cancelled
        ) {
            break;
        }
    }
    let auth = factory.flavor().grok_auth().expect("grok auth");
    let signed_in = auth.slot_status(GrokAuthSlot::Unified, "grok").signed_in;
    (last, signed_in)
}

/// `grok login` exiting 0 without saving credentials in the slot is not a sign-in: the flow fails
/// and the slot stays signed out (no record claims otherwise).
#[cfg(unix)]
#[tokio::test]
async fn a_grok_login_that_saves_no_credentials_does_not_sign_the_slot_in() {
    let (phase, signed_in) = grok_slot_sign_in_with("#!/bin/sh\nexit 0\n").await;
    assert_eq!(phase, goat2_contracts::ProviderAuthPhase::Failed);
    assert!(!signed_in);
}

/// The same login that does save credentials where the slot pins them signs the slot in.
#[cfg(unix)]
#[tokio::test]
async fn a_grok_login_that_saves_credentials_signs_the_slot_in() {
    let (phase, signed_in) = grok_slot_sign_in_with(
        "#!/bin/sh\nprintf '{\"access_token\":\"t\"}' > \"$GROK_HOME/auth.json\"\nexit 0\n",
    )
    .await;
    assert_eq!(phase, goat2_contracts::ProviderAuthPhase::Succeeded);
    assert!(signed_in);
}

/// The two registry settings and the host's desktop probe reach the agent's process and its approvals.
#[cfg(unix)]
#[tokio::test]
async fn devin_gets_its_fallback_models_and_yields_the_desktop_to_goat() {
    use goat2_engine_api::{EngineEvent, EngineInput, EngineInputKind, SessionSpec, TurnSettings};
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("devin");
    let seen = dir.path().join("seen");
    write_test_script(
        &agent,
        r#"#!/usr/bin/env python3
import json, os, sys

def send(message):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    sys.stdout.flush()

prompt = None
for line in sys.stdin:
    msg = json.loads(line)
    method, req = msg.get("method"), msg.get("id")
    if method == "initialize":
        send({"id": req, "result": {"protocolVersion": 1, "agentCapabilities": {}, "authMethods": []}})
    elif method == "session/new":
        send({"id": req, "result": {"sessionId": "s"}})
    elif method == "session/prompt":
        prompt = req
        send({"id": 900, "method": "session/request_permission", "params": {"sessionId": "s",
            "toolCall": {"toolCallId": "c", "title": "Tool", "kind": "other",
                "_meta": {"cognition.ai/inferenceToolName": "computer"}, "rawInput": {"action": "key"}},
            "options": [{"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject", "kind": "reject_once"}]}})
    elif method is None and req == 900:
        with open(os.environ["SEEN"], "w") as out:
            json.dump([os.environ.get("DEVIN_REFUSAL_FALLBACK"), msg["result"]["outcome"]], out)
        send({"id": prompt, "result": {"stopReason": "end_turn"}})
    elif req is not None:
        send({"id": req, "result": {}})
"#,
    );
    let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
    source.set_desktop_control_probe(Arc::new(|| true));
    let config = BTreeMap::from(
        [
            ("source", "local"),
            ("commandPath", agent.to_str().unwrap()),
            ("refusalFallbackModels", "model-a,model-b"),
            ("computerUseArbitration", "deny"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    );
    let engine = source
        .factory_for_instance("my-devin", Some("devin"), &config)
        .expect("a factory");
    let selection = goat2_contracts::ModelSelection {
        instance_id: "my-devin".into(),
        model: "default".into(),
        options: None,
    };
    let mode = goat2_contracts::RuntimeMode::FullAccess;
    let mut spec = SessionSpec::new(
        "thread".into(),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "my-devin".into(),
            model_selection: selection.clone(),
            runtime_mode: mode.clone(),
            cwd: dir.path().display().to_string(),
        },
        goat2_engine_api::McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    );
    spec.instance = Some(ProviderTarget {
        instance_id: "my-devin".into(),
        launch: Some(goat2_engine_api::LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([("SEEN".to_owned(), seen.display().to_string())]),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    });
    let mut handle = engine.start(spec).await.expect("start");
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "in-1".into(),
        text: "go".into(),
        attachments: vec![],
    };
    handle
        .session
        .start_turn(vec![input], &TurnSettings::new(selection, mode))
        .await;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while !matches!(
            handle.events.recv().await.expect("an event"),
            EngineEvent::TurnFinished { .. }
        ) {}
    })
    .await
    .expect("the turn ends");
    let seen: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    assert_eq!(
        seen,
        serde_json::json!(["model-a,model-b", {"outcome": "selected", "optionId": "no"}])
    );
    handle.session.shutdown().await;
}

/// Two accounts of one registry agent share an engine; the Plan mode of one is not the other's.
#[test]
fn plan_mode_of_one_account_is_not_shown_on_another() {
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = counting_source(dir.path(), serde_json::json!([]));
    let engine = source.factory("example");
    let settings = registry_agent_settings("example");
    let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1.0.0", "status": "ready", "auth": {"status": "authenticated"},
        "models": [], "checkedAt": "2026-12-29T00:00:00Z"
    }))
    .unwrap();
    let target = |id: &str| ProviderTarget {
        instance_id: id.into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let check = |id: &str, supports_plan_mode: bool| {
        let status = RegistryStatus {
            provider: probe.clone(),
            inspection: ProbeInspection::Ready {
                version: Some("1.0.0".into()),
            },
            probe: Some(goat2_engine_acp::probe::registry::RegistryProbe {
                agent_version: None,
                auth_methods: Vec::new(),
                session_management: Default::default(),
                live: Default::default(),
                commands: Default::default(),
                learned_model_options: Default::default(),
                full_access_note: None,
                supports_plan_mode,
            }),
            error: None,
            usage: None,
        };
        engine.checked_row(&source.inner, &settings, &target(id), status, None, 0);
    };
    check("with-plan", true);
    check("without-plan", false);
    let supports = |id: &str| engine.supports_plan_mode(id, &probe);
    assert!(supports("with-plan"));
    assert!(!supports("without-plan"));
    assert!(!supports("never-checked"));
    let mut failed = probe.clone();
    failed.status = ServerProviderState::Error;
    assert!(!engine.supports_plan_mode("with-plan", &failed));
    // The agent of the other account changed, and the first account was removed.
    check("without-plan", true);
    engine.clear_deleted_instance("with-plan");
    let supports = |id: &str| engine.supports_plan_mode(id, &probe);
    assert!(!supports("with-plan"));
    assert!(supports("without-plan"));
}
