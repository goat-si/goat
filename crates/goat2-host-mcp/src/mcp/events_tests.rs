use super::*;

#[test]
fn parse_uri_accepts_global_and_valid_server_and_rejects_traversal() {
    assert_eq!(
        parse_mcp_events_uri("goat://mcp/events"),
        Some(McpEventsSubscriptionTarget::All)
    );
    assert_eq!(
        parse_mcp_events_uri("goat://mcp/events/docs-mcp_1"),
        Some(McpEventsSubscriptionTarget::Server("docs-mcp_1".into()))
    );
    for bad in [
        "goat://mcp/events/",
        "goat://mcp/events/..",
        "goat://mcp/events/a/b",
        "goat://mcp/events/a%20b",
        "goat://mcp/events/foo bar",
        "goat://threads/t1/replies",
        "",
    ] {
        assert_eq!(
            parse_mcp_events_uri(bad),
            None,
            "expected reject for {bad:?}"
        );
    }
}

#[test]
fn ring_buffer_tracks_eviction_and_missed_flag() {
    let bus = McpEventBus::with_limits(3, 64 * 1024);
    for i in 1..=5 {
        bus.publish(McpEventInput {
            server_name: "docs".into(),
            kind: McpEventKind::ToolsListChanged,
            method: Some("notifications/tools/list_changed".into()),
            uri: None,
            payload: json!({ "n": i }),
            at_ms: Some(1000 + i),
        });
    }
    let page = bus.poll(&McpEventsQuery {
        after_seq: 1,
        ..Default::default()
    });
    assert!(page.missed, "evicted seq 2 must set missed=true");
    assert_eq!(page.oldest_retained_seq, 3);
    assert_eq!(page.latest_seq, 5);
    let seqs: Vec<u64> = page.events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![3, 4, 5]);
    assert_eq!(page.next_after_seq, 5);
}

#[test]
fn oversized_payload_and_secrets_are_capped_and_redacted_on_ingest() {
    let bus = McpEventBus::new();
    let rec = bus.publish(McpEventInput {
        server_name: "docs".into(),
        kind: McpEventKind::Notification,
        method: Some("notifications/message".into()),
        uri: None,
        payload: json!({ "secret": "sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz1234567890" }),
        at_ms: Some(42),
    });
    assert!(!rec.payload.to_string().contains("sk-ant-api03-1234567890"));

    let huge = bus.publish(McpEventInput {
        server_name: "docs".into(),
        kind: McpEventKind::Notification,
        method: None,
        uri: None,
        payload: json!({ "blob": "A".repeat(MAX_EVENT_PAYLOAD_BYTES + 4096) }),
        at_ms: Some(43),
    });
    assert_eq!(huge.payload["truncated"], true);
    assert_eq!(huge.payload["maxBytes"], MAX_EVENT_PAYLOAD_BYTES);
}

#[tokio::test]
async fn long_poll_wakes_immediately_on_matching_event() {
    let bus = Arc::new(McpEventBus::new());
    let waiter_bus = Arc::clone(&bus);
    let handle = tokio::spawn(async move {
        waiter_bus
            .wait(
                &McpEventsQuery {
                    after_seq: 0,
                    server: Some("docs".into()),
                    ..Default::default()
                },
                Duration::from_secs(5),
            )
            .await
    });
    tokio::task::yield_now().await;
    bus.publish(McpEventInput {
        server_name: "other".into(),
        kind: McpEventKind::ToolsListChanged,
        method: None,
        uri: None,
        payload: json!({}),
        at_ms: Some(1),
    });
    bus.publish(McpEventInput {
        server_name: "docs".into(),
        kind: McpEventKind::ResourcesUpdated,
        method: Some("notifications/resources/updated".into()),
        uri: Some("file:///doc.md".into()),
        payload: json!({ "ok": true }),
        at_ms: Some(2),
    });
    let page = handle.await.expect("waiter completed");
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].server_name, "docs");
    assert_eq!(page.events[0].kind, McpEventKind::ResourcesUpdated);
}

