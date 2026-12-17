mod muse_native_support;

use base64::{Engine, engine::general_purpose::STANDARD};
use goat2_contracts::{ChatAttachment, ChatAttachmentType, RuntimeMode};
use goat2_engine_api::{EngineFactory, EngineInput, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::json;
use std::sync::Arc;

fn with_image(fixture: &Fixture) -> (MuseFactory, Vec<EngineInput>) {
    let path = fixture.root.join("sample.png");
    image::RgbImage::from_fn(512, 384, |x, y| {
        image::Rgb([(x * y) as u8, (x ^ y) as u8, (x + 7 * y) as u8])
    })
    .save(&path)
    .unwrap();
    let mut inputs = input("describe");
    inputs[0].attachments.push(ChatAttachment {
        kind: ChatAttachmentType::Image,
        id: "image".into(),
        name: "sample.png".into(),
        mime_type: "image/png".into(),
        size_bytes: path.metadata().unwrap().len(),
        blob: None,
    });
    (
        MuseFactory::new().with_attachment_resolver(Arc::new(move |_, _| Some(path.clone()))),
        inputs,
    )
}

#[tokio::test]
async fn rejected_image_retries_in_place() {
    let fixture = Fixture::new(json!({"rejectLarge":1}));
    let (factory, inputs) = with_image(&fixture);
    let handle = factory
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let result = handle
        .session
        .start_turn(inputs, &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(result, TurnStartResult::Accepted { .. }),
        "{result:?}"
    );
    let frames = fixture.frames("turn/start");
    assert_eq!(frames.len(), 2);
    let first = &frames[0]["params"];
    let retry = &frames[1]["params"];
    assert_ne!(frames[0]["id"], frames[1]["id"]);
    assert_eq!(first["commandId"], retry["commandId"]);
    assert_eq!(first["sessionId"], retry["sessionId"]);
    assert_eq!(first["input"][0], retry["input"][0]);
    let part = &retry["input"][1];
    assert_eq!(part["mediaType"], "image/jpeg");
    let data = part["base64Data"].as_str().unwrap();
    assert!(data.len() * 100 <= first["input"][1]["base64Data"].as_str().unwrap().len() * 95);
    let decoded = image::load_from_memory(&STANDARD.decode(data).unwrap()).unwrap();
    assert!(decoded.width() < 512 && decoded.height() < 384);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn text_rejection_never_retries() {
    let fixture = Fixture::new(json!({"rejectLarge":1}));
    let handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let result = handle
        .session
        .start_turn(input("describe"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(result, TurnStartResult::Declined { reason } if reason.contains("payload_too_large"))
    );
    assert_eq!(fixture.frames("turn/start").len(), 1);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn exhaustion_preserves_session_for_next_prompt() {
    let fixture = Fixture::new(json!({"rejectLarge":3}));
    let (factory, inputs) = with_image(&fixture);
    let handle = factory
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let settings = settings(RuntimeMode::FullAccess);
    let result = handle.session.start_turn(inputs, &settings).await;
    assert!(
        matches!(&result, TurnStartResult::Declined { reason } if reason.contains("compression_exhausted")),
        "{result:?}"
    );
    let frames = fixture.frames("turn/start");
    assert_eq!(frames.len(), 3);
    for pair in frames.windows(2) {
        let size = |n: usize| {
            pair[n]["params"]["input"][1]["base64Data"]
                .as_str()
                .unwrap()
                .len()
        };
        assert!(size(1) * 100 <= size(0) * 95);
    }
    assert!(matches!(
        handle.session.start_turn(input("next"), &settings).await,
        TurnStartResult::Accepted { .. }
    ));
    assert_eq!(fixture.frames("session/start").len(), 1);
    assert_eq!(
        fixture.frames("turn/start")[3]["params"]["sessionId"],
        handle.engine_ref.id
    );
    handle.session.shutdown().await;
}

mod send_gate_support;

#[tokio::test]
async fn retry_requires_a_new_permit() {
    let fixture = Fixture::new(json!({"rejectLarge":1}));
    let (factory, inputs) = with_image(&fixture);
    let handle = factory
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let gate = send_gate_support::TestGate::held();
    gate.release(1);
    let settings = settings(RuntimeMode::FullAccess);
    let (result, ()) = tokio::join!(
        handle
            .session
            .start_turn_gated(inputs, &settings, Some(gate.as_gate())),
        async {
            send_gate_support::until(
                || gate.acquired() == 1 && gate.waiting() == 1,
                "retry permit",
            )
            .await;
            gate.set_refuse(true);
            gate.release(1);
        }
    );
    assert!(
        matches!(result, TurnStartResult::Declined { reason } if reason == goat2_engine_api::SEND_REFUSED_MEMORY_WITHDRAWN)
    );
    assert_eq!(fixture.frames("turn/start").len(), 1);
    handle.session.shutdown().await;
}
