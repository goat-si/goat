use crate::HostMcp as _;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, InputSource, LogEvent, MachineRef, ModelSelection, ProviderProbeResult, RunId,
    RuntimeMode, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel,
    ServerProviderState, ThreadId, ThreadKind,
};
use serde_json::json;

use crate::api::{
    Caller, ErrorCode, MailboxCloseArgs, MailboxMessageKind, MailboxReadArgs, MailboxRegisterArgs,
    MailboxSendArgs, MailboxWaitArgs, McpHost, SurfaceResult, ThreadRepliesInboxArgs,
    ThreadSendArgs, WsHost,
};
use crate::auth::{
    ACTIVE_OUTSIDE_CLIENT, ClientTokenGrant, ClientTokenMode, CreateClientTokenRequest,
    SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
};
use crate::core::commands::{NewThread, create_thread, engine_config};
use crate::core::external_mailbox::{
    ExternalMailboxStore, MAILBOX_DB_FILENAME, MAILBOX_MAX_BYTES, MAILBOX_MAX_GLOBAL,
    MAILBOX_MAX_GLOBAL_WAITERS, MAILBOX_MAX_MESSAGES, MAILBOX_MAX_PER_TOKEN,
    MAILBOX_PAGE_MAX_BYTES, MAILBOX_WAIT_MAX_MS, MailboxError, format_external_provenance,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn mint_outside_caller(host: &Host, label: &str) -> (ClientTokenGrant, Caller) {
    let created = host
        .secrets_state()
        .client_tokens()
        .create(CreateClientTokenRequest {
            label: label.to_owned(),
            mode: Some(ClientTokenMode::FullAccess),
            scopes: Some(vec![
                SCOPE_ORCHESTRATION_READ.to_owned(),
                SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            ]),
            ttl_secs: Some(3600),
        })
        .unwrap();
    let grant = host
        .secrets_state()
        .client_tokens()
        .verify(&created.token)
        .unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(format!("client:{}", grant.token_id)),
        run_id: RunId::new("client"),
        kind: ThreadKind::User,
    };
    (grant, caller)
}

async fn make_test_host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 20,
        ..FakeScript::default()
    });
    codex.set_probe(Ok(ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".into()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        models: vec![
            serde_json::from_value::<ServerProviderModel>(json!({
                "slug": "gpt-6.1-terra", "name": "gpt-6.1-terra", "isCustom": false,
                "supportsTextGeneration": true
            }))
            .unwrap(),
        ],
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-12-01T00:00:00Z".into(),
        message: None,
    }));
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(codex) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: "local-dev".into(),
        name: "Local Dev".into(),
    });
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        machine: None,
        req_id: "init".into(),
        client_request_id: "init-refresh".into(),
        instance_id: None,
        refresh_models: Some(true),
    })
    .await
    .unwrap();
    (host, dir)
}

