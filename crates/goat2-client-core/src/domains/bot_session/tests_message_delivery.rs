//! Queued, sent and unconfirmed bot messages (TS-05).

use serde_json::{Value, json};

use super::*;

const ENV: &str = "env-1";
const CHAT: &str = "thr-chat";

fn store() -> BotSessionStore {
    let mut store = BotSessionStore::new();
    let roster = json!({"type": "bot_roster", "bots": [
        {"id": "goat", "name": "GOAT", "sessionThreadId": CHAT}
    ]});
    store
        .ingest_host_frame_json(ENV, &roster.to_string(), 1)
        .expect("roster");
    store
}

fn frame(store: &mut BotSessionStore, frame: Value) {
    let outcome = store
        .ingest_host_frame_json(ENV, &frame.to_string(), 2)
        .expect("frame");
    assert!(outcome.handled);
}

fn feed(store: &mut BotSessionStore, lines: Value) {
    frame(
        store,
        json!({"type": "thread_event_batch", "threadId": CHAT, "lines": lines}),
    );
}

/// "inputId:state" of every message, as the apps read them from the session JSON.
fn deliveries(store: &BotSessionStore) -> Vec<String> {
    let session = store.project_bot_session(ENV, "goat").expect("session");
    let json = serde_json::to_value(session).expect("json");
    let Some(rows) = json["messageDeliveries"].as_array() else {
        return vec!["no messageDeliveries".to_owned()];
    };
    let field = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
    rows.iter()
        .map(|row| format!("{}:{}", field(row, "inputId"), field(row, "state")))
        .collect()
}

fn accepted(seq: u64, id: &str, extra: Value) -> Value {
    let mut line = json!({
        "seq": seq, "at": "2026-12-22T00:00:00Z", "type": "input.accepted", "inputId": id,
        "from": {"kind": "user"}, "mode": "followup", "text": "hi",
        "clientRequestId": format!("req-{id}")
    });
    for (key, value) in extra.as_object().expect("object") {
        line[key] = value.clone();
    }
    line
}

/// Run r1 is running on in1.
fn running() -> BotSessionStore {
    let mut store = store();
    feed(
        &mut store,
        json!([
            accepted(1, "in1", json!({"startsRun": true})),
            {"seq": 2, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
            {"seq": 3, "type": "input.delivered", "inputId": "in1", "runId": "r1", "as": "turn", "outcome": "accepted"},
        ]),
    );
    store
}

#[test]
fn a_message_behind_a_running_turn_is_queued_until_its_own_run() {
    let mut store = running();
    feed(&mut store, json!([accepted(4, "in2", json!({}))]));
    assert_eq!(deliveries(&store), ["in1:sent", "in2:queued"]);
    feed(
        &mut store,
        json!([
            {"seq": 5, "type": "run.finished", "runId": "r1", "outcome": "completed"},
            {"seq": 6, "type": "run.started", "runId": "r2", "inputIds": ["in2"]},
        ]),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "in2:sent"]);
}

#[test]
fn a_withdrawn_start_and_a_pending_steer_wait_like_queued_messages() {
    let mut store = store();
    feed(
        &mut store,
        json!([
            accepted(1, "in1", json!({"startsRun": true})),
            {"seq": 2, "type": "input.changed", "inputId": "in1", "startsRun": false},
        ]),
    );
    assert_eq!(deliveries(&store), ["in1:queued"]);

    let mut store = running();
    feed(
        &mut store,
        json!([
            accepted(4, "in2", json!({"mode": "steer"})),
            {"seq": 5, "type": "input.steering", "inputId": "in2", "runId": "r1"},
        ]),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "in2:queued"]);
    feed(
        &mut store,
        json!([{"seq": 6, "type": "input.delivered", "inputId": "in2", "runId": "r1", "as": "steer", "outcome": "accepted"}]),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "in2:sent"]);
}

