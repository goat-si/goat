//! Codex hooks Codex refused for missing trust become one session-scoped notice
//! (engine/hook_trust.rs): the person sees it in the dock and the Decision Inbox, answering it
//! never grants trust, and a trust write made through `codex_hooks` `update` closes it.
#![cfg(unix)]

use goat2_contracts::{
    ApprovalDecision, CodexHookStateUpdate, EngineConfig, EngineDriver, InputId, ModelSelection,
    ProviderInstanceId, ProviderRequestKind, RequestKind, RequestOutcome, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint,
    ProviderTarget, RequestAnswer, SessionSpec, TurnSettings, TurnStartResult,
};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys, time

root = os.path.dirname(os.path.abspath(__file__))
marker = os.path.join(root, "trusted")
HASH = "sha256:decl/sha256:content-v2"

def hook(event, status):
    return {
        "key": "codexclaw@codexclaw:hooks\\%s.json:%s:0:0" % (event, event), "eventName": event,
        "handlerType": "command", "command": "node cli.js hook " + event, "async": False,
        "matcher": None, "timeoutSec": 15, "statusMessage": None, "additionalContextLimit": None,
        "sourcePath": os.path.join(root, "plugins", event + ".json"), "source": "plugin",
        "pluginId": "codexclaw@codexclaw", "environmentId": None, "displayOrder": 1,
        "enabled": True, "isManaged": False, "currentHash": HASH, "trustStatus": status}

def hooks(turn):
    status = "trusted" if os.path.exists(marker) else "modified"
    listed = [hook("stop", status)]
    # From the third turn on the plugin also brings a new hook: a different pending set.
    if turn >= 3:
        listed.append(hook("sessionStart", "trusted" if os.path.exists(marker) else "untrusted"))
    return [{"cwd": root, "hooks": listed, "warnings": [], "errors": []}]

def list_count():
    try:
        with open(os.path.join(root, "lists")) as f:
            return len(f.read().splitlines())
    except FileNotFoundError:
        return 0

def send(obj):
    print(json.dumps(obj), flush=True)

turn = 0
for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "codex/0.178.0"}})
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "ct-1", "status": {"type": "idle"}}}})
    elif method == "hooks/list":
        number = list_count() + 1
        with open(os.path.join(root, "lists"), "a") as f:
            f.write(json.dumps(msg.get("params")) + "\n")
        # The answer is taken now; the test can hold it back (block-at) to land a write meanwhile.
        data = hooks(turn)
        block_at = os.path.join(root, "block-at")
        if os.path.exists(block_at) and open(block_at).read().strip() == str(number):
            open(os.path.join(root, "blocked"), "w").close()
            for _ in range(2000):
                if os.path.exists(os.path.join(root, "release")):
                    break
                time.sleep(0.005)  # discipline-allow: test-fixed-sleep bounded poll for the release marker the test writes, not a deadline
        send({"jsonrpc": "2.0", "id": rid, "result": {"data": data}})
    elif method == "config/batchWrite":
        open(marker, "w").close()
        send({"jsonrpc": "2.0", "id": rid, "result": {"status": "ok", "version": "v2"}})
    elif method == "turn/start":
        turn += 1
        tid = "turn-%d" % turn
        send({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": tid, "status": "inProgress"}}})
        send({"jsonrpc": "2.0", "method": "turn/started", "params": {"threadId": "ct-1", "turn": {"id": tid, "status": "inProgress"}}})
        for event in ["sessionStart", "stop"]:
            send({"jsonrpc": "2.0", "method": "hook/completed", "params": {"threadId": "ct-1", "turnId": tid, "run": {"id": "hk-" + event, "eventName": event, "status": "failed", "entries": [{"kind": "error", "text": "plugin contents changed; hook approval required"}]}}})
        send({"jsonrpc": "2.0", "method": "item/completed", "params": {"threadId": "ct-1", "turnId": tid, "item": {"type": "agentMessage", "id": "msg-" + tid, "text": "done"}}})
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "ct-1", "turn": {"id": tid, "status": "completed"}}})
    elif rid is not None:
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
"#;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "goat2-codex-hook-notice-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).expect("scratch");
    dir
}