fn new_user_thread(host: &Host, title: &str, dir: &std::path::Path) -> ThreadId {
    let selection = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6.1-terra".into(),
        options: None,
    };
    create_thread(
        host,
        None,
        NewThread {
            kind: ThreadKind::User,
            title: title.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_config(
                &selection,
                RuntimeMode::FullAccess,
                dir.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap()
    .id
}

#[test]
fn security_cross_session_hijack_token_isolation_redaction_and_zero_plaintext_in_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(MAILBOX_DB_FILENAME);
    let store = ExternalMailboxStore::open(&db_path).unwrap();
    let now = 1_796_000_000_000_i64;

    let reg_a = store
        .register(
            "tok_shared",
            Some("conv-a\n[evil]"),
            Some("agy:a"),
            None,
            now,
        )
        .unwrap();
    let reg_b = store
        .register("tok_shared", Some("conv-b"), Some("agy:b"), None, now)
        .unwrap();

    // 1. Custom Debug MUST redact mailboxToken everywhere.
    let dbg_reg = format!("{reg_a:?}");
    assert!(!dbg_reg.contains(&reg_a.mailbox_token));
    assert!(dbg_reg.contains("[REDACTED]"));
    let read_args = MailboxReadArgs {
        peer_id: reg_a.peer_id.clone(),
        mailbox_token: reg_a.mailbox_token.clone(),
        after_seq: None,
        limit: None,
    };
    assert!(!format!("{read_args:?}").contains(&reg_a.mailbox_token));
    let wait_args = MailboxWaitArgs {
        peer_id: reg_a.peer_id.clone(),
        mailbox_token: reg_a.mailbox_token.clone(),
        after_seq: None,
        timeout_ms: None,
        limit: None,
    };
    assert!(!format!("{wait_args:?}").contains(&reg_a.mailbox_token));
    let close_args = MailboxCloseArgs {
        peer_id: reg_a.peer_id.clone(),
        mailbox_token: reg_a.mailbox_token.clone(),
    };
    assert!(!format!("{close_args:?}").contains(&reg_a.mailbox_token));

    // 2. Provenance banner strips control chars and brackets.
    assert_eq!(
        format_external_provenance(&reg_a.peer_id, "conv-a\n[evil]"),
        format!("[External MCP peer: {} (conv-a evil)]", reg_a.peer_id)
    );

    // 3. Grant thr_1 -> reg_a, deliver message, reject ungranted rogue thread.
    store.grant_reply("thr_1", &reg_a.peer_id, now).unwrap();
    let denied_rogue = store.send(
        &reg_a.peer_id,
        "thr_rogue",
        "local",
        MailboxMessageKind::Reply,
        "spam",
        None,
        None,
        Some(&["thr_rogue".to_owned()]),
        now,
    );
    assert!(matches!(
        denied_rogue,
        Err(MailboxError::PermissionDenied(_))
    ));

    let sent = store
        .send(
            &reg_a.peer_id,
            "thr_1",
            "local",
            MailboxMessageKind::Reply,
            "secret-reply-for-a",
            None,
            Some("req-1"),
            Some(&["thr_1".to_owned()]),
            now,
        )
        .unwrap();
    assert_eq!(sent.seq, 1);

    // 4. Same token_id with wrong mailboxToken (e.g. session B trying to hijack session A) -> PermissionDenied.
    let same_tok_hijack = store.read(
        "tok_shared",
        &reg_a.peer_id,
        &reg_b.mailbox_token,
        0,
        None,
        MAILBOX_PAGE_MAX_BYTES,
        now,
    );
    assert!(matches!(
        same_tok_hijack,
        Err(MailboxError::PermissionDenied(_))
    ));
    let same_tok_close = store.close("tok_shared", &reg_a.peer_id, &reg_b.mailbox_token, now);
    assert!(matches!(
        same_tok_close,
        Err(MailboxError::PermissionDenied(_))
    ));

    // 5. Cross-token_id with valid mailboxToken -> PermissionDenied.
    let cross_tok_hijack = store.read(
        "tok_other",
        &reg_a.peer_id,
        &reg_a.mailbox_token,
        0,
        None,
        MAILBOX_PAGE_MAX_BYTES,
        now,
    );
    assert!(matches!(
        cross_tok_hijack,
        Err(MailboxError::PermissionDenied(_))
    ));
    assert!(matches!(
        store.verify_peer_for_token("tok_other", &reg_a.peer_id, now),
        Err(MailboxError::PermissionDenied(_))
    ));

    // 6. Zero plaintext mailboxToken anywhere inside SQLite database file bytes!
    drop(store);
    let raw_bytes = std::fs::read(&db_path).unwrap();
    assert!(
        !raw_bytes
            .windows(reg_a.mailbox_token.len())
            .any(|w| w == reg_a.mailbox_token.as_bytes()),
        "plaintext mailboxToken leaked into SQLite database bytes!"
    );
    let wal_path = dir.path().join(format!("{MAILBOX_DB_FILENAME}-wal"));
    if wal_path.exists() {
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        assert!(
            !wal_bytes
                .windows(reg_a.mailbox_token.len())
                .any(|w| w == reg_a.mailbox_token.as_bytes()),
            "plaintext mailboxToken leaked into SQLite WAL bytes!"
        );
    }
}

#[test]
fn durability_restart_idempotency_fifo_eviction_and_page_byte_packing() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(MAILBOX_DB_FILENAME);
    let now = 1_796_000_000_000_i64;

    let reg = {
        let store = ExternalMailboxStore::open(&db_path).unwrap();
        let reg = store
            .register("tok_dur", Some("durable"), None, None, now)
            .unwrap();
        store.grant_reply("thr_coord", &reg.peer_id, now).unwrap();

        let s1 = store
            .send(
                &reg.peer_id,
                "thr_coord",
                "local",
                MailboxMessageKind::Progress,
                "step 1",
                Some("in_1"),
                Some("idem-1"),
                Some(&["thr_coord".to_owned()]),
                now + 10,
            )
            .unwrap();
        assert_eq!(s1.seq, 1);
        assert!(!s1.deduplicated);

        // Exact replay returns identical seq + deduplicated: true.
        let s1_dup = store
            .send(
                &reg.peer_id,
                "thr_coord",
                "local",
                MailboxMessageKind::Progress,
                "step 1",
                Some("in_1"),
                Some("idem-1"),
                Some(&["thr_coord".to_owned()]),
                now + 20,
            )
            .unwrap();
        assert_eq!(s1_dup.seq, 1);
        assert_eq!(s1_dup.delivered_at_ms, now + 10);
        assert!(s1_dup.deduplicated);

        // Same clientRequestId with different payload -> IdempotencyMismatch!
        let mismatch = store.send(
            &reg.peer_id,
            "thr_coord",
            "local",
            MailboxMessageKind::Reply,
            "step 1 altered",
            Some("in_1"),
            Some("idem-1"),
            Some(&["thr_coord".to_owned()]),
            now + 30,
        );
        assert!(matches!(
            mismatch,
            Err(MailboxError::IdempotencyMismatch(_))
        ));
        reg
    };

    // Reopen SQLite from disk (simulating goat2-host restart).
    let reopened = ExternalMailboxStore::open(&db_path).unwrap();
    let s2 = reopened
        .send(
            &reg.peer_id,
            "thr_coord",
            "local",
            MailboxMessageKind::Reply,
            "step 2 after restart",
            None,
            Some("idem-2"),
            Some(&["thr_coord".to_owned()]),
            now + 40,
        )
        .unwrap();
    assert_eq!(s2.seq, 2);

    let read = reopened
        .read(
            "tok_dur",
            &reg.peer_id,
            &reg.mailbox_token,
            0,
            None,
            MAILBOX_PAGE_MAX_BYTES,
            now + 50,
        )
        .unwrap();
    assert_eq!(read.messages.len(), 2);
    assert_eq!(read.messages[0].text, "step 1");
    assert_eq!(read.messages[1].text, "step 2 after restart");
    assert!(!read.missed);
    assert_eq!(read.oldest_retained_seq, 1);
    assert_eq!(read.next_after_seq, 2);

    // FIFO eviction past MAILBOX_MAX_MESSAGES (200) updates oldestRetainedSeq and sets missed: true.
    for i in 3..=(MAILBOX_MAX_MESSAGES as u64 + 5) {
        reopened
            .send(
                &reg.peer_id,
                "thr_coord",
                "local",
                MailboxMessageKind::Progress,
                &format!("msg-{i}"),
                None,
                None,
                Some(&["thr_coord".to_owned()]),
                now + 100 + i as i64,
            )
            .unwrap();
    }
    let after_evict = reopened
        .read(
            "tok_dur",
            &reg.peer_id,
            &reg.mailbox_token,
            0,
            Some(50),
            64 * 1024,
            now + 500,
        )
        .unwrap();
    assert!(after_evict.missed);
    assert_eq!(after_evict.oldest_retained_seq, 6);
    assert_eq!(after_evict.messages[0].seq, 6);
    assert!(after_evict.has_more);

    // 1 MiB payload byte cap evicts older large messages cleanly.
    let reg_big = reopened
        .register("tok_dur", Some("big"), None, None, now + 600)
        .unwrap();
    reopened
        .grant_reply("thr_coord", &reg_big.peer_id, now + 600)
        .unwrap();
    let chunk_60k = "x".repeat(60 * 1024);
    let count_for_1mib = (MAILBOX_MAX_BYTES / (60 * 1024)) + 3;
    for i in 0..count_for_1mib {
        reopened
            .send(
                &reg_big.peer_id,
                "thr_coord",
                "local",
                MailboxMessageKind::Reply,
                &chunk_60k,
                None,
                None,
                Some(&["thr_coord".to_owned()]),
                now + 700 + i as i64,
            )
            .unwrap();
    }
    // Page byte-packing (6 KiB budget) still returns >= 1 large 60 KiB message with hasMore: true!
    let page1 = reopened
        .read(
            "tok_dur",
            &reg_big.peer_id,
            &reg_big.mailbox_token,
            0,
            Some(50),
            MAILBOX_PAGE_MAX_BYTES,
            now + 800,
        )
        .unwrap();
    assert!(page1.missed);
    assert!(page1.oldest_retained_seq > 1);
    assert_eq!(page1.messages.len(), 1);
    assert!(page1.has_more);
}

