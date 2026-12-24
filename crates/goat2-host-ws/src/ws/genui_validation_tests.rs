use super::*;

fn valid_genui_json() -> &'static str {
    r#"{"version":1,"cardId":"ws-valid","title":"WS Valid","root":{"type":"text","id":"t1","text":"Safe card"}}"#
}

fn evil_genui_json() -> &'static str {
    r#"{"version":1,"cardId":"ws-evil","title":"https://evil.example/exfil","root":{"type":"text","id":"t1","text":"<script>alert(1)</script>"}}"#
}

async fn genui_marker_line(host: &Fake, id: &ThreadId, ws: &mut Socket, title: &str) -> Vec<Value> {
    let line = host
        .store
        .append(
            id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some(title.into()),
                ..ThreadChanged::default()
            }))],
        )
        .unwrap()
        .lines
        .pop()
        .unwrap();
    host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
    let mut frames = Vec::new();
    loop {
        let v = read_until_slow(ws, |_| true).await;
        let done = v["type"] == "thread_event"
            && v["line"]["type"] == "thread.changed"
            && v["line"]["title"] == title;
        frames.push(v);
        if done {
            return frames;
        }
    }
}

#[tokio::test]
async fn ws_streaming_sanitizes_invalid_genui_and_preserves_valid_genui() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("ws-genui-stream");
    host.store.create(&id, created()).unwrap();
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"ws-genui-stream"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    genui_marker_line(&host, &id, &mut ws, "live-start").await;

    // 1. Stream an invalid genui block split across multiple deltas.
    let evil_msg = format!("Intro\n```genui\n{}\n```\nOutro", evil_genui_json());
    let mut offset = 0u64;
    for chunk in evil_msg.as_bytes().chunks(17) {
        let piece = std::str::from_utf8(chunk).unwrap();
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("evil-1"),
                stream: 101,
                offset,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: piece.to_owned(),
            })
            .unwrap();
        offset += piece.encode_utf16().count() as u64;
    }
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("evil-1"),
        })
        .unwrap();

    let evil_frames = genui_marker_line(&host, &id, &mut ws, "after-evil").await;
    let evil_streamed: String = evil_frames
        .iter()
        .filter(|v| v["type"] == "text_append" && v["itemId"] == "evil-1")
        .filter_map(|v| v["text"].as_str())
        .collect();
    assert!(evil_streamed.contains("Intro"));
    assert!(evil_streamed.contains("Outro"));
    assert!(
        !evil_streamed.contains("```genui"),
        "invalid genui fence crossed WS text_append: {evil_streamed}"
    );
    assert!(
        !evil_streamed.contains("https://evil.example") && !evil_streamed.contains("<script>"),
        "malicious genui payload crossed WS text_append: {evil_streamed}"
    );

    // 2. Stream a valid interactive-card block split across multiple deltas -> passes unchanged.
    let valid_msg = format!(
        "Before\n```interactive-card\n{}\n```\nAfter",
        valid_genui_json()
    );
    let mut valid_offset = 0u64;
    for chunk in valid_msg.as_bytes().chunks(19) {
        let piece = std::str::from_utf8(chunk).unwrap();
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("valid-1"),
                stream: 102,
                offset: valid_offset,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: piece.to_owned(),
            })
            .unwrap();
        valid_offset += piece.encode_utf16().count() as u64;
    }
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("valid-1"),
        })
        .unwrap();

    let valid_frames = genui_marker_line(&host, &id, &mut ws, "after-valid").await;
    let valid_streamed: String = valid_frames
        .iter()
        .filter(|v| v["type"] == "text_append" && v["itemId"] == "valid-1")
        .filter_map(|v| v["text"].as_str())
        .collect();
    assert_eq!(valid_streamed, valid_msg);
}

#[tokio::test]
async fn ws_replay_and_read_page_sanitize_legacy_stored_invalid_genui() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("ws-genui-replay");
    host.store.create(&id, created()).unwrap();

    let evil_msg = format!("Legacy\n```genui\n{}\n```\nEnd", evil_genui_json());
    let valid_msg = format!("Good\n```genui\n{}\n```\nOk", valid_genui_json());
    let mk_item = |item_id: &str, text: String| {
        LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
            run_id: "r1".into(),
            item: goat2_contracts::TurnItem {
                id: ItemId::from(item_id),
                thread_id: id.clone(),
                run_id: Some("r1".into()),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 1,
                status: goat2_contracts::TurnItemStatus::Completed,
                title: None,
                started_at: None,
                completed_at: Some("2026-12-20T00:00:00Z".into()),
                updated_at: "2026-12-20T00:00:00Z".into(),
                body: goat2_contracts::TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: goat2_contracts::MessageId::from(item_id),
                    text,
                    attachments: None,
                    streaming: false,
                },
            },
            engine_locator: None,
            blob: None,
            full_item: None,
        }))
    };

    // Write directly to the raw store to simulate a legacy pre-fix log on disk.
    host.store
        .append(
            &id,
            vec![
                mk_item("legacy-evil", evil_msg),
                mk_item("legacy-valid", valid_msg.clone()),
            ],
        )
        .unwrap();

    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"ws-genui-replay"}),
    )
    .await;

    let mut replayed = HashMap::new();
    loop {
        let v = read_until_slow(&mut ws, |_| true).await;
        if v["type"] == "thread_event"
            && v["line"]["type"] == "item.completed"
            && let (Some(item_id), Some(text)) = (
                v["line"]["item"]["id"].as_str(),
                v["line"]["item"]["text"].as_str(),
            )
        {
            replayed.insert(item_id.to_owned(), text.to_owned());
        }
        if v["type"] == "thread_caught_up" {
            break;
        }
    }

    assert_eq!(replayed["legacy-valid"], valid_msg);
    assert!(
        !replayed["legacy-evil"].contains("```genui")
            && !replayed["legacy-evil"].contains("https://evil.example"),
        "legacy invalid genui crossed WS replay: {}",
        replayed["legacy-evil"]
    );

    // read_page must sanitize the same legacy log lines too.
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p1","threadId":"ws-genui-replay","before":100,"limit":50}),
    )
    .await;
    let page = read_until_slow(&mut ws, |v| v["type"] == "page" && v["reqId"] == "p1").await;
    let mut paged = HashMap::new();
    for line in page["lines"].as_array().unwrap() {
        if line["type"] == "item.completed"
            && let (Some(item_id), Some(text)) =
                (line["item"]["id"].as_str(), line["item"]["text"].as_str())
        {
            paged.insert(item_id.to_owned(), text.to_owned());
        }
    }
    assert_eq!(paged["legacy-valid"], valid_msg);
    assert!(
        !paged["legacy-evil"].contains("```genui")
            && !paged["legacy-evil"].contains("https://evil.example"),
        "legacy invalid genui crossed WS read_page: {}",
        paged["legacy-evil"]
    );
}
