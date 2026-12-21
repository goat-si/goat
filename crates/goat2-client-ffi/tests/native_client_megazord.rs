//! End-to-end integration & 100-agent stress tests for GOAT 2 Native `M1-INT`:
//! Megazord Integration, Rust-Internal Zero-Ping-Pong Pipeline & FFI Boundary Telemetry.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use goat2_client_ffi::CacheReadClass;
use goat2_client_ffi::cache_shell_ffi::{
    FfiShellCardCountFilter, FfiShellCardPageQuery, default_cache_shell_config,
};
use goat2_client_ffi::default_conversation_cache_config;
use goat2_client_ffi::domains_parity_ffi::FfiParityRpcRequest;
use goat2_client_ffi::native_client_ffi::{
    FfiBoundaryMetrics, FfiNativeClientChange, FfiNativeClientConfig, FfiNativeListenerError,
    FfiNativeWakeSignal, NativeClientHandle, NativeClientWakeListener,
    default_native_client_config,
};
use goat2_client_ffi::rpc_ffi::{FfiRpcRequestSpec, FfiStreamTopic};
use goat2_client_ffi::supervisor_ffi::{FfiSupervisorHostInput, FfiSupervisorSurface};
use goat2_client_ffi::thread_session_ffi::{FfiActivityFilter, FfiActivityTab, FfiClientSurface};
use goat2_client_ffi::workspace_ffi::{FfiThreadListFilter, FfiThreadSortMode};

struct CountingWakeListener {
    wakes: AtomicU64,
    last_revision: AtomicU64,
    should_fail: AtomicBool,
    should_panic: AtomicBool,
}

impl Default for CountingWakeListener {
    fn default() -> Self {
        Self {
            wakes: AtomicU64::new(0),
            last_revision: AtomicU64::new(0),
            should_fail: AtomicBool::new(false),
            should_panic: AtomicBool::new(false),
        }
    }
}

impl NativeClientWakeListener for CountingWakeListener {
    fn on_native_changes_available(
        &self,
        signal: FfiNativeWakeSignal,
    ) -> Result<(), FfiNativeListenerError> {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        self.last_revision.store(signal.revision, Ordering::SeqCst);
        if self.should_panic.load(Ordering::SeqCst) {
            panic!("simulated foreign wake panic");
        }
        if self.should_fail.load(Ordering::SeqCst) {
            return Err(FfiNativeListenerError::Failed {
                reason: "simulated listener rejection".into(),
            });
        }
        Ok(())
    }
}

fn make_test_handle(dir: &tempfile::TempDir) -> Arc<NativeClientHandle> {
    let conv_path = dir.path().join("conversations.sqlite");
    let mut cfg: FfiNativeClientConfig =
        default_native_client_config(conv_path.to_string_lossy().into_owned());
    cfg.conversation_cache = default_conversation_cache_config();
    cfg.shell_cache = default_cache_shell_config();
    NativeClientHandle::new(cfg).expect("construct NativeClientHandle")
}

#[test]
fn duplicate_ffi_contracts_are_consolidated_into_canonical_types() {
    // Compile-time proof that FfiSupervisorSurface == FfiClientSurface and
    // FfiParityRpcRequest == FfiRpcRequestSpec (zero duplicate UniFFI DTOs).
    let surface: FfiClientSurface = FfiSupervisorSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-1".into(),
    };
    let req: FfiRpcRequestSpec = FfiParityRpcRequest {
        environment_id: "env-1".into(),
        method: "thread.list".into(),
        params_json: "{}".into(),
        timeout_ms: Some(5_000),
    };
    assert_eq!(req.method, "thread.list");
    assert!(matches!(surface, FfiClientSurface::Thread { .. }));
}