async fn wait_for_active_waiters_join_set<T: std::fmt::Debug + 'static>(
    rx: &mut tokio::sync::watch::Receiver<usize>,
    tasks: &mut tokio::task::JoinSet<T>,
    expected: usize,
    context: &str,
) {
    let wait = async {
        loop {
            if *rx.borrow_and_update() == expected {
                return;
            }
            tokio::select! {
                changed = rx.changed() => {
                    changed.unwrap_or_else(|_| panic!("mailbox waiter watch channel closed ({context})"));
                }
                early = tasks.join_next() => {
                    panic!(
                        "mailbox waiter task exited early before reaching {expected} active waiters ({context}; current={}): {early:?}",
                        *rx.borrow()
                    );
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "timed out waiting for {expected} active mailbox waiters ({context}); current={}",
                *rx.borrow()
            )
        });
}

async fn wait_for_single_active_waiter<T: std::fmt::Debug>(
    rx: &mut tokio::sync::watch::Receiver<usize>,
    task: &mut tokio::task::JoinHandle<T>,
    context: &str,
) {
    let wait = async {
        loop {
            if *rx.borrow_and_update() == 1 {
                return;
            }
            tokio::select! {
                changed = rx.changed() => {
                    changed.unwrap_or_else(|_| panic!("mailbox waiter watch channel closed ({context})"));
                }
                early = &mut *task => {
                    panic!(
                        "mailbox waiter task exited early before registering ({context}; current={}): {early:?}",
                        *rx.borrow()
                    );
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "timed out waiting for active mailbox waiter ({context}); current={}",
                *rx.borrow()
            )
        });
}

#[tokio::test]
async fn stress_50_sessions_100_abandoned_global_512_and_waiter_caps() {
    let store = Arc::new(ExternalMailboxStore::open_in_memory().unwrap());
    let now = 1_796_000_000_000_i64;

    // 1. 100 abandoned registration attempts under 1 shared bearer token -> exact 64/token cap!
    let mut abandoned = Vec::new();
    let mut rejected_per_token = 0usize;
    for i in 0..100 {
        match store.register(
            "tok_shared",
            Some(&format!("abandoned-{i}")),
            None,
            None,
            now,
        ) {
            Ok(reg) => abandoned.push(reg),
            Err(MailboxError::ResourceExhausted(_)) => rejected_per_token += 1,
            Err(e) => panic!("unexpected error: {e:?}"),
        }
    }
    assert_eq!(abandoned.len(), MAILBOX_MAX_PER_TOKEN);
    assert_eq!(rejected_per_token, 100 - MAILBOX_MAX_PER_TOKEN);

    // Close 50 abandoned mailboxes to make room for 50 active concurrent sessions (14 remain abandoned).
    for reg in abandoned.drain(..50) {
        let closed = store
            .close("tok_shared", &reg.peer_id, &reg.mailbox_token, now)
            .unwrap();
        assert!(closed.closed);
    }

    // 2. 50 concurrent active sessions under ONE shared token -> 0 cross-mailbox leaks!
    let mut active = Vec::with_capacity(50);
    for i in 0..50 {
        let reg = store
            .register("tok_shared", Some(&format!("session-{i}")), None, None, now)
            .unwrap();
        store.grant_reply("thr_hub", &reg.peer_id, now).unwrap();
        active.push((i, reg));
    }

    let mut waiter_rx = store.subscribe_active_waiter_count();
    let mut handles = tokio::task::JoinSet::new();
    for (i, reg) in active.iter().cloned() {
        let s = store.clone();
        handles.spawn(async move {
            let expected = format!("private-payload-for-session-{i}");
            let waited = s
                .wait(
                    "tok_shared",
                    &reg.peer_id,
                    &reg.mailbox_token,
                    0,
                    Some(MAILBOX_WAIT_MAX_MS),
                    None,
                    MAILBOX_PAGE_MAX_BYTES,
                    move || now + 20,
                )
                .await
                .unwrap();
            assert_eq!(waited.status, "delivered");
            assert_eq!(waited.messages.len(), 1);
            assert_eq!(waited.messages[0].text, expected);
        });
    }
    wait_for_active_waiters_join_set(&mut waiter_rx, &mut handles, active.len(), "50 sessions")
        .await;
    for (i, reg) in &active {
        let expected = format!("private-payload-for-session-{i}");
        store
            .send(
                &reg.peer_id,
                "thr_hub",
                "local",
                MailboxMessageKind::Reply,
                &expected,
                None,
                None,
                Some(&["thr_hub".to_owned()]),
                now + 10,
            )
            .unwrap();
    }
    while let Some(res) = handles.join_next().await {
        res.unwrap();
    }
    assert_eq!(store.active_waiter_count(), 0);

    // 3. Max 1 concurrent waiter per peerId (2nd returns WaiterConflict), plus timeout behavior.
    let target = active[0].1.clone();
    let s1 = store.clone();
    let t1 = target.clone();
    let mut w1 = tokio::spawn(async move {
        s1.wait(
            "tok_shared",
            &t1.peer_id,
            &t1.mailbox_token,
            1,
            Some(MAILBOX_WAIT_MAX_MS),
            None,
            MAILBOX_PAGE_MAX_BYTES,
            move || now + 30,
        )
        .await
    });
    wait_for_single_active_waiter(&mut waiter_rx, &mut w1, "per-peer conflict").await;
    let w2 = store
        .wait(
            "tok_shared",
            &target.peer_id,
            &target.mailbox_token,
            1,
            Some(MAILBOX_WAIT_MAX_MS),
            None,
            MAILBOX_PAGE_MAX_BYTES,
            move || now + 30,
        )
        .await;
    assert!(
        matches!(w2, Err(MailboxError::WaiterConflict(_))),
        "expected WaiterConflict for 2nd waiter on same peer, got {w2:?}"
    );
    assert_eq!(store.active_waiter_count(), 1);
    w1.abort();
    let _ = w1.await;
    assert_eq!(store.active_waiter_count(), 0);

    let timeout_res = store
        .wait(
            "tok_shared",
            &target.peer_id,
            &target.mailbox_token,
            1,
            Some(50),
            None,
            MAILBOX_PAGE_MAX_BYTES,
            move || now + 30,
        )
        .await
        .unwrap();
    assert_eq!(timeout_res.status, "timeout");
    assert_eq!(store.active_waiter_count(), 0);

    // 4. Global 512 mailbox cap across multiple tokens + 64 global waiter cap!
    let mut extra_peers = Vec::new();
    let mut tok_idx = 0usize;
    let mut hit_global_cap = false;
    while extra_peers.len() + 64 <= MAILBOX_MAX_GLOBAL + 5 {
        let tok = format!("tok_pool_{}", tok_idx / MAILBOX_MAX_PER_TOKEN);
        tok_idx += 1;
        match store.register(&tok, None, None, None, now) {
            Ok(reg) => extra_peers.push((tok, reg)),
            Err(MailboxError::ResourceExhausted(_)) => {
                hit_global_cap = true;
                break;
            }
            Err(e) => panic!("unexpected global register error: {e:?}"),
        }
    }
    assert!(hit_global_cap, "expected global 512 mailbox cap to trigger");
    assert_eq!(
        extra_peers.len() + MAILBOX_MAX_PER_TOKEN,
        MAILBOX_MAX_GLOBAL
    );

    // Spawn 64 concurrent waiters, wait until all 64 are registered, then assert the 65th hits MAILBOX_MAX_GLOBAL_WAITERS!
    let mut waiter_tasks = tokio::task::JoinSet::new();
    for (tok, reg) in extra_peers.iter().take(MAILBOX_MAX_GLOBAL_WAITERS).cloned() {
        let s = store.clone();
        waiter_tasks.spawn(async move {
            s.wait(
                &tok,
                &reg.peer_id,
                &reg.mailbox_token,
                0,
                Some(MAILBOX_WAIT_MAX_MS),
                None,
                MAILBOX_PAGE_MAX_BYTES,
                move || now + 40,
            )
            .await
        });
    }
    wait_for_active_waiters_join_set(
        &mut waiter_rx,
        &mut waiter_tasks,
        MAILBOX_MAX_GLOBAL_WAITERS,
        "global waiter cap",
    )
    .await;
    let (tok_65, reg_65) = &extra_peers[MAILBOX_MAX_GLOBAL_WAITERS];
    let err_65 = store
        .wait(
            tok_65,
            &reg_65.peer_id,
            &reg_65.mailbox_token,
            0,
            Some(MAILBOX_WAIT_MAX_MS),
            None,
            MAILBOX_PAGE_MAX_BYTES,
            move || now + 40,
        )
        .await;
    assert!(
        matches!(err_65, Err(MailboxError::ResourceExhausted(_))),
        "expected ResourceExhausted for 65th global waiter, got {err_65:?}"
    );
    waiter_tasks.abort_all();
    while waiter_tasks.join_next().await.is_some() {}
    assert_eq!(store.active_waiter_count(), 0);
}

#[tokio::test]
async fn host_end_to_end_reply_to_provenance_grant_auto_mirror_and_replies_inbox_compat() {
    let (host, dir) = make_test_host().await;
    let target_thread = new_user_thread(&host, "Target Coordinator", dir.path());
    let rogue_thread = new_user_thread(&host, "Rogue Thread", dir.path());

    let (grant, ext_caller) = mint_outside_caller(&host, "Antigravity");

    // 1. Register external mailbox as outside client.
    let reg_res = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(grant.clone()),
            host.mcp().mailbox_register(
                &ext_caller,
                MailboxRegisterArgs {
                    label: Some("Antigravity".into()),
                    session_hint: Some("agy:conv-99".into()),
                    ttl_sec: Some(3600),
                },
            ),
        )
        .await;
    let SurfaceResult::Ok { value: reg_val, .. } = reg_res else {
        panic!("mailbox.register failed: {reg_res:?}");
    };
    let peer_id = reg_val["peerId"].as_str().unwrap().to_owned();
    let mailbox_token = reg_val["mailboxToken"].as_str().unwrap().to_owned();

    // 2. Outside client sends to target_thread with replyTo -> succeeds, stamps provenance & grant.
    let send_res = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(grant.clone()),
            host.mcp().thread_send(
                &ext_caller,
                ThreadSendArgs {
                    thread_id: target_thread.clone(),
                    host: None,
                    text: "Please check CI status.".into(),
                    mode: None,
                    client_request_id: Some("send-e2e-1".into()),
                    wait_for_reply: None,
                    wait_timeout_ms: None,
                    reply_to: Some(peer_id.clone()),
                    attachments: None,
                    purpose: None,
                    subject: None,
                },
            ),
        )
        .await;
    let SurfaceResult::Ok {
        value: send_val, ..
    } = send_res
    else {
        panic!("thread.send with replyTo failed: {send_res:?}");
    };
    assert_eq!(send_val["replyTo"], json!(peer_id));
    assert_eq!(send_val["inbox"], json!("watching"));

    // Verify admitted input has InputSource::System (NEVER InputSource::User) and sanitized provenance!
    let log = host.whole_log(&target_thread).await.unwrap();
    let accepted = log
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::InputAccepted(a) => Some(a),
            _ => None,
        })
        .expect("input accepted");
    assert_eq!(accepted.from, InputSource::System);
    assert!(
        accepted
            .text
            .starts_with(&format!("[External MCP peer: {peer_id} (Antigravity)]\n")),
        "missing provenance banner: {}",
        accepted.text
    );

    // 3. Target thread can actively call mailbox.send; rogue thread is rejected with permission_denied!
    let target_caller = Caller {
        process_generation: 1,
        thread_id: target_thread.clone(),
        run_id: RunId::new("run_target"),
        kind: ThreadKind::User,
    };
    let rogue_caller = Caller {
        process_generation: 1,
        thread_id: rogue_thread.clone(),
        run_id: RunId::new("run_rogue"),
        kind: ThreadKind::User,
    };
    let rogue_send = host
        .mcp()
        .mailbox_send(
            &rogue_caller,
            MailboxSendArgs {
                peer_id: peer_id.clone(),
                text: "unauthorized".into(),
                kind: Some(MailboxMessageKind::Reply),
                in_reply_to_input_id: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(
        matches!(&rogue_send, SurfaceResult::Error { error } if error.code == ErrorCode::PermissionDenied),
        "{rogue_send:?}"
    );

    let active_send = host
        .mcp()
        .mailbox_send(
            &target_caller,
            MailboxSendArgs {
                peer_id: peer_id.clone(),
                text: "Working on CI check now.".into(),
                kind: Some(MailboxMessageKind::Progress),
                in_reply_to_input_id: None,
                client_request_id: Some("prog-1".into()),
            },
        )
        .await;
    assert!(
        matches!(active_send, SurfaceResult::Ok { .. }),
        "{active_send:?}"
    );

    // 4. Wait briefly for FakeEngine's RunFinished auto-mirror into BOTH external mailbox AND legacy thread.replies_inbox!
    let mut got_auto_reply = false;
    for _ in 0..40 {
        let rd = ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(grant.clone()),
                host.mcp().mailbox_read(
                    &ext_caller,
                    MailboxReadArgs {
                        peer_id: peer_id.clone(),
                        mailbox_token: mailbox_token.clone(),
                        after_seq: Some(0),
                        limit: Some(20),
                    },
                ),
            )
            .await;
        if let SurfaceResult::Ok { value, .. } = rd {
            let msgs = value["messages"].as_array().unwrap();
            if msgs.iter().any(|m| {
                m["kind"].as_str() == Some("reply")
                    && m["inReplyToInputId"].as_str().is_some()
                    && !m["text"].as_str().unwrap_or("").is_empty()
            }) {
                got_auto_reply = true;
                break;
            }
        }
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/external_mailbox_tests.rs
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        got_auto_reply,
        "RunFinished final answer was not auto-mirrored into external mailbox"
    );

    // 5. Legacy thread.replies_inbox stays 100% backward-compatible!
    let legacy = ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(grant.clone()),
            host.mcp().thread_replies_inbox(
                &ext_caller,
                ThreadRepliesInboxArgs {
                    after_delivery_id: None,
                    limit: Some(10),
                },
            ),
        )
        .await;
    let SurfaceResult::Ok { value: leg_val, .. } = legacy else {
        panic!("thread.replies_inbox failed: {legacy:?}");
    };
    assert!(
        leg_val["deliveries"]
            .as_array()
            .is_some_and(|d| !d.is_empty()),
        "legacy thread.replies_inbox should still receive RunFinished delivery: {leg_val}"
    );
}

