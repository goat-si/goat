//! The Stop button's authorization: who, where, on which message, and only while its run is active.

use std::sync::Mutex;

use goat2_contracts::{ChannelAuthMode, RuntimeMode, ThreadId};

use super::*;

/// What the message's task and Telegram were told.
#[derive(Default)]
struct Control {
    calls: Mutex<Vec<String>>,
}

impl Control {
    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

#[async_trait]
impl TelegramStopControl for Control {
    fn stopping(&self, turn_id: u64) {
        self.log(format!("stopping {turn_id}"));
    }
    fn refused(&self, turn_id: u64) {
        self.log(format!("refused {turn_id}"));
    }
    fn stopped(&self, turn_id: u64, interrupted: bool) {
        self.log(format!("stopped {turn_id} {interrupted}"));
    }
    async fn answer_callback_query(
        &self,
        _: &str,
        _: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    ) {
        let text = text.unwrap_or_default();
        self.log(format!("answer {callback_query_id} {text} {show_alert}"));
    }
}

const TURN: u64 = 7;
const NOTHING: &str = "answer cbq Nothing to stop. false";
const DENIED: &str = "answer cbq Not authorized to stop this run. true";

fn turn(thread: &str) -> StartTelegramTurnRequest {
    StartTelegramTurnRequest {
        connection_id: "tg-conn-1".into(),
        chat_id: "-100999".into(),
        message_thread_id: Some(7),
        initiator_user_id: "u-owner".into(),
        thread_id: ThreadId::new(thread),
    }
}

fn press(token: &str) -> StopCallbackRequest {
    StopCallbackRequest {
        connection_id: "tg-conn-1".into(),
        chat_id: "-100999".into(),
        normalized_message_thread_id: Some(7),
        user_id: "u-owner".into(),
        callback_query_id: "cbq".into(),
        callback_data: format!("goat:stop:{token}"),
        callback_message_id: Some(500),
        stop_ceiling: RuntimeMode::Auto,
    }
}

/// Presses and answers the outcome and the runs interrupted.
async fn handle(
    tracker: &TelegramTurnTracker,
    control: &Control,
    req: StopCallbackRequest,
    host: Result<bool, String>,
) -> (StopCallbackOutcome, Vec<(ThreadId, RuntimeMode)>) {
    let interrupted = Mutex::new(Vec::new());
    let log = &interrupted;
    let outcome = tracker
        .handle_stop_callback(req, control, |thread, ceiling, _| async move {
            log.lock().unwrap().push((thread, ceiling));
            host
        })
        .await;
    (outcome, interrupted.into_inner().unwrap())
}

#[tokio::test]
async fn a_foreign_or_misplaced_press_never_reaches_the_run() {
    let (tracker, control) = (TelegramTurnTracker::default(), Control::default());
    let token = tracker.register(TURN, turn("thr_stop"));
    tracker.set_message(TURN, 500);
    let edit = |change: fn(&mut StopCallbackRequest)| {
        let mut req = press(&token);
        change(&mut req);
        req
    };
    for unknown in [
        press("00000000000000000000000000000000"),
        press(""),
        press(&token[..31]),
    ] {
        let (outcome, runs) = handle(&tracker, &control, unknown, Ok(true)).await;
        assert_eq!(outcome, StopCallbackOutcome::UnknownOrExpired);
        assert!(runs.is_empty());
        assert_eq!(control.take(), [NOTHING]);
    }
    for misplaced in [
        edit(|req| req.user_id = "u-intruder".into()),
        edit(|req| req.normalized_message_thread_id = Some(99)),
        edit(|req| req.normalized_message_thread_id = None),
        edit(|req| req.chat_id = "-100888".into()),
        edit(|req| req.connection_id = "tg-conn-2".into()),
        edit(|req| req.callback_message_id = None),
        edit(|req| req.callback_message_id = Some(501)),
    ] {
        let shown = format!("{misplaced:?}");
        let (outcome, runs) = handle(&tracker, &control, misplaced, Ok(true)).await;
        assert_eq!(outcome, StopCallbackOutcome::Unauthorized, "{shown}");
        assert!(runs.is_empty());
        assert_eq!(control.take(), [DENIED]);
    }
    assert_eq!(tracker.active_count(), 1);
}

#[tokio::test]
async fn an_authorized_press_stops_once_and_a_refused_one_can_be_repeated() {
    let (tracker, control) = (TelegramTurnTracker::default(), Control::default());
    let token = tracker.register(TURN, turn("thr_stop"));
    tracker.set_message(TURN, 500);

    let refusal = Err("runtime_mode_escalation_denied".to_owned());
    let (outcome, _) = handle(&tracker, &control, press(&token), refusal).await;
    assert_eq!(outcome, StopCallbackOutcome::Unauthorized);
    assert_eq!(control.take(), ["stopping 7", "refused 7", DENIED]);
    assert_eq!(tracker.active_count(), 1);

    let (outcome, runs) = handle(&tracker, &control, press(&token), Ok(true)).await;
    let thread_id = ThreadId::new("thr_stop");
    assert_eq!(runs, [(thread_id.clone(), RuntimeMode::Auto)]);
    assert_eq!(
        outcome,
        StopCallbackOutcome::Stopped {
            thread_id,
            interrupted: true,
        }
    );
    assert_eq!(
        control.take(),
        ["stopping 7", "stopped 7 true", "answer cbq Stopped. false"]
    );
    assert_eq!(tracker.active_count(), 0);

    let (outcome, runs) = handle(&tracker, &control, press(&token), Ok(true)).await;
    assert_eq!(outcome, StopCallbackOutcome::UnknownOrExpired);
    assert!(runs.is_empty());
}

#[tokio::test]
async fn a_button_dies_with_its_run_and_with_a_newer_message() {
    let (tracker, control) = (TelegramTurnTracker::default(), Control::default());
    let old = tracker.register(TURN, turn("thr_stop"));
    tracker.set_active(TURN, false);
    let (outcome, runs) = handle(&tracker, &control, press(&old), Ok(true)).await;
    assert_eq!(
        (outcome, runs.len()),
        (StopCallbackOutcome::UnknownOrExpired, 0)
    );
    tracker.set_active(TURN, true);

    let new = tracker.register(TURN + 1, turn("thr_stop"));
    tracker.register(TURN + 2, turn("thr_other"));
    assert_eq!(tracker.active_count(), 2);
    let (outcome, runs) = handle(&tracker, &control, press(&old), Ok(true)).await;
    assert_eq!(
        (outcome, runs.len()),
        (StopCallbackOutcome::UnknownOrExpired, 0)
    );
    let (_, runs) = handle(&tracker, &control, press(&new), Ok(true)).await;
    assert_eq!(runs.len(), 1);
}

#[tokio::test]
async fn precheck_stop_callback_enforces_linked_revocation_and_workspace_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = TelegramChannelManager::open_in_memory(
        dir.path(),
        super::super::bot_api::TelegramBotApiClient::new("http://127.0.0.1:1"),
        Default::default(),
    )
    .unwrap();
    mgr.complete_deeplink_managed(super::super::manager::TelegramCompleteDeeplinkRequest {
        connection_id: Some("tg-auth".into()),
        chat_id: "12345".into(),
        chat_title: Some("DM".into()),
        bot_id: Some("777".into()),
        bot_username: Some("GoatBot".into()),
        target_bot_id: None,
        linked_external_user_id: Some("u-1".into()),
        linked_goat_account_id: Some("acc-1".into()),
        now_ms: 1_000,
    })
    .unwrap();
    let lease = mgr.leases().acquire("tg-auth", "host-1", 1_000).unwrap();

