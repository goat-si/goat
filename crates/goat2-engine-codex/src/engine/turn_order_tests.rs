//! Deadlines and frame order of the actor while a start waits, driven on the actor itself.

use super::test_actor::{TestActor, test_actor};
use super::*;
use goat2_contracts::{ModelSelection, ProviderInstanceId};

/// The actor and the far ends of its connection (dropped, they would close it).
fn quiet_actor() -> (
    TestActor,
    (tokio::io::DuplexStream, tokio::io::DuplexStream),
) {
    let (client_to_server, server_from_client) = tokio::io::duplex(64 * 1024);
    let (server_to_client, client_from_server) = tokio::io::duplex(64 * 1024);
    let (conn, inbound) = Connection::start_with(
        client_to_server,
        client_from_server,
        None,
        TransportConfig::default(),
    );
    (
        test_actor(conn, inbound),
        (server_from_client, server_to_client),
    )
}

fn compaction(phase: DispatchPhase) -> Dispatch {
    Dispatch {
        attempt: 1,
        inputs: Vec::new(),
        compact: true,
        goal_mutated: false,
        activate_goal: false,
        input: Vec::new(),
        settings: TurnSettings::new(
            ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt-6".into(),
                options: None,
            },
            RuntimeMode::FullAccess,
        ),
        reply: None,
        phase,
        gate: None,
    }
}

fn waiting_on(turn: &str, until: Instant) -> DispatchPhase {
    DispatchPhase::Guarding {
        listed: true,
        quiet_wait: Some((turn.into(), until)),
        refused_steer: None,
        recheck: None,
        failed_reads: 0,
    }
}

fn notification(method: &str, params: Value) -> Inbound {
    Inbound::Notification(crate::protocol::server::parse_notification(method, params))
}

/// A compaction waited for stopped turn A when Codex named turn B: the wait for A ran out, nothing
/// cleared it, and the actor's timer was due again at once, forever (one core at 100%).
#[tokio::test(start_paused = true)]
async fn a_wait_for_a_turn_that_no_longer_runs_never_leaves_the_timer_due() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    actor.stopped_turns.insert("turn-a".into());
    actor.native_running = Some("turn-a".into());
    actor.dispatch = Some(compaction(waiting_on(
        "turn-a",
        Instant::now() + Duration::from_secs(10),
    )));
    actor
        .on_inbound(notification(
            "turn/started",
            json!({"threadId": "thr-live", "turn": {"id": "turn-b", "status": "inProgress"}}),
        ))
        .await;
    assert_eq!(actor.native_running.as_deref(), Some("turn-b"));
    // One simulated minute of the actor's timer arm: it fires only when a deadline is due.
    let end = Instant::now() + Duration::from_secs(60);
    let mut wakes = 0;
    while actor.next_deadline() < end {
        tokio::time::sleep_until(actor.next_deadline()).await;
        actor.on_timer().await;
        wakes += 1;
        assert!(wakes <= 20, "the timer is due again at once: a busy loop");
    }
    assert!(
        actor.dispatch.is_some(),
        "the compaction still waits for turn B"
    );
}

/// The wait is still 10 seconds in all when a second stopped turn takes the first one's place.
#[tokio::test(start_paused = true)]
async fn a_second_stopped_turn_does_not_restart_the_ten_second_wait() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    let at = Instant::now() + Duration::from_secs(4);
    actor.stopped_turns.insert("turn-a".into());
    actor.stopped_turns.insert("turn-b".into());
    actor.native_running = Some("turn-b".into());
    actor.dispatch = Some(compaction(waiting_on("turn-a", at)));
    actor.advance_dispatch().await;
    assert!(matches!(
        &actor.dispatch,
        Some(Dispatch { phase: DispatchPhase::Guarding { quiet_wait: Some((turn, until)), .. }, .. })
            if turn == "turn-b" && *until == at
    ));
    tokio::time::sleep_until(at).await;
    actor.on_timer().await;
    assert!(actor.dispatch.is_none(), "declined once the time was up");
}

/// A message that came in while the idle stop was getting ready goes to the process that is still there.
#[tokio::test]
async fn a_waiting_command_keeps_an_idle_process() {
    let (mut t, _ends) = quiet_actor();
    let (reply, _answer) = oneshot::channel();
    let message = Command::StartTurn {
        inputs: Vec::new(),
        settings: compaction(DispatchPhase::Sending).settings,
        gate: None,
        reply,
    };
    assert!(t.commands.send(message).is_ok());
    t.actor.idle_deadline = Some(Instant::now());
    t.actor.on_timer().await;
    assert!(!t.actor.exited, "it would refuse the message");
    assert!(t.actor.commands.try_recv().is_ok());
    t.actor.idle_deadline = Some(Instant::now());
    t.actor.on_timer().await;
    assert!(t.actor.exited, "nothing needs it any more");
}

/// Once compaction is acknowledged, frames that arrive behind held ones wait behind them.
#[tokio::test]
async fn frames_behind_held_ones_keep_their_order_while_a_compaction_turn_is_awaited() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    actor.dispatch = Some(compaction(DispatchPhase::Sending));
    let child = |method: &str, status: &str| {
        notification(
            method,
            json!({"threadId": "child", "turn": {"id": "child-turn", "status": status}}),
        )
    };
    actor.on_inbound(child("turn/started", "inProgress")).await;
    assert_eq!(actor.early.len(), 1);
    if let Some(dispatch) = actor.dispatch.as_mut() {
        dispatch.phase = DispatchPhase::CompactWaiting {
            ticket: 1,
            deadline: Instant::now() + Duration::from_secs(30),
        };
    }
    actor.on_inbound(child("turn/completed", "completed")).await;
    actor
        .on_inbound(notification(
            "thread/archived",
            json!({"threadId": "child"}),
        ))
        .await;
    assert_eq!(actor.early.len(), 3, "nothing overtakes a held frame");
    assert!(!actor.subagents.is_archived("child"));
    actor
        .on_inbound(notification(
            "turn/started",
            json!({"threadId": "thr-live", "turn": {"id": "compact-turn", "status": "inProgress"}}),
        ))
        .await;
    assert!(actor.early.is_empty(), "the turn released them in order");
    assert!(actor.subagents.is_archived("child"));
}

/// With nothing held there is nothing to overtake: the frame applies at once.
#[tokio::test]
async fn an_archive_applies_at_once_when_no_frame_is_held() {
    let (mut t, _ends) = quiet_actor();
    let actor = &mut t.actor;
    actor.dispatch = Some(compaction(DispatchPhase::Sending));
    actor
        .on_inbound(notification(
            "thread/archived",
            json!({"threadId": "child"}),
        ))
        .await;
    assert!(actor.early.is_empty());
    assert!(actor.subagents.is_archived("child"));
}