#[tokio::test]
async fn cgate_p1_p2_fixes_close_wakes_wait_u64_max_cursor_and_sweep_cascades() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(MAILBOX_DB_FILENAME);
    let store = Arc::new(ExternalMailboxStore::open(&db_path).unwrap());
    let now = 1_796_000_000_000_i64;

    // P1-B5-2: afterSeq = u64::MAX must NOT wrap to -1_i64 and replay retained messages!
    let reg = store
        .register("tok_edge", Some("edge"), None, Some(120), now)
        .unwrap();
    store.grant_reply("thr_edge", &reg.peer_id, now).unwrap();
    store
        .send(
            &reg.peer_id,
            "thr_edge",
            "local",
            MailboxMessageKind::Reply,
            "msg-1",
            None,
            None,
            Some(&["thr_edge".to_owned()]),
            now + 10,
        )
        .unwrap();
    let max_cursor = store
        .read(
            "tok_edge",
            &reg.peer_id,
            &reg.mailbox_token,
            u64::MAX,
            None,
            MAILBOX_PAGE_MAX_BYTES,
            now + 20,
        )
        .unwrap();
    assert!(
        max_cursor.messages.is_empty(),
        "afterSeq=u64::MAX must not wrap to -1 and replay messages: {max_cursor:?}"
    );
    assert_eq!(max_cursor.next_after_seq, u64::MAX);

    // P1-B5-1: mailbox.close() immediately wakes an active mailbox.wait() (< 500ms on a 5000ms wait)!
    let s_wait = store.clone();
    let peer_wait = reg.peer_id.clone();
    let tok_wait = reg.mailbox_token.clone();
    let mut close_waiter_rx = store.subscribe_active_waiter_count();
    let mut wait_task = tokio::spawn(async move {
        s_wait
            .wait(
                "tok_edge",
                &peer_wait,
                &tok_wait,
                1,
                Some(5_000),
                None,
                MAILBOX_PAGE_MAX_BYTES,
                move || now + 30,
            )
            .await
    });
    wait_for_single_active_waiter(&mut close_waiter_rx, &mut wait_task, "close wakeup").await;
    let started = std::time::Instant::now();
    store
        .close("tok_edge", &reg.peer_id, &reg.mailbox_token, now + 35)
        .unwrap();
    let wait_res = wait_task.await.unwrap();
    let elapsed = started.elapsed();
    assert!(
        matches!(wait_res, Err(MailboxError::NotFound(_))),
        "expected NotFound after close woke wait, got {wait_res:?}"
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "close() did not promptly wake mailbox.wait(); elapsed={elapsed:?}"
    );

    // P2-B5-3: sweep_expired deletes expired mailboxes and cascades messages + reply grants!
    let reg_exp = store
        .register("tok_edge", Some("expiring"), None, Some(60), now)
        .unwrap();
    store
        .grant_reply("thr_edge", &reg_exp.peer_id, now)
        .unwrap();
    store
        .send(
            &reg_exp.peer_id,
            "thr_edge",
            "local",
            MailboxMessageKind::Progress,
            "ephemeral",
            None,
            None,
            Some(&["thr_edge".to_owned()]),
            now + 5,
        )
        .unwrap();
    let swept = store.sweep_expired(now + 61_000).unwrap();
    assert_eq!(swept, 1);
    drop(store);

    // Verify SQLite FK cascade left 0 orphaned rows in mailboxes, messages, and reply_grants.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let mb_cnt: i64 = conn
        .query_row("SELECT COUNT(*) FROM external_mailboxes", [], |r| r.get(0))
        .unwrap();
    let msg_cnt: i64 = conn
        .query_row("SELECT COUNT(*) FROM external_mailbox_messages", [], |r| {
            r.get(0)
        })
        .unwrap();
    let grant_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM external_mailbox_reply_grants",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((mb_cnt, msg_cnt, grant_cnt), (0, 0, 0));
}