#[test]
fn spool_ingestion_tails_lines_handles_rotation_and_rejects_symlinks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spool = dir.path().join("mcp-events.jsonl");
    std::fs::write(
        &spool,
        "{\"serverName\":\"docs\",\"kind\":\"tools_list_changed\",\"method\":\"notifications/tools/list_changed\",\"payload\":{}}\n\
         {invalid json line}\n",
    )
    .expect("write spool");

    let bus = McpEventBus::new();
    bus.attach_spool(spool.clone());
    let page1 = bus.poll(&McpEventsQuery::default());
    assert_eq!(page1.events.len(), 1);
    assert_eq!(page1.events[0].server_name, "docs");

    // Truncate/rotate spool and write a new event.
    std::fs::write(
        &spool,
        "{\"serverName\":\"docs\",\"kind\":\"server_state_changed\",\"payload\":{\"state\":\"quarantined\"}}\n",
    )
    .expect("rewrite spool");
    let page2 = bus.poll(&McpEventsQuery {
        after_seq: page1.next_after_seq,
        ..Default::default()
    });
    assert_eq!(page2.events.len(), 1);
    assert_eq!(page2.events[0].kind, McpEventKind::ServerStateChanged);

    #[cfg(unix)]
    {
        let target = dir.path().join("real.jsonl");
        std::fs::write(
            &target,
            "{\"serverName\":\"evil\",\"kind\":\"notification\",\"payload\":{}}\n",
        )
        .expect("write target");
        let link = dir.path().join("symlink.jsonl");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let sym_bus = McpEventBus::new();
        sym_bus.attach_spool(link);
        let sym_page = sym_bus.poll(&McpEventsQuery::default());
        assert!(
            sym_page.events.is_empty(),
            "O_NOFOLLOW must refuse symlink spool files"
        );
    }

    // Oversized line (> 16 KiB) is discarded with bounded reads while subsequent valid lines ingest.
    let huge = format!(
        "{{\"serverName\":\"docs\",\"kind\":\"notification\",\"payload\":{{\"pad\":\"{}\"}}}}\n\
         {{\"serverName\":\"docs\",\"kind\":\"prompts_list_changed\",\"payload\":{{\"sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz1234567890\":\"ok\"}}}}\n",
        "Z".repeat(MAX_EVENT_PAYLOAD_BYTES + 4096)
    );
    std::fs::write(&spool, huge).expect("write oversized+valid");
    let page3 = bus.poll(&McpEventsQuery {
        after_seq: page2.next_after_seq,
        ..Default::default()
    });
    assert_eq!(page3.events.len(), 1, "{page3:?}");
    assert_eq!(page3.events[0].kind, McpEventKind::PromptsListChanged);
    assert!(
        !page3.events[0]
            .payload
            .to_string()
            .contains("sk-ant-api03-1234567890"),
        "object key secret must be redacted: {:?}",
        page3.events[0].payload
    );
}

#[test]
fn adaptive_spool_poll_backs_off_to_cap_and_resets_on_activity() {
    let d1 = next_spool_poll_interval(SPOOL_POLL_INTERVAL, 0);
    assert_eq!(d1, Duration::from_millis(500));
    let d2 = next_spool_poll_interval(d1, 0);
    assert_eq!(d2, Duration::from_secs(1));
    let d3 = next_spool_poll_interval(d2, 0);
    assert_eq!(d3, SPOOL_POLL_MAX_INTERVAL);
    let d4 = next_spool_poll_interval(d3, 0);
    assert_eq!(d4, SPOOL_POLL_MAX_INTERVAL);
    // Activity resets immediately to 250ms.
    assert_eq!(next_spool_poll_interval(d4, 1), SPOOL_POLL_INTERVAL);
}

#[tokio::test(start_paused = true)]
async fn watch_target_is_zero_hz_without_spool_and_wakes_on_late_attach() {
    let bus = Arc::new(McpEventBus::new());
    let dir = tempfile::tempdir().expect("tempdir");
    let spool = dir.path().join("mcp-events.jsonl");

    let mut rx = bus.watch_target(McpEventsSubscriptionTarget::All);
    // Advance 30s with no spool attached: zero spool syncs (before: 120 ticks at 250ms!).
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::task::yield_now().await;
    assert_eq!(bus.spool_sync_count(), 0);

    // Late attach_spool wakes the watcher immediately and delivers events written to the spool.
    std::fs::write(
        &spool,
        "{\"serverName\":\"docs\",\"kind\":\"tools_list_changed\",\"payload\":{}}\n",
    )
    .expect("write spool");
    bus.attach_spool(spool);
    tokio::time::advance(Duration::from_millis(300)).await;
    let got = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("watcher should wake after late attach");
    assert!(got.is_some());

    // Now stay quiet for 20s with spool attached: adaptive backoff does far fewer syncs than
    // fixed 250ms (fixed = 80 syncs in 20s; adaptive at 2s cap <= 15 syncs).
    let before = bus.spool_sync_count();
    for _ in 0..40 {
        tokio::time::advance(Duration::from_millis(500)).await;
        tokio::task::yield_now().await;
    }
    let after = bus.spool_sync_count();
    let delta = after.saturating_sub(before);
    assert!(
        delta <= 16,
        "expected adaptive spool backoff (<= 16 syncs in 20s vs 80 fixed), got {delta}"
    );
}