#[test]
fn hundred_agent_2000_eps_zero_ping_pong_stress_proof() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let listener = Arc::new(CountingWakeListener::default());
    let sub_id = handle
        .subscribe_wake(Arc::clone(&listener) as Arc<dyn NativeClientWakeListener>)
        .expect("subscribe wake");

    let env_id = "env-stress".to_owned();
    let socket_id = "sock-stress-1".to_owned();

    // Register host in supervisor and attach socket directly through unified handle.
    handle
        .supervisor()
        .upsert_host(FfiSupervisorHostInput {
            environment_id: env_id.clone(),
            display_name: "Stress Host".into(),
            role: goat2_client_ffi::supervisor_ffi::FfiSupervisorHostRole::Primary,
            connection_kind:
                goat2_client_ffi::supervisor_ffi::FfiSupervisorConnectionKind::DirectLan,
            is_hub: false,
            enabled: true,
            reachability:
                goat2_client_ffi::supervisor_ffi::FfiSupervisorPeerReachability::Reachable,
            server_version: Some("2.0.0".into()),
            drain_state: goat2_client_ffi::supervisor_ffi::FfiSupervisorDrainState::Active,
            route_preference: goat2_client_ffi::supervisor_ffi::FfiSupervisorRoutePreference::Auto,
            direct_addresses: Vec::new(),
            last_seen_ms: Some(1_000),
        })
        .expect("upsert host");

    let attach = handle
        .attach_socket(env_id.clone(), socket_id.clone(), 1_000)
        .expect("attach socket");
    let epoch = attach.attachment_epoch;

    // Subscribe stream for all 100 threads on the attached socket.
    let sub_frame = handle
        .rpc()
        .subscribe(
            "scope-fleet".into(),
            socket_id.clone(),
            epoch,
            FfiStreamTopic {
                environment_id: env_id.clone(),
                topic: "thread_stream".into(),
                cursor: None,
            },
            None,
        )
        .expect("subscribe stream");
    let rpc_sub_id = sub_frame.subscription_id.expect("subscription_id");

    // Focus thread-000 as the 1 active visible thread; threads 001..099 are offscreen.
    let active_thread = "thread-000".to_owned();
    handle
        .set_active_surface(
            FfiClientSurface::Thread {
                environment_id: env_id.clone(),
                thread_id: active_thread.clone(),
            },
            1_010,
        )
        .expect("set active surface");

    // Drain setup changes and reset benchmark metrics so counters measure the exact 2,000 events/s burst.
    let _ = handle.drain_changes(0).expect("drain setup");
    handle.reset_ffi_metrics();
    listener.wakes.store(0, Ordering::SeqCst);

    // Pump 2,000 events across 1 simulated second (1_000..=2_000 ms, 0.5ms cadence) across
    // 100 simulated threads (20 events per thread = 20 active visible + 1,980 offscreen).
    let mut offsets = [0u64; 100];
    let mut seqs = [0u64; 100];
    let mut total_visible_emitted = String::new();

    for tick in 0..2_000u64 {
        let idx = (tick % 100) as usize;
        let thread_id = format!("thread-{idx:03}");
        let now_ms = 2_000 + (tick / 2); // 2,000 events spanning 1,000ms (2,000 events/s)
        seqs[idx] += 1;
        let chunk = format!("t{idx:03}-tok{:02} ", seqs[idx]);
        let offset = offsets[idx];
        offsets[idx] += chunk.encode_utf16().count() as u64;
        if idx == 0 {
            total_visible_emitted.push_str(&chunk);
        }

        let is_final = seqs[idx] == 20;
        let raw_json = serde_json::json!({
            "type": "text_append",
            "subId": rpc_sub_id,
            "threadId": thread_id,
            "itemId": format!("item-{idx:03}"),
            "offset": offset,
            "text": chunk,
            "streamKind": "assistant",
            "isFinal": is_final,
            "title": format!("Agent {idx:03}"),
            "needsYou": idx % 10 == 1
        })
        .to_string();

        handle
            .ingest_raw_frame(env_id.clone(), socket_id.clone(), epoch, raw_json, now_ms)
            .expect("ingest raw frame");
    }

    // Flush any remaining OPT-7 foreground/offscreen coalescing windows inside Rust.
    handle
        .flush_coalesced(3_500)
        .expect("flush coalesced windows");

    // Drain unified changes within the 64 KiB budget until !has_more.
    let mut drained_visible_text = String::new();
    let mut drained_offscreen_text_events = 0u64;
    let mut batches = 0u64;
    loop {
        let batch = handle.drain_changes(64 * 1024).expect("drain changes");
        batches += 1;
        assert!(
            batch.approx_bytes <= 64 * 1024 || batch.changes.len() == 1,
            "batch exceeded 64 KiB budget: {} bytes ({} changes)",
            batch.approx_bytes,
            batch.changes.len()
        );
        for change in &batch.changes {
            if let FfiNativeClientChange::VisibleThreadDelta {
                thread_id, text, ..
            } = change
            {
                if thread_id == &active_thread {
                    drained_visible_text.push_str(text);
                } else {
                    drained_offscreen_text_events += 1;
                }
            }
        }
        if !batch.has_more {
            break;
        }
    }

    // 1. Zero offscreen text floods crossed FFI!
    assert_eq!(
        drained_offscreen_text_events, 0,
        "offscreen thread text must NEVER flood across FFI"
    );
    // 2. Active visible thread text arrived 100% intact!
    assert_eq!(drained_visible_text, total_visible_emitted);

    // 3. Streaming Markdown session for active visible thread stayed in sync inside Rust!
    let md_snapshot = handle
        .active_markdown_snapshot()
        .expect("active markdown snapshot")
        .expect("active markdown session must exist for visible thread");
    assert!(
        !md_snapshot.committed_blocks.is_empty() || !md_snapshot.tail_blocks.is_empty(),
        "streaming markdown must reflect active thread tokens"
    );

    // 4. All 100 thread states synchronized inside WorkspaceHandle!
    let list_snapshot = handle
        .workspace()
        .query_threads(FfiThreadListFilter {
            environment_id: Some(env_id.clone()),
            project_id: None,
            folder_key: None,
            search_query: None,
            ownership: goat2_client_ffi::workspace_ffi::FfiOwnershipFilter::All,
            owner_account_id: None,
            machine_id: None,
            statuses: Vec::new(),
            include_archived: false,
            include_snoozed: true,
            pinned_only: false,
            sort_mode: FfiThreadSortMode::UpdatedDesc,
            limit: Some(200),
            now_ms: Some(3_500),
        })
        .expect("query 100 workspace threads");
    assert_eq!(
        list_snapshot.threads.len(),
        100,
        "all 100 threads must stay synchronized inside Rust WorkspaceCore"
    );

    // 5. All 100 inbox items & badges synchronized inside Priority Inbox!
    let inbox_summary = handle
        .thread_session()
        .activity_summary(false, 3_500)
        .expect("activity summary");
    let inbox_items = handle
        .thread_session()
        .list_activity_items(
            FfiActivityFilter {
                tab: FfiActivityTab::All,
                owned_agents_only: false,
                include_snoozed: true,
                include_settled: true,
                include_archived: true,
                environment_id: Some(env_id.clone()),
            },
            3_500,
        )
        .expect("list activity items");
    assert_eq!(
        inbox_items.len(),
        100,
        "all 100 threads tracked in Priority Inbox"
    );
    assert_eq!(
        inbox_summary.needs_you_count, 10,
        "10 offscreen threads flagged needsYou (idx % 10 == 1) must update inbox badge inside Rust"
    );

    // 6. All 100 shell cards synchronized inside sibling SQLite shell-store.sqlite!
    let shell_gen = handle.shell_cache().generation();
    let card_counts = handle
        .shell_cache()
        .cards_counts(
            shell_gen,
            CacheReadClass::Required,
            FfiShellCardCountFilter {
                environment_id: Some(env_id.clone()),
                kind: None,
                owned_only: false,
            },
        )
        .expect("shell card counts");
    assert_eq!(
        card_counts.total, 100,
        "all 100 thread shell cards must be synchronized in sibling SQLite cache"
    );
    let page = handle
        .shell_cache()
        .cards_query_page(
            shell_gen,
            CacheReadClass::Required,
            FfiShellCardPageQuery {
                environment_id: Some(env_id.clone()),
                kind: None,
                status: None,
                owned_only: false,
                cursor: None,
                limit: Some(120),
            },
        )
        .expect("shell card page");
    assert_eq!(page.items.len(), 100);

    // 7. FFI boundary telemetry proves zero ping-pong, offscreen suppression, and bounded wakes!
    let metrics: FfiBoundaryMetrics = handle.ffi_metrics();
    assert_eq!(metrics.rust_internal_events_total, 2_000);
    assert!(
        metrics.offscreen_suppressed_events_total >= 1_980,
        "expected >= 1980 offscreen suppressed events, got {}",
        metrics.offscreen_suppressed_events_total
    );
    assert!(
        metrics.wake_signals_total >= 1 && metrics.wake_signals_total <= 4,
        "wakes must be coalesced and bounded (1 per drain cycle), got {}",
        metrics.wake_signals_total
    );
    assert_eq!(metrics.coalesced_batches_total, batches);
    assert!(metrics.ffi_bytes_out_total > 0);
    assert!(
        listener.wakes.load(Ordering::SeqCst) <= 4,
        "foreign wake listener must never be flooded"
    );

    assert!(handle.unsubscribe_wake(sub_id).expect("unsubscribe"));
}

