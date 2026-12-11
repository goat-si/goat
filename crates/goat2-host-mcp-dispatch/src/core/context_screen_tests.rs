//! End-to-end host tests for S4-03 (structured composer context records + ScreenBindingHints)
//! and S4-11 (multi-engine `screen_capable` / `screen_approval_identity()` parity).

use crate::HostMcp as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, ComposerContextRecord, InputMode, LogEvent, ModelSelection,
    ScreenRunRequest, ThreadKind,
};
use serde_json::json;

use super::{Host, HostOptions};
use crate::api::{McpHost, WsHost};
use crate::engine::EngineFactory;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

async fn open_host(fake: FakeEngine) -> (Host, Arc<LaneAStore>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let store = Arc::new(store);
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(opts, store.clone(), Arc::new(fake), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, store, dir)
}

fn tab_record(mention_id: &str, tab_id: &str, title: &str) -> ComposerContextRecord {
    ComposerContextRecord::Tab {
        mention_id: mention_id.into(),
        tab_id: tab_id.into(),
        title: Some(title.into()),
        url: Some("https://example.com/app".into()),
        environment_id: None,
        browser_instance_id: None,
    }
}

fn window_record(mention_id: &str, bundle_id: &str, window_id: &str) -> ComposerContextRecord {
    ComposerContextRecord::Window {
        mention_id: mention_id.into(),
        app_bundle_id: bundle_id.into(),
        window_id: window_id.into(),
        app_name: Some("Terminal".into()),
        window_title: Some("goat2".into()),
    }
}

fn start_frame(
    req_id: &str,
    client_request_id: &str,
    text: &str,
    context_records: Option<Vec<ComposerContextRecord>>,
) -> ClientFrame {
    ClientFrame::StartThread {
        attachments: None,
        interaction_mode: None,
        machine: None,
        req_id: req_id.into(),
        client_request_id: client_request_id.into(),
        kind: ThreadKind::User,
        title: Some("Context test".into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-astra".into(),
            options: None,
        }),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some(text.into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
        context_records,
    }
}

