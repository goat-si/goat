//! `apps/engine-helper/test/opencode2-session.test.ts` "generated runtime credentials are redacted
//! across streamed chunks", through the core's [crate::sink::EventSink]: [crate::v2::start]
//! registers the server's credentials (`Sink::add_secrets`, the TS `safeHost` wrapper) and a
//! secret split across two text events never reaches the host.

use std::time::Duration;

use goat2_contracts::{ProviderInstanceId, ThreadId};
use goat2_engine_api::EngineEvent;
use goat2_engine_sdk::helper_redaction::HelperRedaction;
use serde_json::json;

use super::fake::{Fake, input, params, settings, tick};
use super::session_tests::{me, status};
use crate::seam::{ExternalServer, StartParams};
use crate::sink::EventSink;

#[tokio::test]
async fn generated_runtime_credentials_are_redacted_across_streamed_chunks() {
    let password = "synthetic-runtime-password";
    let fake = Fake::new().await;
    let (sink, mut events) = EventSink::with_clock(
        ThreadId::new("thread-v2"),
        ProviderInstanceId::new("opencode"),
        HelperRedaction::from_server_password(None, None),
        || "2026-01-01T00:00:00Z".to_owned(),
    );
    let start = StartParams {
        external: Some(ExternalServer {
            url: fake.url.clone(),
            password: password.into(),
        }),
        ..params()
    };
    let session = crate::v2::start(start, sink).await.expect("starts");
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit(
        "session.text.delta",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "synthetic-runtime-"}),
    );
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": password}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    let mut seen = Vec::new();
    let finished = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = events.recv().await {
            let done = matches!(event, EngineEvent::TurnFinished { .. });
            seen.push(event);
            if done {
                return;
            }
        }
    })
    .await;
    assert!(finished.is_ok(), "no turn_finished: {seen:?}");
    let text: String = seen
        .iter()
        .filter_map(|event| match event {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "[redacted]");
    assert!(!format!("{seen:?}").contains(password));
    session.shutdown().await;
}
