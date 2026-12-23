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
        "auth": {"status": "authenticated", "type": kind},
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

fn sign_in(host: &Host, kind: &str) {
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

pub(in crate::core) fn consent(host: &Host, connector: &str, on: bool) {
    let print = host.transfer_fingerprint("codex").expect("fingerprint");
    host.google_ai_transfer_consent(connector, &print, on)
        .unwrap();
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
