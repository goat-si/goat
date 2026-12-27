//! A quoted message through a real host: what the engine is given and what the log keeps
//! (docs/design/devlog/2026-12-25-quote-reply-ux.md).

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, InputAccepted, LogEvent, ThreadId};
use serde_json::{Value, json};

use super::{Host, HostOptions};
use crate::api::WsHost as _;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

const TABLE: &str =
    "| | Nowon | Arts Center |\n|---|---|---|\n| Ending | She wakes up | A wedding |";

fn frame(value: Value) -> ClientFrame {
    serde_json::from_value(value).unwrap()
}

fn send(thread: &ThreadId, key: &str, mode: &str, text: &str, quote: Value) -> ClientFrame {
    frame(json!({
        "type": "send_input", "reqId": key, "clientRequestId": key, "threadId": thread,
        "text": text, "mode": mode, "quotedMessage": quote,
    }))
}

fn accepted(store: &LaneAStore, thread: &ThreadId, key: &str) -> Option<InputAccepted> {
    let lines = store.read_after(thread, 0).unwrap();
    lines.into_iter().find_map(|line| match line.event {
        LogEvent::InputAccepted(input) if input.client_request_id == key => Some(input),
        _ => None,
    })
}

#[tokio::test]
async fn the_engine_reads_the_whole_quoted_message_and_the_log_keeps_the_persons_words() {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let dir = tempfile::tempdir().unwrap();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().into(), 1, "ui-token".into(), "/tmp".into())
    };
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store.clone(), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let started = host
        .command(frame(json!({
            "type": "start_thread", "reqId": "s", "clientRequestId": "s", "kind": "user", "cwd": "/tmp",
            "text": TABLE, "modelSelection": { "instanceId": "codex", "model": "gpt-6-astra" },
        })))
        .await
        .unwrap();
    let thread = started.thread_id.unwrap();
    let texts = |steer: bool| {
        fake.calls().into_iter().find_map(|call| match call {
            FakeCall::Turn { texts, .. } if !steer => Some(texts),
            FakeCall::Steer { texts, .. } if steer => Some(texts),
            _ => None,
        })
    };
    // discipline-allow: test-wall-clock bounded wait for the fake engine to report its turn
    let deadline = Instant::now() + Duration::from_secs(10);
    while texts(false).is_none()
        || host
            .runtime_of(&thread)
            .is_none_or(|rt| rt.active_run.is_none())
    {
        // discipline-allow: test-wall-clock bounded wait for the fake engine to report its turn
        assert!(Instant::now() < deadline, "the turn did not start");
        tokio::task::yield_now().await;
    }
    let first = accepted(&store, &thread, "s").unwrap();
    let quote = json!({ "excerpt": "Nowon · Arts Center", "messageId": first.input_id, "authorLabel": "Jun" });

    // Into the running turn.
    let why = || send(&thread, "k1", "steer", "why?", quote.clone());
    host.command(why()).await.unwrap();
    let steered = texts(true).expect("the steer reached the engine").remove(0);
    assert!(
        steered.starts_with("why?\n\n<quoted_message author=\"Jun\""),
        "{steered}"
    );
    assert!(steered.contains(TABLE), "{steered}");
    let logged = accepted(&store, &thread, "k1").unwrap();
    assert_eq!(logged.text, "why?");
    assert_eq!(serde_json::to_value(logged.quoted_message).unwrap(), quote);
    assert_eq!(host.command(why()).await.unwrap().deduped, Some(true));
    let other = send(
        &thread,
        "k1",
        "steer",
        "why?",
        json!({ "excerpt": "another" }),
    );
    let conflict = host.command(other).await.unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");

    // Queued, then edited: the quote stays with the message.
    let queued = send(&thread, "k2", "followup", "and this?", quote.clone());
    let input = host.command(queued).await.unwrap().input_id.unwrap();
    host.command(frame(json!({
        "type": "edit_queued", "reqId": "e", "clientRequestId": "e", "threadId": thread,
        "inputId": input, "text": "and that?",
    })))
    .await
    .unwrap();
    let fold = store.fold(&thread).unwrap();
    let kept = fold
        .queued_inputs
        .iter()
        .find(|q| q.input_id == input)
        .unwrap();
    assert_eq!(kept.text, "and that?");
    assert_eq!(serde_json::to_value(&kept.quoted_message).unwrap(), quote);

    // A command shows no quote, because the engine gets none. A quote over its limit writes nothing.
    host.command(send(
        &thread,
        "k3",
        "followup",
        "/review now",
        quote.clone(),
    ))
    .await
    .unwrap();
    assert_eq!(
        accepted(&store, &thread, "k3").unwrap().quoted_message,
        None
    );
    let long = json!({ "excerpt": "a".repeat(601) });
    let refused = host
        .command(send(&thread, "k4", "followup", "hi", long))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "invalid_request");
    assert_eq!(accepted(&store, &thread, "k4"), None);
    host.shutdown().await;
}