    let ev = TelegramInboundEvent {
        connection_id: "tg-auth".into(),
        holder_machine_id: "host-1".into(),
        lease_seq: lease.lease_seq,
        update_id: Some(10),
        album_update_ids: Vec::new(),
        callback_query_id: Some("cbq-1".into()),
        chat_id: "12345".into(),
        chat_title: None,
        message_thread_id: None,
        is_direct_message: true,
        user_id: "u-1".into(),
        user_display_name: None,
        is_bot: false,
        message_id: "500".into(),
        text: "goat:stop:abcdef".into(),
        requested_runtime_mode: None,
        attachments: Vec::new(),
        active_bot_ids: None,
    };

    // Linked user allowed with FullAccess ceiling.
    assert_eq!(
        mgr.precheck_stop_callback(&ev, Some(InboundOrigin::Managed), 1_010)
            .unwrap(),
        StopPrecheckOutcome::Allowed {
            stop_ceiling: RuntimeMode::FullAccess,
        }
    );

    // Unlink user in Linked auth mode -> denied immediately.
    mgr.unlink_user("tg-auth", "u-1").unwrap();
    assert_eq!(
        mgr.precheck_stop_callback(&ev, Some(InboundOrigin::Managed), 1_020)
            .unwrap(),
        StopPrecheckOutcome::Denied {
            reason: TelegramAuthDenyReason::AccountNotLinked,
        }
    );

    // Switch to Workspace auth mode with FullAccess unlinked ceiling -> capped to Auto.
    mgr.update_routing(super::super::manager::TelegramUpdateRoutingRequest {
        connection_id: "tg-auth".into(),
        auth_mode: Some(ChannelAuthMode::Workspace),
        unlinked_runtime_mode_ceiling: Some(RuntimeMode::FullAccess),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        mgr.precheck_stop_callback(&ev, Some(InboundOrigin::Managed), 1_030)
            .unwrap(),
        StopPrecheckOutcome::Allowed {
            stop_ceiling: RuntimeMode::Auto,
        }
    );
}
