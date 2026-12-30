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

/// A saved image replaced by a link or a FIFO is refused at once: the turn does not start, nothing
/// behind the link is sent and the read does not wait for a writer.
#[cfg(unix)]
#[tokio::test]
async fn a_swapped_attachment_is_refused() {
    let dir = std::env::temp_dir().join(format!("pi-prompt-swap-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).expect("folder");
    std::fs::write(dir.join("private"), b"SECRET").expect("file");
    std::os::unix::fs::symlink(dir.join("private"), dir.join("link")).expect("link");
    let fifo = std::ffi::CString::new(dir.join("fifo").to_str().expect("path")).expect("path");
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let mut errors = Vec::new();
    for name in ["link", "fifo"] {
        let attachment = serde_json::from_value(json!({
            "type": "image", "id": "att-1", "name": name, "mimeType": "image/png", "sizeBytes": 6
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
        let file = dir.join(name);
        let resolver: AttachmentResolver = Arc::new(move |_, _| Some(file.clone()));
        let read = prompt_payload(&[input], &ThreadId::from("t"), &dir, Some(&resolver)).await;
        errors.push(read.expect_err(name));
    }
    std::fs::remove_dir_all(&dir).expect("cleanup");
    for error in errors {
        assert!(error.contains("not a regular file"), "{error}");
    }
}