#[test]
fn rpc_response_outbox_ack_and_supervisor_command_pump_run_inside_rust() {
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);

    let env_id = "env-rpc".to_owned();
    let socket_id = "sock-rpc".to_owned();
    let attach = handle
        .attach_socket(env_id.clone(), socket_id.clone(), 100)
        .expect("attach");
    let epoch = attach.attachment_epoch;

    // Drain initial SocketStateChanged.
    let _ = handle.drain_changes(0).expect("drain attach");

    // Issue RPC request through unified handle (external socket mode -> returns encoded frame).
    let outbound = handle
        .send_rpc_request(
            FfiRpcRequestSpec {
                environment_id: env_id.clone(),
                method: "thread.list".into(),
                params_json: "{}".into(),
                timeout_ms: Some(10_000),
            },
            socket_id.clone(),
            epoch,
            Some("crid-1".into()),
            false,
            110,
        )
        .expect("send_rpc_request");
    let req_id = outbound.request_id.expect("request_id");

    // Feed correlated host response back through Rust-internal ingress.
    let reply_json = serde_json::json!({
        "type": "command_result",
        "reqId": req_id,
        "ok": true,
        "result": { "threads": [] }
    })
    .to_string();
    let outcome = handle
        .ingest_raw_frame(env_id.clone(), socket_id.clone(), epoch, reply_json, 120)
        .expect("ingest rpc response");
    assert!(outcome.rust_internal_consumed);

    // Feed outbox_ack frame directly through Rust pipeline.
    let ack_json = serde_json::json!({
        "type": "outbox_ack",
        "clientRequestId": "crid-1"
    })
    .to_string();
    handle
        .ingest_raw_frame(env_id.clone(), socket_id.clone(), epoch, ack_json, 125)
        .expect("ingest outbox_ack");

    let batch = handle.drain_changes(0).expect("drain rpc + ack");
    assert!(batch.changes.iter().any(|c| matches!(
        c,
        FfiNativeClientChange::RpcResponseReceived { request_id, ok: true, .. }
            if request_id == &req_id
    )));
    assert!(batch.changes.iter().any(|c| matches!(
        c,
        FfiNativeClientChange::OutboxDelivered { client_request_id, .. }
            if client_request_id == "crid-1"
    )));

    // Pumping supervisor commands runs cleanly inside Rust.
    let cmds = handle
        .pump_supervisor_commands(130)
        .expect("pump_supervisor_commands");
    assert!(cmds.is_empty());
}