#[test]
fn a_declined_steer_goes_back_to_queued_and_a_refused_one_is_named() {
    for (outcome, expected) in [
        ("declined", "in2:queued"),
        ("refused", "in2:refused"),
        ("unknown", "in2:unconfirmed"),
    ] {
        let mut store = running();
        feed(
            &mut store,
            json!([
                accepted(4, "in2", json!({"mode": "steer"})),
                {"seq": 5, "type": "input.steering", "inputId": "in2", "runId": "r1"},
                {"seq": 6, "type": "input.delivered", "inputId": "in2", "runId": "r1", "as": "steer", "outcome": outcome},
            ]),
        );
        assert_eq!(deliveries(&store), ["in1:sent", expected]);
    }
}

#[test]
fn an_unconfirmed_message_is_resent_or_dropped() {
    for (outcome, expected) in [("resend", vec!["in1:queued"]), ("drop", vec![])] {
        let mut store = store();
        feed(
            &mut store,
            json!([
                accepted(1, "in1", json!({"startsRun": true})),
                {"seq": 2, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
                {"seq": 3, "type": "run.finished", "runId": "r1", "outcome": "unknown"},
            ]),
        );
        assert_eq!(deliveries(&store), ["in1:unconfirmed"]);
        feed(
            &mut store,
            json!([{"seq": 4, "type": "request.resolved", "requestId": "resend:r1", "outcome": outcome}]),
        );
        assert_eq!(deliveries(&store), expected);
    }
}

#[test]
fn a_cancelled_message_is_gone_and_only_a_persons_messages_are_listed() {
    let mut store = running();
    feed(
        &mut store,
        json!([
            accepted(4, "in2", json!({})),
            accepted(5, "wake", json!({"from": {"kind": "child", "threadId": "thr-c"}})),
            accepted(6, "agent", json!({"createdBy": "agent"})),
            accepted(7, "slack", json!({"from": {"kind": "slack"}})),
            {"seq": 8, "type": "input.changed", "inputId": "in2", "cancelled": true},
        ]),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "slack:queued"]);
}

fn fold(queued: Value) -> Value {
    json!({
        "activeRunId": "r1", "activeRunInputIds": ["in1"], "queuedInputs": queued,
        "openRequests": [], "runningChildIds": [], "lastRunOutcome": null, "counters": {}
    })
}

#[test]
fn a_compact_replay_and_a_checkpoint_bring_the_queue() {
    let queued = json!([
        {"inputId": "in1", "text": "a", "mode": "followup", "source": {"kind": "user"}},
        {"inputId": "in2", "text": "b", "mode": "followup", "source": {"kind": "user"}},
    ]);
    let mut store = store();
    frame(
        &mut store,
        json!({"type": "thread_caught_up", "threadId": CHAT, "fold": fold(queued.clone())}),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "in2:queued"]);

    // Lines are missing, and the host's own queue no longer lists in2. It was sent or cancelled, so
    // it is not listed until the missing lines say which.
    feed(
        &mut store,
        json!([{"seq": 9, "type": "checkpoint", "fold": fold(json!([]))}]),
    );
    assert_eq!(deliveries(&store), ["in1:sent"]);

    frame(
        &mut store,
        json!({"type": "thread_reset", "threadId": CHAT}),
    );
    assert_eq!(deliveries(&store), Vec::<String>::new());
}

