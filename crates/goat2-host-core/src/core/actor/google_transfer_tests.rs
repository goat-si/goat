//! Google Workspace AI transfer, through a whole turn: what reaches the engine and what does not.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::api::WsHost;
use crate::core::google_ai_transfer::TransferRefusal;
use crate::core::workspace_taint::WorkspaceSet;
use crate::core::{HostOptions, StartDispatchHook};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

pub(in crate::core) struct Rig {
    _dir: tempfile::TempDir,
    pub(in crate::core) host: Host,
    pub(in crate::core) fake: FakeEngine,
}

fn probe(kind: &str) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(serde_json::json!({
        "installed": true, "version": "1", "status": "ready",
        "auth": {"status": "authenticated", "type": kind, "email": "person@example.com"},
        "models": [], "checkedAt": "2026-12-02T00:00:00Z"
    }))
    .unwrap()
}

pub(in crate::core) async fn rig(hook: Option<StartDispatchHook>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    // Turns stay open until the test ends them.
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_probe(Ok(probe("apiKey")));
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.before_start_dispatch_hook = hook;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    sign_in(&host, "apiKey");
    Rig {
        _dir: dir,
        host,
        fake,
    }
}

pub(crate) fn sign_in(host: &Host, kind: &str) {
    let mut state = host.inner.providers.state.lock().unwrap();
    state.probes.insert("codex".into(), probe(kind));
}

pub(in crate::core) fn thread(
    host: &Host,
    id: &str,
    connectors: &[&str],
    side_chat_of: Option<&ThreadId>,
) -> ThreadId {
    let id = ThreadId::new(id);
    let mut record = crate::test_store::created();
    record.engine.provider_instance_id = "codex".into();
    record.engine.model_selection.instance_id = "codex".into();
    record.engine.cwd = "/tmp".into();
    record.side_chat_of = side_chat_of.cloned();
    record.google_workspace_connectors = Some(connectors.iter().map(|c| (*c).to_owned()).collect());
    host.create(&id, record).unwrap();
    id
}

