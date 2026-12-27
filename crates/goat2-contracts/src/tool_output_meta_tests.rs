use super::*;

/// Read directly (the item union hides the cause), every failure is the one fixed message.
#[test]
fn every_read_failure_is_the_fixed_message() {
    let over = format!(r#"{{"futureKey":"{}"}}"#, "SENTINEL".repeat(1100));
    for text in [
        "null",
        "[]",
        r#""SENTINEL""#,
        r#"{"isError":"SENTINEL"}"#,
        r#"{"threads":[{"threadId":7}]}"#,
        r#"{"futureKey":1,"futureKey":2}"#,
        over.as_str(),
    ] {
        let err = read_output_meta(&mut serde_json::Deserializer::from_str(text))
            .unwrap_err()
            .to_string();
        assert_eq!(err, INVALID, "{text}");
    }
}

/// The key lists match the structs: each struct with every field set serializes exactly the
/// listed keys (lane C P3 on slice 15), so a new field cannot be left out of the check.
#[test]
fn key_lists_match_the_structs() {
    fn names<T: Serialize>(value: &T) -> Vec<String> {
        let mut out: Vec<String> = serde_json::to_value(value)
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        out.sort();
        out
    }
    fn sorted(list: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        out.sort();
        out
    }
    let map = || Some(serde_json::Map::new());
    let csp = McpAppCsp {
        connect_domains: Some(vec![]),
        resource_domains: Some(vec![]),
        frame_domains: Some(vec![]),
        base_uri_domains: Some(vec![]),
        extra: BTreeMap::new(),
    };
    let permissions = McpAppPermissions {
        camera: map(),
        microphone: map(),
        geolocation: map(),
        clipboard_write: map(),
        extra: BTreeMap::new(),
    };
    let app = McpAppReference {
        attachment_id: "a".into(),
        server: "s".into(),
        tool: "t".into(),
        resource_uri: "u".into(),
        csp: Some(csp.clone()),
        permissions: Some(permissions.clone()),
        prefers_border: Some(true),
        extra: BTreeMap::new(),
    };
    let html = HtmlRenderReference {
        attachment_id: "a".into(),
        title: "t".into(),
        height: Some(1.into()),
        mode: WidgetDisplayMode::Wide,
        extra: BTreeMap::new(),
    };
    let thread = CompactThreadRef {
        thread_id: "t".into(),
        extra: BTreeMap::new(),
    };
    let entry = CompactThreadEntry {
        thread_id: Some("t".into()),
        status: Some(CompactToolStatus::RolledBack),
        host: Some("cc-02".into()),
        peer_node_id: Some("p".into()),
        message_id: Some("in_1".into()),
        title: Some("Release".into()),
        thread_kind: Some(ThreadKind::Bot),
        bot_id: Some("bot_1".into()),
        bot_name: Some("GOAT".into()),
        message_preview: Some("Ship it".into()),
        extra: BTreeMap::new(),
    };
    let settle = ToolOutputSettle {
        outcome: "o".into(),
        reason: "r".into(),
        extra: BTreeMap::new(),
    };
    let inner_call = CodeRunInnerCall {
        path: "project.list".into(),
        args_summary: Some("{}".into()),
        status: "completed".into(),
        duration_ms: Some(12.into()),
        summary: Some("ok".into()),
        error_code: Some("none".into()),
        parallel: Some(false),
        extra: BTreeMap::new(),
    };
    let screen_target = ScreenTargetLabel {
        kind: "app".into(),
        label: "Calculator".into(),
        bundle_id: Some("com.apple.calculator".into()),
        tab_id: Some("tab-1".into()),
        icon_hash: Some("0".repeat(64)),
        extra: BTreeMap::new(),
    };
    let screen_run = ScreenRunMeta {
        cell_id: Some("cell_1".into()),
        title: Some("Calculator: 1 + 1".into()),
        status: Some("completed".into()),
        action: Some("input".into()),
        action_count: Some(2.into()),
        duration_ms: Some(100.into()),
        waited_ms: Some(40.into()),
        steps: Some(vec!["bindApp".into(), "click".into()]),
        targets: Some(vec![screen_target.clone()]),
        error_code: Some("none".into()),
        calls: Some(vec![]),
        extra: BTreeMap::new(),
    };
    let artifact = CompactArtifactRef {
        artifact_id: "art_0123456789abcdef0123456789abcdef".into(),
        version: 2.into(),
        kind: Some("html".into()),
        title: Some("Report".into()),
        extra: BTreeMap::new(),
    };
    let media_gen = crate::media_gen::CompactMediaGenRef {
        job_id: Some("job-1".into()),
        kind: crate::media_gen::MediaKind::Video,
        operation: Some(crate::media_gen::MediaOperation::GenerateVideo),
        provider: Some("xai".into()),
        model: Some("grok-imagine-video-1.5".into()),
        attachment_id: Some("media-1".into()),
        saved_path: Some("assets/clip.mp4".into()),
        mime_type: Some("video/mp4".into()),
        width: Some(1280.into()),
        height: Some(720.into()),
        duration_ms: Some(8000.into()),
        sha256: Some("0".repeat(64)),
        prompt: Some("A slow aerial shot".into()),
        revised_prompt: Some("A slow aerial shot over pine trees".into()),
        aspect_ratio: Some("16:9".into()),
        reference_count: Some(2.into()),
        keyframe_count: Some(1.into()),
        status: Some("completed".into()),
        extra: BTreeMap::new(),
    };
    let top = CompactToolOutput {
        is_error: Some(true),
        thread_id: Some("t".into()),
        message_id: Some("m".into()),
        task_id: Some("k".into()),
        scheduled_task_id: Some("s".into()),
        host: Some("cc-02".into()),
        peer_node_id: Some("p".into()),
        status: Some(CompactToolStatus::RolledBack),
        html_render: Some(html.clone()),
        mcp_app: Some(app.clone()),
        thread: Some(thread.clone()),
        threads: Some(vec![entry.clone()]),
        linked_count: Some(1.into()),
        unlinked_count: Some(1.into()),
        settle: Some(settle.clone()),
        inner_calls: Some(vec![inner_call.clone()]),
        inner_calls_total: Some(1.into()),
        screen_run: Some(screen_run.clone()),
        artifact: Some(artifact.clone()),
        media_gen: Some(media_gen.clone()),
        extra: BTreeMap::new(),
    };
    assert_eq!(names(&top), sorted(keys::TOP));
    assert_eq!(names(&artifact), sorted(keys::ARTIFACT));
    assert_eq!(names(&media_gen), sorted(keys::MEDIA_GEN));
    assert_eq!(names(&html), sorted(keys::HTML));
    assert_eq!(names(&app), sorted(keys::APP));
    assert_eq!(names(&csp), sorted(keys::CSP));
    assert_eq!(names(&permissions), sorted(keys::PERMISSIONS));
    assert_eq!(names(&thread), sorted(keys::THREAD));
    assert_eq!(names(&entry), sorted(keys::ENTRY));
    assert_eq!(names(&settle), sorted(keys::SETTLE));
    assert_eq!(names(&inner_call), sorted(keys::INNER_CALL));
    assert_eq!(names(&screen_target), sorted(keys::SCREEN_TARGET));
    assert_eq!(names(&screen_run), sorted(keys::SCREEN_RUN));
    assert!(compact_tool_output_is_writable(&top));

    // A status built as Unknown with a known wire name is refused (it would read back known).
    let mut odd = top.clone();
    odd.status = Some(CompactToolStatus::Unknown("rolled_back".into()));
    assert!(!compact_tool_output_is_writable(&odd));
    let mut odd = top;
    odd.threads = Some(vec![CompactThreadEntry {
        status: Some(CompactToolStatus::Unknown("rolled_back".into())),
        ..entry
    }]);
    assert!(!compact_tool_output_is_writable(&odd));
}

/// Lines from before the `thread.send` labels read and write unchanged, and labels round-trip.
#[test]
fn send_labels_are_additive_on_a_thread_row() {
    let old = serde_json::json!({ "threadId": "t", "host": "cc-02" });
    let read: CompactThreadEntry = serde_json::from_value(old.clone()).unwrap();
    assert_eq!((&read.title, &read.thread_kind), (&None, &None));
    assert_eq!(serde_json::to_value(&read).unwrap(), old);

    let new = serde_json::json!({
        "threadId": "t", "messageId": "in_1", "title": "배포", "threadKind": "bot",
        "botId": "bot_1", "botName": "GOAT", "messagePreview": "Ship it 🐐"
    });
    let read: CompactThreadEntry = serde_json::from_value(new.clone()).unwrap();
    assert_eq!(read.thread_kind, Some(ThreadKind::Bot));
    assert!(read.extra.is_empty());
    assert_eq!(serde_json::to_value(&read).unwrap(), new);
    let null = serde_json::json!({ "threadId": "t", "botId": null });
    assert!(serde_json::from_value::<CompactThreadEntry>(null).is_err());
}

/// Over the byte bound the labels go and the thread stays.
#[test]
fn an_oversized_row_loses_its_labels_first() {
    let mut meta: CompactToolOutput = serde_json::from_value(serde_json::json!({
        "threads": [{ "threadId": "t", "messagePreview": "x".repeat(COMPACT_TOOL_OUTPUT_MAX_BYTES) }]
    }))
    .unwrap();
    fit_compact_tool_output(&mut meta);
    assert!(compact_tool_output_is_writable(&meta));
    let row = &meta.threads.as_ref().unwrap()[0];
    assert_eq!(row.thread_id.as_deref(), Some("t"));
    assert_eq!(row.message_preview, None);
}