#[tokio::test]
async fn context_record_send_input_persists_folds_and_dedupes() {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (host, store, _dir) = open_host(fake.clone()).await;

    // 1. Invalid contextRecords on StartThread are rejected with InvalidRequest BEFORE creating a thread.
    let cards_before = store.cards().len();
    let invalid_records = vec![
        tab_record("dup_1", "tab-a", "A"),
        tab_record("dup_1", "tab-b", "B"),
    ];
    let err = host
        .command(start_frame(
            "r-bad-start",
            "cr-bad-start",
            "hello",
            Some(invalid_records.clone()),
        ))
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::InvalidRequest);
    assert_eq!(err.reason, "invalid_request");
    assert_eq!(
        store.cards().len(),
        cards_before,
        "invalid StartThread must not create a thread"
    );

    // 2. Valid StartThread with contextRecords persists InputAccepted, populates
    // Runtime.screen_binding_hints, and injects <goat_context> without mutating InputAccepted.text.
    let initial_records = vec![tab_record("tab_1", "tab-live-1", "Docs & <API>")];
    let started = host
        .command(start_frame(
            "r-start",
            "cr-start-1",
            "Inspect @tab_1",
            Some(initial_records.clone()),
        ))
        .await
        .unwrap();
    let thread_id = started.thread_id.clone().expect("threadId");

    // Wait for the turn to be started on the fake engine.
    let deadline = Instant::now() + Duration::from_secs(5);
    let turn_texts = loop {
        if let Some(texts) = fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Turn {
                thread_id: tid,
                texts,
                ..
            } if tid == thread_id => Some(texts),
            _ => None,
        }) {
            break texts;
        }
        // discipline-allow: test-wall-clock moved unchanged from goat2-host-core core/context_screen_tests.rs
        assert!(Instant::now() < deadline, "timed out waiting for Turn");
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/context_screen_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    // Stored InputAccepted keeps original text untouched and persists structured context_records.
    let lines = store.read_after(&thread_id, 0).unwrap();
    let accepted = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::InputAccepted(a) if a.client_request_id == "cr-start-1" => Some(a),
            _ => None,
        })
        .expect("InputAccepted");
    assert_eq!(accepted.text, "Inspect @tab_1");
    assert_eq!(accepted.context_records, initial_records);

    // Engine-delivered text includes escaped <goat_context version="1"> prompt block.
    assert_eq!(turn_texts.len(), 1);
    assert!(turn_texts[0].contains("Inspect @tab_1"));
    assert!(turn_texts[0].contains("<goat_context version=\"1\">"));
    assert!(turn_texts[0].contains("tabId=\"tab-live-1\""));
    assert!(turn_texts[0].contains("title=\"Docs &amp; &lt;API&gt;\""));

    // Runtime.screen_binding_hints carries the initial tab hint.
    let rt = host.runtime_of(&thread_id).expect("runtime");
    assert_eq!(
        rt.screen_binding_hints
            .tab_by_mention_id("tab_1")
            .map(|t| t.tab_id.as_str()),
        Some("tab-live-1")
    );

    // 3. Invalid SendInput is rejected with InvalidRequest before appending to log.
    let lines_before = store.read_after(&thread_id, 0).unwrap().len();
    let bad_send = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r-bad-send".into(),
            client_request_id: "cr-bad-send".into(),
            thread_id: thread_id.clone(),
            text: "bad".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: Some(invalid_records),
            model_override: None,
        })
        .await
        .unwrap_err();
    assert_eq!(bad_send.code, AgentSurfaceErrorCode::InvalidRequest);
    assert_eq!(store.read_after(&thread_id, 0).unwrap().len(), lines_before);

    // 4. Steer with valid contextRecords merges new hints into Runtime.screen_binding_hints
    // without overwriting conflicting existing mentionIds, and dedupes properly.
    let steer_records = vec![
        // Conflicting mentionId must NOT overwrite tab_1's authoritative tab-live-1!
        tab_record("tab_1", "tab-hijack", "Hijack"),
        window_record("win_1", "com.apple.Terminal", "77"),
    ];
    let steer_frame =
        |req: &str, records: Option<Vec<ComposerContextRecord>>| ClientFrame::SendInput {
            machine: None,
            req_id: req.into(),
            client_request_id: "cr-steer-1".into(),
            thread_id: thread_id.clone(),
            text: "Also check @win_1".into(),
            mode: InputMode::Steer,
            attachments: None,
            workspace_strategy: None,
            context_records: records,
            model_override: None,
        };
    let steer_res = host
        .command(steer_frame("r-steer-1", Some(steer_records.clone())))
        .await
        .unwrap();
    assert!(steer_res.input_id.is_some());

    // Exact retry dedupes.
    let steer_dup = host
        .command(steer_frame("r-steer-dup", Some(steer_records.clone())))
        .await
        .unwrap();
    assert_eq!(steer_dup.deduped, Some(true));
    assert_eq!(steer_dup.input_id, steer_res.input_id);

    // Retry with same clientRequestId but different contextRecords returns idempotency_conflict.
    let steer_conflict = host
        .command(steer_frame(
            "r-steer-conflict",
            Some(vec![window_record("win_1", "com.apple.Terminal", "99")]),
        ))
        .await
        .unwrap_err();
    assert_eq!(steer_conflict.reason, "idempotency_conflict");

    // Runtime.screen_binding_hints merged win_1 and preserved tab_1's original tab-live-1.
    let rt_after_steer = host.runtime_of(&thread_id).expect("runtime");
    assert_eq!(
        rt_after_steer
            .screen_binding_hints
            .tab_by_mention_id("tab_1")
            .map(|t| t.tab_id.as_str()),
        Some("tab-live-1")
    );
    assert_eq!(
        rt_after_steer
            .screen_binding_hints
            .window_by_mention_id("win_1")
            .map(|w| w.window_id.as_str()),
        Some("77")
    );

    // Steer delivery carried <goat_context> while stored InputAccepted.text stayed raw.
    let steer_texts = fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Steer {
                thread_id: tid,
                texts,
                ..
            } if tid == thread_id => Some(texts),
            _ => None,
        })
        .expect("Steer call");
    assert!(steer_texts[0].contains("Also check @win_1"));
    assert!(steer_texts[0].contains("windowId=\"77\""));
    let steer_accepted = store
        .read_after(&thread_id, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::InputAccepted(a) if a.client_request_id == "cr-steer-1" => Some(a),
            _ => None,
        })
        .expect("steer InputAccepted");
    assert_eq!(steer_accepted.text, "Also check @win_1");
    assert_eq!(steer_accepted.context_records, steer_records);

    // 5. Followup input folds context_records into QueuedInput and EditQueued preserves them.
    let followup_records = vec![ComposerContextRecord::App {
        mention_id: "app_1".into(),
        app_bundle_id: "com.apple.Safari".into(),
        name: Some("Safari".into()),
    }];
    let followup = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "r-fup".into(),
            client_request_id: "cr-fup-1".into(),
            thread_id: thread_id.clone(),
            text: "Queue @app_1".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            context_records: Some(followup_records.clone()),
            model_override: None,
        })
        .await
        .unwrap();
    let followup_id = followup.input_id.expect("followup inputId");
    let fold = store.fold(&thread_id).expect("fold");
    let queued = fold
        .queued_inputs
        .iter()
        .find(|q| q.input_id == followup_id)
        .expect("queued followup");
    assert_eq!(queued.context_records, followup_records);

    host.command(ClientFrame::EditQueued {
        machine: None,
        req_id: "r-edit".into(),
        client_request_id: "cr-edit-1".into(),
        thread_id: thread_id.clone(),
        input_id: followup_id.clone(),
        text: "Edited queue without mention".into(),
    })
    .await
    .unwrap();
    let fold_after_edit = store.fold(&thread_id).expect("fold");
    let queued_after_edit = fold_after_edit
        .queued_inputs
        .iter()
        .find(|q| q.input_id == followup_id)
        .expect("edited queued followup");
    assert_eq!(queued_after_edit.text, "Edited queue without mention");
    assert!(queued_after_edit.context_records.is_empty());

    // 6. RebuiltInput dedupe matching includes context_records (simulating post-restart rebuild).
    let rebuilt = super::commands::DedupeEntry {
        args: None,
        rebuilt: Some(super::commands::RebuiltInput {
            thread_id: thread_id.clone(),
            text: "Inspect @tab_1".into(),
            attachments: Vec::new(),
            context_records: initial_records.clone(),
            first_input: true,
            project_id: None,
            model_override: None,
        }),
        reply: Ok(Default::default()),
        rerun: false,
    };
    let dummy = json!(null);
    assert!(rebuilt.matches(
        &start_frame("r1", "cr-start-1", "Inspect @tab_1", Some(initial_records)),
        &dummy,
    ));
    assert!(!rebuilt.matches(
        &start_frame("r2", "cr-start-1", "Inspect @tab_1", None),
        &dummy,
    ));

    host.shutdown().await;
}

