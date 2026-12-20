//! Phone authentication waits become thread requests: opened once per wait, listed and counted in
//! the inbox, closed when the wait ends or the person answers, never left behind.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, HandoffTarget, HandoffTargetKnown, LogEvent, ModelSelection, RequestKind,
    RequestOutcome, RunId, RuntimeMode, ThreadId, ThreadKind,
};
use serde_json::{Value, json};

use super::*;
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::device::{DevicePlatform, DeviceSession, DeviceSummary, DeviceWaitAuth};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::screen::phone_port::{
    PhoneCallCtx, PhoneEngine, PhoneError, PhoneMethod, PhoneReadiness, PhoneReply,
    PhoneWaitAuthBoard,
};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_host_ports::api::WsHost;

const UDID: &str = "00008110-001A2B3C4D5E";

/// A phone engine that only publishes the waits a test opens on its board.
#[derive(Default)]
struct BoardEngine {
    board: PhoneWaitAuthBoard,
}

#[async_trait]
impl PhoneEngine for BoardEngine {
    async fn readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }
    async fn call(
        &self,
        _ctx: PhoneCallCtx,
        _method: PhoneMethod,
        _args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        Err(PhoneError::not_sent(
            "phone_unavailable",
            "not in this test",
        ))
    }
    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }
    fn wait_auths(&self) -> Option<tokio::sync::watch::Receiver<Vec<ActivePhoneWaitAuth>>> {
        Some(self.board.subscribe())
    }
}

fn host_with(engine: Option<Arc<BoardEngine>>) -> (tempfile::TempDir, Host, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.phone_engine = engine.map(|e| e as Arc<dyn PhoneEngine>);
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Phone wait".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    (dir, host, card.id)
}

fn device(id: &str, wait: Option<(&str, Option<&str>)>) -> DeviceSummary {
    DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
        id: id.to_owned(),
        platform: DevicePlatform::Ios,
        name: "Jun's iPhone".to_owned(),
        version: "26.1".to_owned(),
        booted: true,
        physical: true,
        transport: Some("usb".to_owned()),
        paused: Some(false),
        allow_control: Some(true),
        locked: Some(true),
        wait_auth: wait.map(|(reason, thread)| {
            DeviceWaitAuth::new(reason.to_owned(), thread.map(str::to_owned))
        }),
    }
}

fn engine_wait(thread: &ThreadId, run: &str, challenge: &str) -> ActivePhoneWaitAuth {
    ActivePhoneWaitAuth {
        thread_id: thread.clone(),
        run_id: RunId::new(run),
        device_id: UDID.to_ascii_lowercase(),
        challenge_id: challenge.to_owned(),
        reason: "Unlock with Face ID to open Settings".to_owned(),
    }
}

fn session(thread: &str, device_id: &str) -> DeviceSession {
    DeviceSession {
        thread_id: thread.to_owned(),
        host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
        device_id: device_id.to_owned(),
        platform: DevicePlatform::Ios,
        opened_at: "2026-12-10T00:00:00Z".to_owned(),
    }
}

fn open_phone_requests(host: &Host, thread: &ThreadId) -> Vec<RequestOpened> {
    host.inner
        .store
        .fold(thread)
        .map(|f| {
            f.open_requests
                .into_iter()
                .filter(|r| phone_device(r).is_some())
                .collect()
        })
        .unwrap_or_default()
}

fn inbox_phone_items(host: &Host) -> usize {
    crate::bot::decisions::inbox(host)
        .unwrap()
        .items
        .iter()
        .filter(|i| i.kind == Some(RequestKind::Handoff))
        .count()
}

fn resolution_of(
    host: &Host,
    thread: &ThreadId,
    request_id: &RequestId,
) -> Option<RequestResolved> {
    host.inner
        .store
        .read_after(thread, 0)
        .ok()?
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RequestResolved(r) if &r.request_id == request_id => Some(r),
            _ => None,
        })
}

async fn resolve(host: &Host, thread: &ThreadId, request_id: &RequestId, outcome: RequestOutcome) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("resolve-{request_id}"),
        thread_id: thread.clone(),
        request_id: request_id.clone(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
}

/// Polls (bounded) until `check` holds; the background task runs on its own.
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep poll interval of a bounded wait on the host task
    }
}