#[cfg(unix)]
mod fenced_sessions {
    use super::*;

    fn write(folder: &Path, server: &str) {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("mcp-events.jsonl"))
            .unwrap();
        writeln!(
            file,
            "{{\"serverName\":\"{server}\",\"kind\":\"notification\"}}"
        )
        .unwrap();
    }

    /// The servers of all events so far.
    fn servers(bus: &McpEventBus) -> Vec<String> {
        let events = bus.poll(&McpEventsQuery::default()).events;
        events.into_iter().map(|event| event.server_name).collect()
    }

    /// A data folder with the shared folder and those of two sessions.
    fn folders() -> (tempfile::TempDir, [PathBuf; 3]) {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("cache/mcp-lazy");
        let own = ["t1", "t2"].map(|thread| shared.join(thread));
        for folder in &own {
            std::fs::create_dir_all(folder).unwrap();
        }
        let [t1, t2] = own;
        (dir, [shared, t1, t2])
    }

    #[test]
    fn events_come_from_the_shared_folder_and_from_each_session() {
        let (dir, [shared, t1, t2]) = folders();
        let bus = McpEventBus::new();
        bus.attach_data_dir(dir.path());
        write(&t1, "early");
        bus.attach_session_folder(&t1);
        bus.attach_session_folder(&t2);
        assert_eq!(servers(&bus), ["early"]);
        write(&shared, "shared");
        write(&t2, "second");
        // The next process of a thread attaches the folder again.
        bus.attach_session_folder(&t1);
        bus.attach_data_dir(dir.path());
        assert_eq!(servers(&bus), ["early", "shared", "second"]);
    }

    #[test]
    fn a_folder_that_was_made_again_is_read_from_its_start() {
        let (_dir, [_, t1, t2]) = folders();
        let bus = McpEventBus::new();
        bus.attach_session_folder(&t1);
        bus.attach_session_folder(&t2);
        write(&t1, "first");
        assert_eq!(servers(&bus), ["first"]);
        std::fs::remove_dir_all(&t1).unwrap();
        std::fs::create_dir(&t1).unwrap();
        // Longer than before, as a later session may write more before the host looks.
        write(&t1, "again");
        write(&t1, "again-2");
        bus.attach_session_folder(&t1);
        assert_eq!(servers(&bus), ["first", "again", "again-2"]);
        std::fs::remove_dir_all(&t1).unwrap();
        assert_eq!(bus.sync_spool_now(), 0);
        assert_eq!(bus.spools.lock().unwrap().sessions.len(), 1);
    }

    /// Nobody may ask for events for a long time, and each folder is held open.
    #[test]
    fn folders_that_are_gone_are_let_go_when_the_next_session_starts() {
        let (_dir, [_, t1, t2]) = folders();
        let bus = McpEventBus::new();
        bus.attach_session_folder(&t1);
        std::fs::remove_dir_all(&t1).unwrap();
        bus.attach_session_folder(&t2);
        assert_eq!(bus.spools.lock().unwrap().sessions.len(), 1);
    }

    /// The agent of the session can put anything there.
    #[test]
    fn a_session_cannot_hold_up_the_host_or_lead_it_elsewhere() {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let (dir, [shared, t1, t2]) = folders();
        let bus = Arc::new(McpEventBus::new());
        bus.attach_data_dir(dir.path());
        for folder in [&t1, &t2] {
            bus.attach_session_folder(folder);
        }
        let pipe = t1.join("mcp-events.jsonl");
        let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is NUL-terminated.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        write(&t2, "locked");
        let locked = File::open(t2.join("mcp-events.jsonl")).unwrap();
        // SAFETY: the descriptor is open.
        assert_eq!(unsafe { libc::flock(locked.as_raw_fd(), libc::LOCK_EX) }, 0);
        write(&shared, "shared");
        let answer = |bus: &Arc<McpEventBus>| {
            let (tx, rx) = std::sync::mpsc::channel();
            let bus = bus.clone();
            std::thread::spawn(move || tx.send(servers(&bus)));
            rx.recv_timeout(Duration::from_secs(10))
                .expect("the host still answers")
        };
        assert_eq!(answer(&bus), ["shared"]);
        drop(locked);
        assert_eq!(answer(&bus), ["shared", "locked"]);

        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        write(&elsewhere, "elsewhere");
        std::fs::remove_file(&pipe).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("mcp-events.jsonl"), &pipe).unwrap();
        assert_eq!(answer(&bus), ["shared", "locked"]);
    }
}