#[tokio::test]
async fn screen_capable_multi_engine_parity() {
    // 1. All 11 built-in engine factories report screen_approval_identity() == true.
    let dir = tempfile::tempdir().unwrap();
    let registry = crate::engine::acp::RegistrySource::new(dir.path()).unwrap();
    // Both registrations of Cursor, OpenCode and Muse: native (the default) and the engine helper
    // (each switch `0`), whatever this process's environment says.
    let helper = || {
        Some(goat2_engine_sdk::HelperLaunch::new(
            "node",
            "/opt/engine-helper/dist/main.js",
        ))
    };
    use crate::engine::sdk::{NativeEngines, sdk_factories_native};
    let sdk = sdk_factories_native(dir.path(), helper(), NativeEngines::ALL);
    let helper_sdk = sdk_factories_native(dir.path(), helper(), NativeEngines::NONE);
    // Native Cursor has no screen approval identity yet (the ACP flavor default, P2-B
    // docs/gaps/acp-screen-identity.md), which is one reason a host keeps Cursor on the engine helper
    // by default (goat2-host-engines engine::sdk::host_selection). Flip this with that checklist item.
    assert!(!sdk["cursor"].screen_approval_identity());
    let factories: Vec<(&str, Arc<dyn EngineFactory>)> = vec![
        ("pi", sdk["pi"].clone()),
        ("omo", sdk["omo"].clone()),
        ("opencode", sdk["opencode"].clone()),
        ("muse", sdk["muse"].clone()),
        ("cursor (helper)", helper_sdk["cursor"].clone()),
        ("opencode (helper)", helper_sdk["opencode"].clone()),
        ("muse (helper)", helper_sdk["muse"].clone()),
        (
            "fx",
            Arc::new(crate::engine::acp::fx_factory(dir.path(), None)),
        ),
        ("acpRegistry", registry.factory("example-agent")),
        (
            "codex",
            Arc::new(crate::engine::codex::codex_factory(dir.path(), None)),
        ),
        (
            "claudeAgent",
            Arc::new(crate::engine::claude::claude_factory(dir.path(), None)),
        ),
        (
            "antigravity",
            Arc::new(crate::engine::acp::antigravity_factory(dir.path(), None)),
        ),
        (
            "grok",
            Arc::new(crate::engine::acp::grok_factory(dir.path(), None)),
        ),
    ];
    for (name, factory) in factories {
        assert!(
            factory.screen_approval_identity(),
            "{name} must report screen_approval_identity() == true"
        );
    }

    // 2. An untrusted FakeEngine (screen_approval_identity == false) is denied goat_screen_run
    // with `screen_engine_not_ready`.
    let untrusted_fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
    .with_screen_approval_identity(false);
    let (untrusted_host, _, _dir_u) = open_host(untrusted_fake.clone()).await;
    let untrusted_thread = untrusted_host
        .command(start_frame("r-u", "cr-u", "run screen", None))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let untrusted_token = wait_start_token(&untrusted_fake, &untrusted_thread).await;
    wait_active_run(&untrusted_host, &untrusted_thread).await;

    let untrusted_grant = untrusted_host
        .mcp()
        .grant(&untrusted_token)
        .expect("untrusted grant");
    assert!(!untrusted_grant.screen_capable);
    let untrusted_caller = untrusted_host
        .mcp()
        .caller(&untrusted_grant)
        .await
        .expect("caller");
    let denied = untrusted_host
        .mcp()
        .screen_run(
            &untrusted_caller,
            ScreenRunRequest {
                code: "return 42".into(),
                title: None,
                reset: None,
                limits: None,
                invocation_token: None,
            },
            untrusted_grant.screen_capable,
        )
        .await;
    match denied {
        crate::api::SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "screen_engine_not_ready");
        }
        other => panic!("expected screen_engine_not_ready error, got {other:?}"),
    }
    untrusted_host.shutdown().await;

    // 3. A trusted FakeEngine (default screen_approval_identity == true) receives a
    // screen_capable MCP grant and executes goat_screen_run successfully.
    crate::screen::test_support::ensure_helper();
    let trusted_fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (trusted_host, _, _dir_t) = open_host(trusted_fake.clone()).await;
    let trusted_thread = trusted_host
        .command(start_frame("r-t", "cr-t", "run screen", None))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let trusted_token = wait_start_token(&trusted_fake, &trusted_thread).await;
    wait_active_run(&trusted_host, &trusted_thread).await;

    let trusted_grant = trusted_host
        .mcp()
        .grant(&trusted_token)
        .expect("trusted grant");
    assert!(trusted_grant.screen_capable);
    let trusted_caller = trusted_host
        .mcp()
        .caller(&trusted_grant)
        .await
        .expect("caller");
    let allowed = trusted_host
        .mcp()
        .screen_run(
            &trusted_caller,
            ScreenRunRequest {
                code: "return 42".into(),
                title: None,
                reset: None,
                limits: None,
                invocation_token: None,
            },
            trusted_grant.screen_capable,
        )
        .await;
    match allowed {
        crate::api::SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], json!("completed"));
            assert_eq!(value["value"], json!(42));
        }
        other => panic!("expected ok screen_run result, got {other:?}"),
    }
    trusted_host.shutdown().await;
}

async fn wait_start_token(fake: &FakeEngine, thread_id: &goat2_contracts::ThreadId) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(token) = fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Start {
                thread_id: tid,
                mcp_token,
                ..
            } if tid == *thread_id => Some(mcp_token),
            _ => None,
        }) {
            return token;
        }
        // discipline-allow: test-wall-clock moved unchanged from goat2-host-core core/context_screen_tests.rs
        assert!(Instant::now() < deadline, "timed out waiting for Start");
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/context_screen_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_active_run(host: &Host, thread_id: &goat2_contracts::ThreadId) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if host
            .runtime_of(thread_id)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for active_run"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/context_screen_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