#[test]
fn both_producers_name_one_wait_per_thread_and_phone() {
    let thread = ThreadId::new("thr-a");
    let devices = vec![
        device(UDID, Some(("Face ID", Some("thr-a")))),
        // No thread: the Device panel shows it, but no thread owns a request for it.
        device("OTHER-PHONE", Some(("Passcode", None))),
        // Names a thread that holds no session on it: the caller's word alone opens nothing.
        device("CLAIMED-PHONE", Some(("Face ID", Some("thr-b")))),
        device("IDLE-PHONE", None),
    ];
    let sessions = [
        session("thr-a", &UDID.to_ascii_lowercase()),
        session("thr-c", "CLAIMED-PHONE"),
    ];
    assert!(
        wanted(&devices, &[], &[]).is_empty(),
        "no session, no request"
    );
    let from_service = wanted(&devices, &sessions, &[]);
    assert_eq!(from_service.len(), 1);
    let (key, wait) = from_service.iter().next().unwrap();
    assert_eq!(key.thread_id, thread);
    assert_eq!(wait.reason, "Face ID");
    assert_eq!(wait.device_name.as_deref(), Some("Jun's iPhone"));
    assert!(
        wait.generation.starts_with("service:"),
        "{}",
        wait.generation
    );

    // The engine's wait for the same phone (any case) replaces the service's and knows the run.
    let both = wanted(&devices, &sessions, &[engine_wait(&thread, "run-1", "c1")]);
    assert_eq!(both.len(), 1);
    let wait = both.values().next().unwrap();
    assert_eq!(wait.generation, "engine:c1");
    assert_eq!(wait.device_name.as_deref(), Some("Jun's iPhone"));
    assert_eq!(wait.reason, "Unlock with Face ID to open Settings");
}

#[test]
fn the_request_is_value_free_and_points_at_the_phone() {
    let wait = Wanted {
        device_id: UDID.to_owned(),
        device_name: Some("Jun's iPhone".to_owned()),
        reason: "Open https://example.com after unlocking".to_owned(),
        generation: "service".to_owned(),
    };
    let opened = opened_request(RequestId::new("phauth_1"), &wait, 0).unwrap();
    assert_eq!(opened.kind, RequestKind::Handoff);
    assert_eq!(opened.run_id, None);
    let handoff = opened.handoff.as_ref().unwrap();
    assert!(matches!(
        &handoff.target,
        HandoffTarget::Known(HandoffTargetKnown::Phone { device_id }) if device_id.as_str() == UDID
    ));
    assert_eq!(handoff.title.as_str(), "Unlock Jun's iPhone for the agent");
    assert_eq!(
        handoff.location.as_str(),
        "Face ID, Touch ID or passcode on Jun's iPhone"
    );
    // The agent's words reach only the summary and context, never the URL-free handoff text.
    assert_eq!(opened.summary, "Open https://example.com after unlocking");
    assert!(!handoff.title.as_str().contains("://") && !handoff.location.as_str().contains("://"));
    // A name the handoff text refuses falls back to fixed copy.
    let odd = Wanted {
        device_name: Some("evil://phone".to_owned()),
        ..wait
    };
    let opened = opened_request(RequestId::new("phauth_2"), &odd, 0).unwrap();
    assert_eq!(
        opened.handoff.unwrap().title.as_str(),
        "Unlock your phone for the agent"
    );
    assert_eq!(
        phone_device(&opened_request(RequestId::new("x"), &odd, 0).unwrap()),
        Some(UDID)
    );
}

#[tokio::test]
async fn a_wait_opens_one_counted_request_and_its_end_withdraws_it() {
    let (_dir, host, thread) = host_with(None);
    let mut book = PhoneWaitRequests::default();
    let live = wanted(
        &[device(UDID, Some(("Face ID", Some(thread.as_str()))))],
        &[session(thread.as_str(), UDID)],
        &[],
    );
    book.reconcile(&host, &live);
    book.reconcile(&host, &live);
    let open = open_phone_requests(&host, &thread);
    assert_eq!(
        open.len(),
        1,
        "one request per wait, however often it is seen"
    );
    assert!(host.inner.store.card(&thread).unwrap().needs_you.is_some());
    assert_eq!(inbox_phone_items(&host), 1, "listed in the inbox");

    book.reconcile(&host, &BTreeMap::new());
    assert!(open_phone_requests(&host, &thread).is_empty());
    let closed = resolution_of(&host, &thread, &open[0].request_id).unwrap();
    assert_eq!(closed.outcome, RequestOutcome::Withdrawn);
    assert!(
        host.inner.store.card(&thread).unwrap().needs_you.is_none(),
        "no needs-you badge is left behind"
    );
    assert_eq!(inbox_phone_items(&host), 0);
    host.shutdown().await;
}