fn factory(root: &Path) -> CodexEngineFactory {
    use std::os::unix::fs::PermissionsExt;
    let program = root.join("fake-codex");
    std::fs::write(&program, FAKE).expect("fake codex");
    let mut perms = std::fs::metadata(&program).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&program, perms).expect("chmod");
    CodexEngineFactory::new(CodexEngineOptions {
        program,
        env_set: vec![("CODEX_HOME".into(), root.join("home").into_os_string())],
        kill_grace: Duration::from_millis(500),
        ..CodexEngineOptions::default()
    })
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-6.1-terra".into(),
        options: None,
    }
}

fn spec(root: &Path) -> SessionSpec {
    SessionSpec::new(
        ThreadId::from("thr-hook-notice"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: selection(),
            cwd: root.display().to_string(),
            runtime_mode: RuntimeMode::FullAccess,
        },
        McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "test-bearer-token-hook-notice".into(),
        },
    )
}

fn target() -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

async fn run_turn(handle: &mut EngineHandle, id: &str) {
    let started = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::classify_input(&EngineDriver::Codex, "hello", false),
                input_id: InputId::new(id),
                text: "hello".into(),
                attachments: Vec::new(),
            }],
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
}

/// The next event matching `pick`, within a bound that only guards against a hang.
async fn next_matching<T>(
    handle: &mut EngineHandle,
    mut pick: impl FnMut(EngineEvent) -> Option<T>,
) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let event = tokio::time::timeout_at(deadline, handle.events.recv())
            .await
            .expect("event before the guard deadline")
            .expect("engine events open");
        if let Some(found) = pick(event) {
            return found;
        }
    }
}

struct Opened {
    key: String,
    summary: String,
    /// The turn finished before the notice opened.
    finished: bool,
}

async fn next_notice(handle: &mut EngineHandle) -> Opened {
    let mut finished = false;
    next_matching(handle, |event| match event {
        EngineEvent::TurnFinished { .. } => {
            finished = true;
            None
        }
        EngineEvent::SessionRequestOpened {
            key,
            kind,
            summary,
            item,
            ..
        } => {
            assert_eq!(kind, RequestKind::Approval);
            let item = item.expect("waiting item");
            let TurnItemBody::ApprovalRequest {
                request_kind,
                options,
                ..
            } = item.body
            else {
                panic!("approval_request item expected");
            };
            assert_eq!(request_kind, ProviderRequestKind::CodexHooks);
            let options = options.expect("options");
            assert_eq!(options.len(), 1, "only Not now: {options:?}");
            assert_eq!(options[0].decision, ApprovalDecision::Decline);
            Some(Opened {
                key,
                summary,
                finished,
            })
        }
        _ => None,
    })
    .await
}

fn answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

