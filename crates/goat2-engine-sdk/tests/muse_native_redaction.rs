//! Redaction through the native Muse session: a short `Bearer` token split across Muse deltas reaches the host
//! only as `Bearer [redacted]`, in the stream and in the completed item (engine-helper redact.ts createSafeHost).
mod muse_native_support;
use std::time::Duration;

use goat2_contracts::{RuntimeMode, TurnItemBody};
use goat2_engine_api::{EngineEvent, EngineFactory, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::{Value, json};

fn frame(method: &str, mut params: Value) -> Value {
    params["sessionId"] = json!("$sessionId");
    params["turnId"] = json!("$turnId");
    json!({ "method": method, "params": params })
}

#[tokio::test]
async fn a_split_short_bearer_token_never_reaches_the_host() {
    let message = |status: &str, revision: u32, text: &str| json!({"itemId":"m","turnId":"$turnId","kind":"agentMessage","revision":revision,"status":status,"text":text});
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        frame("item/started", json!({"item": message("inProgress", 1, "")})),
        frame("item/delta", json!({"itemId":"m","delta":"use Bea"})),
        frame("item/delta", json!({"itemId":"m","delta":"rer ab"})),
        frame("item/delta", json!({"itemId":"m","delta":"c please"})),
        frame("item/completed", json!({"item": message("completed", 2, "use Bearer abc please")})),
        frame("turn/completed", json!({"terminal":"completed"}))
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let mut streamed = String::new();
    let mut item_text = None;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap();
        match event {
            EngineEvent::TextDelta { text, .. } => streamed.push_str(&text),
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::AssistantMessage { text, .. } = &item.body {
                    item_text = Some(text.clone());
                }
            }
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. } => break,
            _ => {}
        }
    }
    assert!(!streamed.contains("abc"), "{streamed}");
    assert_eq!(streamed, "use Bearer [redacted] please");
    let item_text = item_text.unwrap_or_default();
    assert!(!item_text.contains("abc"), "{item_text}");
    assert_eq!(fixture.frames("turn/start").len(), 1);
    handle.session.shutdown().await;
}