#[tokio::test]
async fn resume_and_stop_from_the_dock_close_the_request_and_it_is_not_reopened() {
    let (_dir, host, thread) = host_with(None);
    let mut book = PhoneWaitRequests::default();
    for outcome in [RequestOutcome::Accept, RequestOutcome::Cancel] {
        let live = wanted(&[], &[], &[engine_wait(&thread, "run-1", "c1")]);
        book.reconcile(&host, &live);
        let open = open_phone_requests(&host, &thread);
        assert_eq!(open.len(), 1);
        resolve(&host, &thread, &open[0].request_id, outcome.clone()).await;
        assert!(
            open_phone_requests(&host, &thread).is_empty(),
            "{outcome:?} closes it"
        );
        assert_eq!(
            resolution_of(&host, &thread, &open[0].request_id)
                .unwrap()
                .outcome,
            outcome
        );
        // The same wait is still live a moment longer: the answer stands.
        book.reconcile(&host, &live);
        assert!(
            open_phone_requests(&host, &thread).is_empty(),
            "no ghost after {outcome:?}"
        );
        assert!(host.inner.store.card(&thread).unwrap().needs_you.is_none());
        // The wait ends: nothing more is written for the answered request.
        book.reconcile(&host, &BTreeMap::new());
        assert_eq!(
            resolution_of(&host, &thread, &open[0].request_id)
                .unwrap()
                .outcome,
            outcome
        );
    }
    host.shutdown().await;
}

#[tokio::test]
async fn take_over_releases_the_phone_and_keeps_the_request_until_the_wait_ends() {
    let (_dir, host, thread) = host_with(None);
    let mut book = PhoneWaitRequests::default();
    let live = wanted(&[], &[], &[engine_wait(&thread, "run-1", "c1")]);
    book.reconcile(&host, &live);
    let request_id = open_phone_requests(&host, &thread)[0].request_id.clone();
    let reply = host
        .command(ClientFrame::HandoffTakeOver {
            machine: None,
            req_id: "r".into(),
            client_request_id: "take-over".into(),
            thread_id: thread.clone(),
            request_id: request_id.clone(),
        })
        .await
        .unwrap();
    let taken = reply.handoff_take_over.expect("take over result");
    assert!(taken.taken_over);
    assert!(matches!(
        taken.target,
        Some(HandoffTarget::Known(HandoffTargetKnown::Phone { .. }))
    ));
    // Taking over cancels the thread's screen cell; the wait ending with it closes the request.
    book.reconcile(&host, &BTreeMap::new());
    assert!(open_phone_requests(&host, &thread).is_empty());
    assert_eq!(
        resolution_of(&host, &thread, &request_id).unwrap().outcome,
        RequestOutcome::Withdrawn
    );
    host.shutdown().await;
}

#[tokio::test]
async fn requests_left_by_an_earlier_host_are_withdrawn_at_start() {
    let (_dir, host, thread) = host_with(None);
    let wait = wanted(&[], &[], &[engine_wait(&thread, "run-1", "c1")]);
    let stale = opened_request(
        RequestId::new("phauth_stale"),
        wait.values().next().unwrap(),
        chrono::Utc::now().timestamp_millis(),
    )
    .unwrap();
    host.append(&thread, vec![LogEvent::RequestOpened(stale)])
        .unwrap();
    assert_eq!(open_phone_requests(&host, &thread).len(), 1);
    withdraw_stale(&host);
    assert!(open_phone_requests(&host, &thread).is_empty());
    assert!(host.inner.store.card(&thread).unwrap().needs_you.is_none());
    host.shutdown().await;
}

/// End to end through the host task: the engine publishing a wait opens the request, the wait
/// ending (unlock, timeout or a cancelled cell all drop the engine's slot) withdraws it.
#[tokio::test]
async fn the_host_task_follows_the_engine_waits() {
    let engine = Arc::new(BoardEngine::default());
    let (_dir, host, thread) = host_with(Some(engine.clone()));
    host.spawn_phone_wait_requests();
    let slot = engine.board.open(engine_wait(&thread, "run-1", "c1"));
    eventually("the request to open", || {
        open_phone_requests(&host, &thread).len() == 1
    })
    .await;
    let request_id = open_phone_requests(&host, &thread)[0].request_id.clone();
    drop(slot);
    eventually("the request to close", || {
        open_phone_requests(&host, &thread).is_empty()
    })
    .await;
    assert_eq!(
        resolution_of(&host, &thread, &request_id).unwrap().outcome,
        RequestOutcome::Withdrawn
    );
    // A second wait is a new request.
    let _slot = engine.board.open(engine_wait(&thread, "run-2", "c2"));
    eventually("a new request", || {
        open_phone_requests(&host, &thread)
            .first()
            .is_some_and(|r| r.request_id != request_id)
    })
    .await;
    host.shutdown().await;
}

