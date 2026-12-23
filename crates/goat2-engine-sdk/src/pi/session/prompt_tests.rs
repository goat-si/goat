use super::*;

/// A 1280 by 720 picture that is two megabytes on disk costs its pixels, not its base64 text.
#[tokio::test]
async fn a_pending_image_costs_its_pixels() {
    let dir = std::env::temp_dir().join(format!("pi-prompt-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).expect("folder");
    let file = dir.join("shot.png");
    let mut png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
    png.extend(1280u32.to_be_bytes());
    png.extend(720u32.to_be_bytes());
    png.resize(2 * 1024 * 1024, 0xa5);
    std::fs::write(&file, &png).expect("image");
    let attachment = serde_json::from_value(json!({
        "type": "image", "id": "att-1", "name": "shot.png", "mimeType": "image/png",
        "sizeBytes": png.len()
    }))
    .expect("attachment");
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "input".into(),
        text: "look".into(),
        attachments: vec![attachment],
    };
    let resolver: AttachmentResolver = Arc::new(move |_, _| Some(file.clone()));
    let (_, images, tokens) = prompt_payload(&[input], &ThreadId::from("t"), &dir, Some(&resolver))
        .await
        .expect("payload");
    std::fs::remove_dir_all(&dir).expect("cleanup");
    let base64_chars = images[0]["data"].as_str().expect("data").len();
    assert!(base64_chars / 4 > 600_000);
    assert!((1_229..1_400).contains(&tokens), "{tokens}");
}