#[test]
fn domain_rpc_methods_canonicalize_to_goat2_contracts_wire_tags() {
    use goat2_client_ffi::native_client_ffi::canonical_host_ws_method;

    let pairs = [
        ("notes.create", "notes.create"),
        ("notes.update", "notes.update"),
        ("notes.write", "notes.write"),
        ("notes.list", "notes.list"),
        ("memory.edit", "memory_write_file"),
        ("memory.upsert", "memory_write_file"),
        ("memory.forget", "memory_forget"),
        ("git.commit", "git_run_action"),
        ("git.runStackedAction", "git_run_action"),
        ("git.branch.create", "git_create_branch"),
        ("git.branch.checkout", "git_checkout_branch"),
        ("git.worktree.create", "handoff_worktree"),
        ("live_view.control.acquire", "live_view_take_control"),
        ("live_view.control.release", "live_view_release_control"),
        ("live_view.input", "live_view_input"),
    ];
    for (logical, expected) in pairs {
        assert_eq!(canonical_host_ws_method(logical.into()), expected);
    }

    // End-to-end: send_rpc_request emits canonical wire method in the encoded JSON frame.
    let dir = tempfile::tempdir().expect("tempdir");
    let handle = make_test_handle(&dir);
    let attach = handle
        .attach_socket("env-wire".into(), "sock-wire".into(), 100)
        .expect("attach");
    let out = handle
        .send_rpc_request(
            FfiRpcRequestSpec {
                environment_id: "env-wire".into(),
                method: "live_view.control.acquire".into(),
                params_json: r#"{"threadId":"t1","surface":"browser"}"#.into(),
                timeout_ms: Some(5_000),
            },
            "sock-wire".into(),
            attach.attachment_epoch,
            Some("crid-lv".into()),
            false,
            110,
        )
        .expect("send_rpc_request");
    let frame: serde_json::Value =
        serde_json::from_str(&out.payload_json).expect("valid encoded frame");
    assert_eq!(frame["type"], "live_view_take_control");
}