/// Review P1: the end of one challenge and the start of the next on the same run can reach the
/// host in one update; the next challenge still gets a request of its own.
#[tokio::test]
async fn a_new_challenge_in_the_same_run_is_a_new_request() {
    let (_dir, host, thread) = host_with(None);
    let mut book = PhoneWaitRequests::default();
    book.reconcile(
        &host,
        &wanted(&[], &[], &[engine_wait(&thread, "run-1", "c1")]),
    );
    let first = open_phone_requests(&host, &thread)[0].request_id.clone();
    resolve(&host, &thread, &first, RequestOutcome::Cancel).await;
    book.reconcile(
        &host,
        &wanted(&[], &[], &[engine_wait(&thread, "run-1", "c2")]),
    );
    let open = open_phone_requests(&host, &thread);
    assert_eq!(open.len(), 1, "the second challenge is shown");
    assert_ne!(open[0].request_id, first);
    host.shutdown().await;
}

/// Review P1: Resume on a wait the engine still holds is refused before anything is written, so
/// the only dock and Inbox entry stays until the engine sees the unlock (or Stop / Take over).
#[tokio::test]
async fn resume_is_refused_while_the_engine_still_waits_and_the_request_stays() {
    let engine = Arc::new(BoardEngine::default());
    let (_dir, host, thread) = host_with(Some(engine.clone()));
    let slot = engine.board.open(engine_wait(&thread, "run-1", "c1"));
    let mut book = PhoneWaitRequests::default();
    let live = wanted(&[], &[], &engine.board.subscribe().borrow());
    book.reconcile(&host, &live);
    let request_id = open_phone_requests(&host, &thread)[0].request_id.clone();
    let refused = host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resume-early".into(),
            thread_id: thread.clone(),
            request_id: request_id.clone(),
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .expect_err("resume cannot apply while the phone is still locked");
    assert!(
        refused.message.contains("still waits"),
        "{}",
        refused.message
    );
    assert_eq!(
        open_phone_requests(&host, &thread).len(),
        1,
        "the request stays visible"
    );
    assert!(host.inner.store.card(&thread).unwrap().needs_you.is_some());
    // Once the engine's wait ends (it saw the unlock), the request closes with no ghost.
    drop(slot);
    book.reconcile(&host, &wanted(&[], &[], &engine.board.subscribe().borrow()));
    assert!(open_phone_requests(&host, &thread).is_empty());
    assert!(host.inner.store.card(&thread).unwrap().needs_you.is_none());
    host.shutdown().await;
}

/// Review round 2 P1: a lagged subscriber that missed the end of one device service wait and
/// the start of the next on the same thread and phone still opens a request for the new wait.
#[tokio::test]
async fn a_new_device_service_wait_after_a_lag_is_a_new_request() {
    let (_dir, host, thread) = host_with(None);
    let sessions = [session(thread.as_str(), UDID)];
    let mut book = PhoneWaitRequests::default();
    let first_wait = [device(UDID, Some(("Face ID", Some(thread.as_str()))))];
    book.reconcile(&host, &wanted(&first_wait, &sessions, &[]));
    let first = open_phone_requests(&host, &thread)[0].request_id.clone();
    resolve(&host, &thread, &first, RequestOutcome::Cancel).await;
    // The snapshot after the lag already shows the next wait: same key, new generation.
    let next_wait = [device(UDID, Some(("Face ID", Some(thread.as_str()))))];
    book.reconcile(&host, &wanted(&next_wait, &sessions, &[]));
    let open = open_phone_requests(&host, &thread);
    assert_eq!(open.len(), 1, "the next wait is shown");
    assert_ne!(open[0].request_id, first);
    // The same wait seen again opens nothing more.
    book.reconcile(&host, &wanted(&next_wait, &sessions, &[]));
    assert_eq!(open_phone_requests(&host, &thread).len(), 1);
    host.shutdown().await;
}