fn list_count(root: &Path) -> usize {
    std::fs::read_to_string(root.join("lists"))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

#[tokio::test]
async fn approval_failure_opens_one_notice_that_never_grants_trust() {
    let root = scratch("decline");
    let factory = factory(&root);
    let mut handle = factory.start(spec(&root)).await.expect("start");
    run_turn(&mut handle, "u-1").await;
    let opened = next_notice(&mut handle).await;
    assert!(
        opened.summary.starts_with(
            "Codex hooks need approval: 1 hook from plugin codexclaw@codexclaw changed"
        ),
        "{}",
        opened.summary
    );
    assert!(opened.key.starts_with("codex:"), "{}", opened.key);
    // The session listed its own hooks once for the two refusals of that turn, by thread.
    let lists = std::fs::read_to_string(root.join("lists")).expect("list log");
    assert_eq!(lists.lines().count(), 1, "{lists}");
    assert!(lists.contains("\"threadId\": \"ct-1\""), "{lists}");

    // Accepting is refused: the notice stays and no trust is written.
    let refused = handle
        .session
        .answer_request(&opened.key, answer(RequestOutcome::Accept))
        .await;
    assert!(
        matches!(refused, Err(EngineError::NotAllowed(_))),
        "{refused:?}"
    );
    assert!(!root.join("trusted").exists());

    // Not now closes it for this session's pending set.
    handle
        .session
        .answer_request(&opened.key, answer(RequestOutcome::Decline))
        .await
        .expect("decline");
    let again = handle
        .session
        .answer_request(&opened.key, answer(RequestOutcome::Decline))
        .await;
    assert!(again.is_err(), "a closed notice takes no answer: {again:?}");

    // The same refusal in the next turn lists again and opens nothing for the declined set; the turn
    // after that brings a new hook, and the first notice after Not now is that changed set (events
    // keep their order, so a reopened declined set would come first).
    if !opened.finished {
        wait_turn_finished(&mut handle).await;
    }
    run_turn(&mut handle, "u-2").await;
    wait_turn_finished(&mut handle).await;
    run_turn(&mut handle, "u-3").await;
    let changed = next_notice(&mut handle).await;
    assert_ne!(changed.key, opened.key);
    assert!(
        changed.summary.starts_with(
            "Codex hooks need approval: 2 hooks from plugin codexclaw@codexclaw changed"
        ),
        "{}",
        changed.summary
    );
    assert!(list_count(&root) >= 3);
    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

async fn wait_turn_finished(handle: &mut EngineHandle) {
    next_matching(handle, |event| {
        matches!(event, EngineEvent::TurnFinished { .. }).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_trust_write_through_codex_hooks_update_closes_the_notice() {
    let root = scratch("approve");
    let factory = factory(&root);
    let mut handle = factory.start(spec(&root)).await.expect("start");
    run_turn(&mut handle, "u-1").await;
    let opened = next_notice(&mut handle).await;

    // The person approves through the codex_hooks update path (a short-lived app-server).
    let cwds = vec![root.display().to_string()];
    let listed = factory
        .list_codex_hooks(&target(), &cwds)
        .await
        .expect("list");
    let updates: Vec<CodexHookStateUpdate> = listed
        .entries
        .iter()
        .flat_map(|entry| entry.hooks.iter())
        .map(|hook| CodexHookStateUpdate {
            hook_id: hook.hook_id.clone(),
            trusted_hash: Some(hook.current_hash.clone()),
            enabled: None,
        })
        .collect();
    assert_eq!(updates.len(), 1);
    factory
        .update_codex_hooks(&target(), &cwds, &updates)
        .await
        .expect("update");
    assert!(root.join("trusted").exists());

    let closed = next_matching(&mut handle, |event| match event {
        EngineEvent::RequestClosed { key } => Some(key),
        _ => None,
    })
    .await;
    assert_eq!(closed, opened.key);
    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_trust_write_during_an_in_flight_list_still_closes_the_notice() {
    let root = scratch("interleave");
    let factory = factory(&root);
    let mut handle = factory.start(spec(&root)).await.expect("start");
    run_turn(&mut handle, "u-1").await;
    let opened = next_notice(&mut handle).await;
    if !opened.finished {
        wait_turn_finished(&mut handle).await;
    }

    // The session's next list takes its (still modified) answer, then is held back.
    let next_list = list_count(&root) + 1;
    std::fs::write(root.join("block-at"), next_list.to_string()).expect("block-at");
    run_turn(&mut handle, "u-2").await;
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    while !root.join("blocked").exists() {
        assert!(
            std::time::Instant::now() < ready_by,
            "the session never listed again"
        );
        tokio::task::yield_now().await;
    }

    // The person approves meanwhile; the write bumps the generation while that list is out.
    let cwds = vec![root.display().to_string()];
    let listed = factory
        .list_codex_hooks(&target(), &cwds)
        .await
        .expect("list");
    let updates: Vec<CodexHookStateUpdate> = listed
        .entries
        .iter()
        .flat_map(|entry| entry.hooks.iter())
        .map(|hook| CodexHookStateUpdate {
            hook_id: hook.hook_id.clone(),
            trusted_hash: Some(hook.current_hash.clone()),
            enabled: None,
        })
        .collect();
    factory
        .update_codex_hooks(&target(), &cwds, &updates)
        .await
        .expect("update");
    std::fs::write(root.join("release"), "").expect("release");

    // The stale answer arrives first; the session lists once more and closes the notice.
    let closed = next_matching(&mut handle, |event| match event {
        EngineEvent::RequestClosed { key } => Some(key),
        _ => None,
    })
    .await;
    assert_eq!(closed, opened.key);
    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}