#[test]
fn repeated_lines_and_an_older_page_never_bring_a_state_back() {
    let mut store = running();
    let late = accepted(4, "in2", json!({}));
    feed(&mut store, json!([late.clone()]));
    let page = json!({"lines": [late.clone()]}).to_string();
    feed(
        &mut store,
        json!([
            {"seq": 5, "type": "run.finished", "runId": "r1", "outcome": "completed"},
            {"seq": 6, "type": "run.started", "runId": "r2", "inputIds": ["in2"]},
            {"seq": 7, "type": "input.delivered", "inputId": "in2", "runId": "r2", "as": "turn", "outcome": "accepted"},
            {"seq": 8, "type": "run.finished", "runId": "r2", "outcome": "completed"},
        ]),
    );
    let settled = ["in1:sent", "in2:sent"];
    assert_eq!(deliveries(&store), settled);
    feed(&mut store, json!([late]));
    assert_eq!(deliveries(&store), settled);
    store
        .ingest_thread_page_json(ENV, CHAT, &page, true)
        .expect("page");
    assert_eq!(deliveries(&store), settled);

    let newer = json!({"page": {"lines": [
        {"seq": 10, "type": "run.started", "runId": "r3", "inputIds": ["in3"]},
        accepted(9, "in3", json!({})),
        accepted(11, "in4", json!({})),
    ]}});
    store
        .ingest_thread_page_json(ENV, CHAT, &newer.to_string(), true)
        .expect("page");
    let joined = ["in1:sent", "in2:sent", "in3:sent", "in4:queued"];
    assert_eq!(deliveries(&store), joined);

    // Lines are missing before this page, so in4 may have been answered.
    let far = json!({"lines": [accepted(40, "in9", json!({}))]});
    store
        .ingest_thread_page_json(ENV, CHAT, &far.to_string(), true)
        .expect("page");
    let known = ["in1:sent", "in2:sent", "in3:sent", "in9:queued"];
    assert_eq!(deliveries(&store), known);
}

#[test]
fn the_sender_key_matches_a_message_with_its_outbox_entry() {
    let session = running().project_bot_session(ENV, "goat").expect("session");
    let message = &session.message_deliveries[0];
    assert_eq!(message.client_request_id.as_deref(), Some("req-in1"));
    assert_eq!(message.state, BotMessageDeliveryState::Sent);
}

#[test]
fn a_long_chat_forgets_old_sent_messages_but_no_queued_one() {
    let mut store = store();
    let mut lines = vec![accepted(1, "first", json!({}))];
    for n in 0..600_u64 {
        lines.push(accepted(
            2 + n,
            &format!("m{n}"),
            json!({"startsRun": true}),
        ));
    }
    feed(&mut store, Value::Array(lines));
    let found = deliveries(&store);
    assert_eq!(found.len(), 512);
    assert_eq!(found[0], "first:queued");
    assert_eq!(found[511], "m599:sent");
}