pub(in crate::core) async fn send(host: &Host, id: &ThreadId, key: &str, mode: &str) {
    let frame = serde_json::json!({
        "type": "send_input", "reqId": key, "clientRequestId": key, "threadId": id,
        "text": format!("text {key}"), "mode": mode
    });
    host.command(serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
}

pub(in crate::core) async fn until(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !done() {
            // discipline-allow: test-fixed-sleep bounded poll (20 s) for the condition
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

fn runs_finished(host: &Host, id: &ThreadId) -> usize {
    host.inner
        .store
        .read_after(id, 0)
        .unwrap()
        .iter()
        .filter(|line| matches!(line.event, LogEvent::RunFinished(_)))
        .count()
}

fn session_starts(fake: &FakeEngine, id: &ThreadId) -> usize {
    let start = |call: &crate::engine::fake::FakeCall| matches!(call, crate::engine::fake::FakeCall::Start { thread_id, .. } if thread_id == id);
    fake.calls().iter().filter(|call| start(call)).count()
}

pub(crate) fn consent(host: &Host, connector: &str, on: bool) {
    let print = host.transfer_fingerprint("codex").expect("fingerprint");
    host.google_ai_transfer_consent(connector, &print, on)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn same_provider_pick_is_checked_before_updating_the_thread() {
    let r = rig(None).await;
    let id = thread(&r.host, "thr_pick", &["google-drive"], None);
    let original = r.host.inner.store.card(&id).unwrap().engine.model_selection;
    let pick = |key: &str| {
        serde_json::from_value(serde_json::json!({
            "type": "change_thread", "reqId": key, "clientRequestId": key, "threadId": id,
            "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-sol"}
        }))
        .unwrap()
    };
    assert_ne!(original.model, "gpt-6.1-sol");
    let error = r.host.command(pick("denied")).await.unwrap_err();
    assert_eq!(error.reason, "google_ai_transfer_consent_required");
    assert_eq!(
        r.host.inner.store.card(&id).unwrap().engine.model_selection,
        original
    );
    assert_eq!(session_starts(&r.fake, &id), 0);

    consent(&r.host, "google-drive", true);
    r.host.command(pick("allowed")).await.unwrap();
    assert_eq!(
        r.host
            .inner
            .store
            .card(&id)
            .unwrap()
            .engine
            .model_selection
            .model,
        "gpt-6.1-sol"
    );
    assert!(r.fake.turn_texts(&id).is_empty());
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ordinary_chat_runs_and_a_workspace_chat_waits_for_consent() {
    let r = rig(None).await;
    let plain = thread(&r.host, "thr_plain", &[], None);
    let data = thread(&r.host, "thr_data", &["gmail"], None);
    send(&r.host, &plain, "p", "followup").await;
    until("the ordinary turn runs", || {
        r.fake.turn_texts(&plain).len() == 1
    })
    .await;

    send(&r.host, &data, "d", "followup").await;
    until("the refused run ends", || {
        runs_finished(&r.host, &data) == 1
    })
    .await;
    assert!(r.fake.turn_attempts().iter().all(|(id, _)| id != &data));
    assert!(r.fake.turn_texts(&data).is_empty());

    // Consent for another connector is not consent for this one.
    let drive = thread(&r.host, "thr_drive", &["gmail", "google-drive"], None);
    consent(&r.host, "gmail", true);
    send(&r.host, &drive, "v", "followup").await;
    until("the drive run ends", || runs_finished(&r.host, &drive) == 1).await;
    assert!(r.fake.turn_texts(&drive).is_empty());

    let allowed = thread(&r.host, "thr_allowed", &["gmail"], None);
    send(&r.host, &allowed, "a", "followup").await;
    until("the allowed turn runs", || {
        r.fake.turn_texts(&allowed).len() == 1
    })
    .await;
    let receiver = r
        .host
        .runtime_of(&allowed)
        .unwrap()
        .transfer_receiver
        .unwrap();
    assert_eq!(receiver.selection.instance_id.as_str(), "codex");
    assert_eq!(receiver.fingerprint, r.host.transfer_fingerprint("codex"));
    r.host.shutdown().await;
}

/// Text a page writes to a voice vendor can quote any chat, so one that may not go there decides.
#[tokio::test(flavor = "multi_thread")]
async fn a_vendor_gets_page_text_only_when_every_chat_may_go_there() {
    let r = rig(None).await;
    let may = || r.host.may_send_any_thread_to_id("codex", true);
    let plain = thread(&r.host, "thr_plain", &[], None);
    assert!(may());
    let before = r.host.workspace_data_changes();
    (r.host)
        .note_workspace_data(&plain, &["gmail".to_owned()].into())
        .unwrap();
    assert!(!may());
    let marked = r.host.workspace_data_changes();
    assert!(marked > before, "a call that was admitted looks again");
    consent(&r.host, "gmail", true);
    assert!(may());
    let agreed = r.host.workspace_data_changes();
    assert!(agreed > marked);
    thread(&r.host, "thr_drive", &["google-drive"], None);
    assert_ne!(
        r.host.workspace_data_changes(),
        agreed,
        "a chat can arrive with data"
    );
    assert!(!may(), "consent for one app is not consent for another");
    r.host.shutdown().await;
}

/// Chats of linked machines have no marks here, so they need consent for every app, also while no machine is linked:
/// one can be linked during a call.
#[tokio::test(flavor = "multi_thread")]
async fn a_vendor_gets_linked_chats_only_with_consent_for_every_app() {
    use goat2_host_ports::connectors::google_ai_transfer::WORKSPACE_CONNECTORS;
    let r = rig(None).await;
    let may = || r.host.may_send_every_workspace_app_to_id("codex");
    assert!(r.host.may_send_any_thread_to_id("codex", true));
    assert!(!may(), "nothing is held here, and still nobody agreed");
    for app in WORKSPACE_CONNECTORS {
        assert!(!may(), "{app} is missing");
        consent(&r.host, app, true);
    }
    assert!(may());
    let agreed = r.host.workspace_data_changes();
    consent(&r.host, "gmail", false);
    assert!(!may());
    assert_ne!(
        r.host.workspace_data_changes(),
        agreed,
        "a running call looks again"
    );
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn consent_withdrawn_after_the_last_check_still_stops_the_turn() {
    let slot: Arc<std::sync::Mutex<Option<Host>>> = Arc::default();
    let in_hook = slot.clone();
    let hook: StartDispatchHook = Arc::new(move |_, _| {
        let host = in_hook.lock().unwrap().clone();
        Box::pin(async move {
            if let Some(host) = host {
                consent(&host, "gmail", false);
            }
        })
    });
    let r = rig(Some(hook)).await;
    consent(&r.host, "gmail", true);
    *slot.lock().unwrap() = Some(r.host.clone());
    let data = thread(&r.host, "thr_data", &["gmail"], None);
    send(&r.host, &data, "d", "followup").await;
    until("the run ends", || runs_finished(&r.host, &data) == 1).await;
    slot.lock().unwrap().take();
    assert!(
        r.fake.turn_texts(&data).is_empty(),
        "nothing reached the engine"
    );
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_side_chat_counts_data_its_parent_received_later() {
    let r = rig(None).await;
    let parent = thread(&r.host, "thr_parent", &[], None);
    let side = thread(&r.host, "thr_side", &[], Some(&parent));
    let gmail: WorkspaceSet = ["gmail".to_owned()].into();
    r.host.note_workspace_data(&parent, &gmail).unwrap();
    send(&r.host, &side, "s", "followup").await;
    until("the refused run ends", || {
        runs_finished(&r.host, &side) == 1
    })
    .await;
    assert!(r.fake.turn_texts(&side).is_empty());
    assert_eq!(
        r.host.workspace_data_of(&side),
        Ok(WorkspaceSet::new()),
        "a refused turn records nothing"
    );
    consent(&r.host, "gmail", true);
    let selection = r
        .host
        .inner
        .store
        .card(&side)
        .unwrap()
        .engine
        .model_selection;
    assert_eq!(r.host.thread_transfer_refusal(&side, &selection), None);
    assert_eq!(r.host.workspace_data_of(&side), Ok(gmail));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_steer_and_a_model_switch_are_checked_too() {
    let r = rig(None).await;
    let id = thread(&r.host, "thr_live", &[], None);
    send(&r.host, &id, "one", "followup").await;
    until("the first turn runs", || r.fake.turn_texts(&id).len() == 1).await;
    until("the run is live", || {
        r.host
            .runtime_of(&id)
            .is_some_and(|rt| rt.active_run.is_some())
    })
    .await;
    // Data arrives while the turn runs, and nothing was consented to.
    r.host
        .note_workspace_data(&id, &["gmail".to_owned()].into())
        .unwrap();
    send(&r.host, &id, "two", "steer").await;
    // discipline-allow: test-fixed-sleep a refused steer leaves no event to wait for
    tokio::time::sleep(Duration::from_millis(300)).await;
    let steered = r.fake.calls().iter().any(|call| {
        matches!(call, crate::engine::fake::FakeCall::Steer { thread_id, .. } if thread_id == &id)
    });
    assert!(!steered, "the steer reached the engine");

    let mut selection = r.host.inner.store.card(&id).unwrap().engine.model_selection;
    selection.model = "another-model".into();
    for defer_if_busy in [false, true] {
        let refused = crate::core::commands::ask(&r.host, &id, |reply| Msg::SwitchProvider {
            selection: selection.clone(),
            defer_if_busy,
            runtime_mode: None,
            follow_up_mode: None,
            reply,
        })
        .await
        .unwrap_err();
        assert_eq!(refused.code, Reason::NotAllowed);
        assert_eq!(
            refused.details,
            Some(serde_json::json!({"googleAiTransfer": "google_ai_transfer_consent_required"}))
        );
        assert_ne!(
            r.host.inner.store.card(&id).unwrap().engine.model_selection,
            selection
        );
        assert_eq!(r.fake.turn_texts(&id).len(), 1);
    }
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connector_call_asks_about_the_model_the_session_really_runs() {
    let r = rig(None).await;
    let gmail: WorkspaceSet = ["gmail".to_owned()].into();
    let id = thread(&r.host, "thr_call", &[], None);
    let ask = |record| r.host.running_model_refusal(&id, &gmail, record);
    assert_eq!(ask(true), Some(TransferRefusal::Unavailable), "no session");

    send(&r.host, &id, "one", "followup").await;
    until("the turn runs", || r.fake.turn_texts(&id).len() == 1).await;
    assert!(matches!(
        ask(true),
        Some(TransferRefusal::ConsentRequired { .. })
    ));
    assert_eq!(r.host.workspace_data_of(&id), Ok(WorkspaceSet::new()));

    consent(&r.host, "gmail", true);
    assert_eq!(ask(false), None);
    assert_eq!(
        r.host.workspace_data_of(&id),
        Ok(WorkspaceSet::new()),
        "a check alone records nothing"
    );
    assert_eq!(ask(true), None);
    assert_eq!(r.host.workspace_data_of(&id), Ok(gmail.clone()));

    // Another account, consented to or not, is not the one this session sends to.
    let mut other = probe("apiKey");
    other.auth.email = Some("second@example.com".into());
    r.host
        .inner
        .providers
        .state
        .lock()
        .unwrap()
        .probes
        .insert("codex".into(), other);
    consent(&r.host, "gmail", true);
    assert_eq!(ask(false), Some(TransferRefusal::Unavailable));
    let starts = session_starts(&r.fake, &id);
    r.host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "stop_thread", "reqId": "i", "clientRequestId": "i", "threadId": id
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    until("the turn stops", || runs_finished(&r.host, &id) == 1).await;
    send(&r.host, &id, "two", "followup").await;
    until("a new session starts", || {
        session_starts(&r.fake, &id) > starts && ask(false).is_none()
    })
    .await;
    r.host.shutdown().await;
}

async fn save_server(host: &Host, name: &str, url: &str) -> Result<(), String> {
    let frame = serde_json::json!({
        "type": "upsert_mcp_server", "reqId": "r", "name": name,
        "clientRequestId": format!("save-{}", uuid::Uuid::new_v4()),
        "server": {"transport": "http", "url": url}
    });
    let saved = host.command(serde_json::from_value(frame).unwrap()).await;
    saved.map(drop).map_err(|error| error.reason)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_google_server_is_saved_only_after_consent_whatever_it_is_called() {
    const GMAIL: &str = "https://gmailmcp.googleapis.com/mcp/v1";
    let r = rig(None).await;
    let servers = || r.host.settings_store().get().mcp_servers;
    save_server(&r.host, "notes", "https://mcp.notion.com/mcp")
        .await
        .unwrap();
    for (name, url) in [
        ("gmail", GMAIL),
        ("work", GMAIL),
        ("api", "https://www.googleapis.com/drive/v3"),
    ] {
        assert_eq!(
            save_server(&r.host, name, url).await.unwrap_err(),
            goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED,
            "{name}"
        );
        assert!(!servers().contains_key(name));
    }
    consent(&r.host, "gmail", true);
    save_server(&r.host, "work", GMAIL).await.unwrap();
    // The shared address also serves Drive and Calendar, which nobody agreed to.
    assert!(
        save_server(&r.host, "api", "https://www.googleapis.com/drive/v3")
            .await
            .is_err()
    );

    // Another account of the same provider needs its own answer.
    sign_in(&r.host, "chatgpt");
    assert!(save_server(&r.host, "gmail", GMAIL).await.is_err());
    sign_in(&r.host, "apiKey");

    // Removing the server is a disconnect: connecting it again asks again.
    let print = r.host.transfer_fingerprint("codex").unwrap();
    let kept = || {
        let connectors = r.host.inner.mcp.connectors().unwrap();
        connectors.transfer_consents.has_consent("gmail", &print)
    };
    assert!(kept());
    let frame = serde_json::json!({
        "type": "remove_mcp_server", "reqId": "x", "clientRequestId": "x", "name": "work"
    });
    r.host
        .command(serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
    assert!(!kept());
    assert_eq!(
        save_server(&r.host, "work", GMAIL).await.unwrap_err(),
        goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED
    );
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_google_server_saved_switched_off_is_not_switched_on_without_consent() {
    let r = rig(None).await;
    let command = async |frame: serde_json::Value| {
        let sent = r.host.command(serde_json::from_value(frame).unwrap()).await;
        sent.map(drop).map_err(|error| error.reason)
    };
    let switch = async |key: &str, on: bool| {
        command(serde_json::json!({
            "type": "patch_mcp_server", "reqId": key, "clientRequestId": key,
            "name": "gmail", "enabled": on
        }))
        .await
    };
    let is_on = || {
        let servers = r.host.settings_store().get().mcp_servers;
        matches!(servers["gmail"], goat2_contracts::McpServerConfig::Http { enabled, .. } if enabled)
    };
    command(serde_json::json!({
        "type": "upsert_mcp_server", "reqId": "s", "clientRequestId": "s", "name": "gmail",
        "server": {"transport": "http", "enabled": false,
                   "url": "https://gmailmcp.googleapis.com/mcp/v1"}
    }))
    .await
    .unwrap();
    assert_eq!(
        switch("p1", true).await.unwrap_err(),
        goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED
    );
    assert!(!is_on());
    consent(&r.host, "gmail", true);
    switch("p2", true).await.unwrap();
    assert!(is_on());
    // Switching off never needs an answer.
    consent(&r.host, "gmail", false);
    switch("p3", false).await.unwrap();
    assert!(!is_on());
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_consent_answers_with_the_state_it_was_given_for() {
    let r = rig(None).await;
    let print = r.host.transfer_fingerprint("codex").unwrap();
    let state = r
        .host
        .google_ai_transfer_consent("gmail", &print, true)
        .unwrap();
    assert_eq!(state.fingerprint.as_deref(), Some(print.as_str()));
    assert_eq!(state.provider_instance_id.as_deref(), Some("codex"));
    r.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_chat_and_the_artifact_it_leaves_keep_their_mark() {
    use goat2_host_store::artifacts::CreateArtifact;
    let r = rig(None).await;
    let data = thread(&r.host, "thr_data", &["gmail"], None);
    let plain = thread(&r.host, "thr_plain", &[], None);
    let store = r.host.artifact_store().expect("artifact store");
    let artifact = |id: &ThreadId| {
        let created = store.create(CreateArtifact {
            labels: Default::default(),
            request: None,
            title: "Notes".into(),
            kind: serde_json::from_value("markdown".into()).unwrap(),
            project_id: None,
            project_from_thread: false,
            thread_id: Some(id.clone()),
            origin: Default::default(),
            capabilities: Default::default(),
            text: "text".into(),
        });
        created.unwrap();
        store.artifacts_of(id).unwrap().remove(0)
    };
    let (marked, clean) = (artifact(&data), artifact(&plain));
    for id in [&data, &plain] {
        r.host.delete_published(id).1.unwrap();
        assert!(r.host.inner.store.card(id).is_none());
    }
    assert!(r.host.may_hold_workspace_data(&data));
    assert!(!r.host.may_hold_workspace_data(&plain));

    assert_eq!(r.host.detach_gone_artifact_threads_locked(), 2);
    assert!(store.artifacts_of(&data).unwrap().is_empty());
    let held =
        |id: &goat2_contracts::ArtifactId| r.host.left_workspace_data(&ThreadId::new(id.as_str()));
    assert_eq!(held(&marked), Some(WorkspaceSet::from(["gmail".into()])));
    assert_eq!(held(&clean), None);
    r.host.shutdown().await;
}

/// Through the installed bridge, as an open window asks: what the page may send follows the chat.
#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_page_sends_google_data_only_to_a_model_that_may_get_it() {
    use goat2_host_assets::artifact_render::{OpenRender, OwnerSession};
    use goat2_host_store::artifacts::CreateArtifact;
    const BLOCKED: &str = goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED;
    let r = rig(None).await;
    let data = thread(&r.host, "thr_data", &["gmail"], None);
    let plain = thread(&r.host, "thr_plain", &[], None);
    let store = r.host.artifact_store().expect("artifact store").clone();
    let make = |chat: Option<&ThreadId>| {
        let created = store.create(CreateArtifact {
            labels: Default::default(),
            request: None,
            title: "Notes".into(),
            kind: goat2_contracts::ArtifactKind::Html,
            project_id: None,
            project_from_thread: false,
            thread_id: chat.cloned(),
            origin: Default::default(),
            capabilities: goat2_contracts::ArtifactCapabilities {
                ai: true,
                ..Default::default()
            },
            text: "<p>x</p>".into(),
        });
        created.unwrap().artifact.artifact_id
    };
    let ids = [make(Some(&data)), make(Some(&plain)), make(None)];
    let render = r.host.inner.files.artifact_render().clone().unwrap();
    // What the bar says and what a call answers, for one artifact.
    let ask = async |id: &goat2_contracts::ArtifactId| {
        let frame = serde_json::json!({
            "shell": {"kind": "desktop", "origin": "goat2://app"},
            "capabilities": {"storage": false, "ai": true}
        });
        let opened = render
            .open_local(OpenRender {
                owner: OwnerSession {
                    conn_id: 1,
                    alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                },
                artifact_id: id.clone(),
                version: None,
                shell: serde_json::from_value(frame["shell"].clone()).unwrap(),
                capabilities: serde_json::from_value(frame["capabilities"].clone()).unwrap(),
            })
            .unwrap();
        let call = async |op: &str| {
            let body = serde_json::json!({
                "frameGeneration": opened.frame_generation,
                "prompt": (op == "complete").then_some("words of a mail"),
            });
            let handle = opened.bridge_handle.as_deref();
            render.ai(handle, op, body.to_string().as_bytes()).await
        };
        let Ok(status) = call("allow").await else {
            panic!("the person may always allow it");
        };
        let refused = call("complete").await.err().map(|refusal| refusal.code);
        (
            status.value["value"]["unavailable"] == BLOCKED,
            refused == Some(BLOCKED),
        )
    };
    assert_eq!(ask(&ids[0]).await, (true, true));
    for clean in &ids[1..] {
        assert_eq!(ask(clean).await, (false, false));
    }
    // The mark outlives the chat.
    for id in [&data, &plain] {
        r.host.delete_published(id).1.unwrap();
    }
    assert_eq!(ask(&ids[0]).await, (true, true));
    r.host.detach_gone_artifact_threads_locked();
    assert_eq!(ask(&ids[0]).await, (true, true));
    assert_eq!(ask(&ids[1]).await, (false, false));
    consent(&r.host, "gmail", true);
    assert_eq!(ask(&ids[0]).await, (false, false));
    r.host.shutdown().await;
}
