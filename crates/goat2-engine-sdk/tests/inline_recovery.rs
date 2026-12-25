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
        duration_ms: None,
        width: None,
        height: None,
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

#[tokio::test]
async fn size_retry_ambiguous_reply_never_resends_or_declines() {
    use goat2_engine_api::SteerResult;
    for method in ["turn/start", "turn/steer"] {
        for image in [false, true] {
            let fixture = Fixture::new(json!({"ambiguousSize":method}));
            let (factory, inputs) = with_image(&fixture);
            let inputs = if image { inputs } else { input("describe") };
            let handle = factory
                .start(fixture.spec(RuntimeMode::FullAccess))
                .await
                .unwrap();
            let mode = settings(RuntimeMode::FullAccess);
            let unknown = if method == "turn/start" {
                matches!(
                    handle.session.start_turn(inputs, &mode).await,
                    TurnStartResult::Unknown { .. }
                )
            } else {
                let TurnStartResult::Accepted { turn_id } =
                    handle.session.start_turn(input("first"), &mode).await
                else {
                    panic!("first start declined")
                };
                matches!(
                    handle.session.steer(&turn_id, inputs).await,
                    SteerResult::Unknown { .. }
                )
            };
            assert_eq!(fixture.frames(method).len(), 1);
            assert!(unknown, "{method}, image={image}");
            handle.session.shutdown().await;
        }
    }
}

#[tokio::test]
async fn size_retry_exhaustion_restores_adopted_continuation() {
    use goat2_contracts::TurnItemBody;
    use goat2_engine_api::EngineEvent;
    let fixture = Fixture::new(
        json!({"rejectFrom":1,"rejectLarge":4,"after":{"turn/start":[[
            {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}},
            {"method":"turn/started","params":{"sessionId":"$sessionId","turnId":"wake"}},
            {"method":"item/completed","params":{"sessionId":"$sessionId","turnId":"wake","item":{"itemId":"note","turnId":"wake","kind":"agentMessage","revision":1,"status":"completed","text":"buffered reply"}}},
            {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"wake","terminal":"completed"}}
        ]]}}),
    );
    let (factory, inputs) = with_image(&fixture);
    let mut handle = factory
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let mode = settings(RuntimeMode::FullAccess);
    assert!(matches!(
        handle.session.start_turn(input("first"), &mode).await,
        TurnStartResult::Accepted { .. }
    ));
    async fn next(handle: &mut goat2_engine_api::EngineHandle) -> EngineEvent {
        tokio::time::timeout(std::time::Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
    }
    let first = loop {
        if let EngineEvent::ContinuationRequested { key, .. } = next(&mut handle).await {
            break key;
        }
    };
    assert!(
        matches!(handle.session.start_turn(inputs,&mode).await, TurnStartResult::Declined{reason} if reason.contains("compression_exhausted"))
    );
    let mut withdrawn = false;
    let restored = loop {
        match next(&mut handle).await {
            EngineEvent::ContinuationWithdrawn { key } if key == first => withdrawn = true,
            EngineEvent::ContinuationRequested { key, .. } => break key,
            _ => {}
        }
    };
    assert!(withdrawn);
    assert_ne!(first, restored);
    assert!(matches!(
        handle
            .session
            .start_continuation(&restored, input("continue"), &mode)
            .await,
        TurnStartResult::Accepted { .. }
    ));
    loop {
        match next(&mut handle).await {
            EngineEvent::ItemCompleted { item, .. } if matches!(&item.body,TurnItemBody::AssistantMessage{text,..} if text=="buffered reply") =>
            {
                break;
            }
            EngineEvent::TurnFinished { .. } => panic!("lost buffered reply"),
            _ => {}
        }
    }
    handle.session.shutdown().await;
}

/// Nine equal pictures and a provider whose limit is less than one of them: lowering four at a time
/// never gets there, because two resends leave one picture as it was.
#[tokio::test]
async fn many_pictures_fit_the_limit_the_provider_states() {
    let picture = |n: u32| {
        let mut seed = n + 1;
        image::RgbImage::from_fn(480, 360, |x, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 27) as u8;
            image::Rgb([(x / 4) as u8 ^ noise, (y / 4) as u8 ^ noise, noise])
        })
    };
    let probe = tempfile_png(&picture(0));
    let one = STANDARD.encode(&probe).len();
    let limit = one * 4 / 5;
    let fixture = Fixture::new(json!({"maxBytes":limit}));
    let mut inputs = input("compare");
    for n in 0..9 {
        let path = fixture.root.join(format!("picture-{n}.png"));
        picture(n).save(&path).unwrap();
        inputs[0].attachments.push(ChatAttachment {
            kind: ChatAttachmentType::Image,
            id: format!("picture-{n}"),
            name: format!("picture-{n}.png"),
            mime_type: "image/png".into(),
            size_bytes: path.metadata().unwrap().len(),
            blob: None,
            duration_ms: None,
            width: None,
            height: None,
        });
    }
    let root = fixture.root.clone();
    let factory = MuseFactory::new().with_attachment_resolver(Arc::new(move |_, attachment| {
        Some(root.join(&attachment.name))
    }));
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
    assert_eq!(
        frames.len(),
        2,
        "one resend is enough when the limit is known"
    );
    assert!(frames[1]["params"].to_string().len() <= limit);
    handle.session.shutdown().await;
}

fn tempfile_png(image: &image::RgbImage) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}