#[test]
fn a_page_and_the_live_lines_around_it_are_joined() {
    // The chat opened: a live line came first, then the page that ends just before it.
    let mut store = store();
    feed(&mut store, json!([accepted(5, "in3", json!({}))]));
    let page = json!({"lines": [
        accepted(2, "in1", json!({"startsRun": true})),
        {"seq": 3, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
        accepted(4, "in2", json!({})),
    ]});
    store
        .ingest_thread_page_json(ENV, CHAT, &page.to_string(), true)
        .expect("page");
    let joined = ["in1:sent", "in2:queued", "in3:queued"];
    assert_eq!(deliveries(&store), joined);

    // A newer page that overlaps keeps what only the live lines knew.
    let newer = json!({"lines": [
        accepted(5, "in3", json!({})),
        accepted(6, "in4", json!({})),
    ]});
    store
        .ingest_thread_page_json(ENV, CHAT, &newer.to_string(), true)
        .expect("page");
    let all = ["in1:sent", "in2:queued", "in3:queued", "in4:queued"];
    assert_eq!(deliveries(&store), all);

    // An empty page says nothing new, and what waited on a page far behind is unknown now.
    let empty = json!({"lines": []});
    let old = json!({"lines": [accepted(1, "in0", json!({}))]});
    feed(&mut store, json!([accepted(9, "in5", json!({}))]));
    let before = deliveries(&store);
    store
        .ingest_thread_page_json(ENV, CHAT, &empty.to_string(), true)
        .expect("page");
    assert_eq!(deliveries(&store), before);
    let mut fresh = store.clone();
    frame(
        &mut fresh,
        json!({"type": "thread_reset", "threadId": CHAT}),
    );
    feed(&mut fresh, json!([accepted(9, "in5", json!({}))]));
    fresh
        .ingest_thread_page_json(ENV, CHAT, &old.to_string(), true)
        .expect("page");
    assert_eq!(deliveries(&fresh), ["in5:queued"]);
}

#[test]
fn a_message_settled_in_a_replay_gap_is_unknown_until_the_backfill() {
    let gap = |settled: Value| {
        let mut store = running();
        feed(&mut store, json!([accepted(4, "in2", json!({}))]));
        // The connection came back past line 5: only the host's fold tells what waits now.
        frame(
            &mut store,
            json!({"type": "thread_caught_up", "threadId": CHAT, "cursor": {"epoch": "e", "seq": 20},
                   "fold": fold(json!([]))}),
        );
        assert_eq!(deliveries(&store), ["in1:sent"]);
        feed(&mut store, json!([accepted(21, "in3", json!({}))]));
        store
            .ingest_thread_page_json(ENV, CHAT, &json!({"lines": settled}).to_string(), true)
            .expect("backfill");
        deliveries(&store)
    };
    let cancelled =
        json!([{"seq": 5, "type": "input.changed", "inputId": "in2", "cancelled": true}]);
    assert_eq!(gap(cancelled), ["in1:sent", "in3:queued"]);
    let sent = json!([
        {"seq": 5, "type": "input.steering", "inputId": "in2", "runId": "r1"},
        {"seq": 6, "type": "input.delivered", "inputId": "in2", "runId": "r1", "as": "steer", "outcome": "accepted"},
    ]);
    assert_eq!(gap(sent), ["in1:sent", "in2:sent", "in3:queued"]);
    let refused = json!([
        {"seq": 5, "type": "input.steering", "inputId": "in2", "runId": "r1"},
        {"seq": 6, "type": "input.delivered", "inputId": "in2", "runId": "r1", "as": "steer", "outcome": "refused"},
    ]);
    assert_eq!(gap(refused), ["in1:sent", "in2:refused", "in3:queued"]);
}

fn page(store: &mut BotSessionStore, lines: Value) {
    store
        .ingest_thread_page_json(ENV, CHAT, &json!({"lines": lines}).to_string(), true)
        .expect("page");
}

#[test]
fn a_start_that_failed_is_unconfirmed_until_it_is_dropped() {
    let failed = json!([
        accepted(1, "in1", json!({"startsRun": true})),
        {"seq": 2, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
        {"seq": 3, "type": "request.opened", "requestId": "resend:r1", "runId": "r1", "kind": "resend", "summary": "s"},
        {"seq": 4, "type": "run.finished", "runId": "r1", "outcome": "failed"},
    ]);
    let mut live = store();
    feed(&mut live, failed.clone());
    let mut paged = store();
    page(&mut paged, failed);
    for mut store in [live, paged] {
        assert_eq!(deliveries(&store), ["in1:unconfirmed"]);
        let dropped = json!([{"seq": 5, "type": "request.resolved", "requestId": "resend:r1", "outcome": "drop"}]);
        feed(&mut store, dropped);
        assert_eq!(deliveries(&store), Vec::<String>::new());
    }
}

#[test]
fn pages_with_a_hole_between_them_never_show_an_old_wait() {
    // in2 waited at the end of the first page and was answered before the second one.
    let mut store = store();
    page(
        &mut store,
        json!([
            accepted(1, "in1", json!({"startsRun": true})),
            {"seq": 2, "type": "run.started", "runId": "r1", "inputIds": ["in1"]},
            accepted(3, "in2", json!({})),
        ]),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "in2:queued"]);
    page(
        &mut store,
        json!([
            {"seq": 50, "type": "run.started", "runId": "r9", "inputIds": ["in9"]},
            accepted(51, "in10", json!({})),
        ]),
    );
    // in1 went into a turn for good. in2 may have been answered, cancelled or refused.
    assert_eq!(deliveries(&store), ["in1:sent", "in10:queued"]);

    // A later line about in2 settles it, and it keeps its place and its key.
    feed(
        &mut store,
        json!([{"seq": 52, "type": "input.steering", "inputId": "in2", "runId": "r9"}]),
    );
    assert_eq!(
        deliveries(&store),
        ["in1:sent", "in2:queued", "in10:queued"]
    );
    let session = store.project_bot_session(ENV, "goat").expect("session");
    assert_eq!(
        session.message_deliveries[1].client_request_id.as_deref(),
        Some("req-in2")
    );
    feed(
        &mut store,
        json!([{"seq": 53, "type": "input.delivered", "inputId": "in2", "runId": "r9", "as": "steer", "outcome": "unknown"}]),
    );
    assert_eq!(
        deliveries(&store),
        ["in1:sent", "in2:unconfirmed", "in10:queued"]
    );
}

#[test]
fn a_folded_replay_lists_a_waiting_message_again_at_its_checkpoint() {
    let mut store = running();
    feed(&mut store, json!([accepted(4, "in2", json!({}))]));
    // The host left out the work of r1, lines 5 to 29.
    let queued =
        json!([{"inputId": "in2", "text": "b", "mode": "followup", "source": {"kind": "user"}}]);
    let mut settled = fold(queued);
    settled["activeRunId"] = Value::Null;
    settled["activeRunInputIds"] = json!([]);
    feed(
        &mut store,
        json!([
            {"seq": 30, "type": "run.finished", "runId": "r1", "outcome": "completed"},
            {"seq": 31, "type": "checkpoint", "fold": settled},
        ]),
    );
    assert_eq!(deliveries(&store), ["in1:sent", "in2:queued"]);
}

#[test]
fn a_long_chat_keeps_an_old_unconfirmed_message_when_a_page_arrives() {
    let mut store = store();
    let mut lines = vec![
        accepted(1, "held", json!({"startsRun": true})),
        json!({"seq": 2, "type": "run.started", "runId": "r0", "inputIds": ["held"]}),
        json!({"seq": 3, "type": "run.finished", "runId": "r0", "outcome": "unknown"}),
    ];
    for n in 1..=400_u64 {
        let (seq, input, run) = (n * 4, format!("m{n}"), format!("r{n}"));
        lines.push(accepted(seq, &input, json!({"startsRun": true})));
        lines.push(
            json!({"seq": seq + 1, "type": "run.started", "runId": run, "inputIds": [input]}),
        );
        lines.push(json!({"seq": seq + 2, "type": "input.delivered", "inputId": input, "runId": run, "as": "turn", "outcome": "accepted"}));
        lines.push(
            json!({"seq": seq + 3, "type": "run.finished", "runId": run, "outcome": "completed"}),
        );
    }
    feed(&mut store, Value::Array(lines));
    let before = deliveries(&store);
    assert_eq!(before.len(), 401);
    assert_eq!(before[0], "held:unconfirmed");
    page(&mut store, json!([]));
    assert_eq!(deliveries(&store), before);
    page(&mut store, json!([accepted(1604, "next", json!({}))]));
    let after = deliveries(&store);
    assert_eq!(after[..401], before[..]);
    assert_eq!(after[401], "next:queued");
}

#[test]
fn a_replaced_log_starts_the_list_over() {
    // The same line number holds another message: this page is of a new log.
    let mut store = running();
    page(&mut store, json!([accepted(1, "new", json!({}))]));
    assert_eq!(deliveries(&store), ["new:queued"]);

    let caught_up = |epoch: &str| json!({"type": "thread_caught_up", "threadId": CHAT, "cursor": {"epoch": epoch, "seq": 3}, "fold": fold(json!([]))});
    let mut store = running();
    frame(&mut store, caught_up("a"));
    assert_eq!(deliveries(&store), ["in1:sent"]);
    frame(&mut store, caught_up("b"));
    assert_eq!(deliveries(&store), Vec::<String>::new());
}
