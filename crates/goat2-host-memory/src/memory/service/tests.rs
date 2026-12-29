use super::*;
use crate::api::{
    Caller, MemoryEditArgs, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs, MemorySearchArgs,
    SurfaceResult,
};
use crate::memory::context::session_memory_block_with_receipt;
use crate::memory::dream::{DreamModelPolicy, DreamTurn, DreamTurnRole};
use crate::memory::mcp;
use crate::memory::receipts::to_turn_memory_envelope;
use goat2_contracts::{MemoryDreamStatus, MemoryScope, RunId, ThreadKind, TurnMemoryEntryKind};

fn test_caller(thread_id: &str, run_id: &str) -> Caller {
    Caller {
        thread_id: ThreadId::new(thread_id),
        run_id: RunId::new(run_id),
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn open_svc(dev: &str, sync: bool) -> (tempfile::TempDir, Arc<MemoryService>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), dev, true, sync).expect("open service");
    (dir, svc)
}

async fn write_doc(
    svc: &MemoryService,
    path: &str,
    content: &str,
) -> goat2_contracts::MemoryEditResult {
    svc.write_file(EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .unwrap()
}

async fn write_doc_rev(
    svc: &MemoryService,
    path: &str,
    content: &str,
    base_revision: String,
) -> goat2_contracts::MemoryEditResult {
    svc.write_file(EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        base_revision: Some(base_revision),
        require_base_if_exists: true,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .unwrap()
}

async fn read_doc(svc: &MemoryService, path: &str) -> String {
    svc.read_file(path.to_owned(), false).await.unwrap().content
}

fn seed_shard(svc: &MemoryService, date: &str, dev: &str, content: &str) {
    let dir = svc.memory_root().join("episodic").join(date);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{dev}.md")), content).unwrap();
}

struct FollowerOracle;

#[async_trait::async_trait]
impl crate::memory::dream::DreamLeaderOracle for FollowerOracle {
    async fn leader_status(&self) -> crate::memory::dream::DreamLeaderStatus {
        crate::memory::dream::DreamLeaderStatus {
            is_leader: false,
            leader_device: Some("home-mac".into()),
            raft_term: Some(1),
            reason: "follower".into(),
        }
    }
}

/// P0-01.8: the policy generation moves on every turn-off of memory (also a repeated one:
/// review r1 P1, the host setting and the service can drift apart under concurrent updates)
/// and when a thread's ceiling changes, and only then (turning memory on or re-setting the
/// same ceiling withdraws nothing already gathered).
#[tokio::test]
async fn the_policy_generation_moves_only_when_memory_is_withdrawn_or_a_ceiling_changes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
        .expect("open service");
    let thread = ThreadId::new("ceiling-thread");
    let g0 = svc.policy_generation();
    svc.update_settings(true, true);
    assert_eq!(svc.policy_generation(), g0, "on stays on");
    svc.update_settings(false, false);
    let g1 = svc.policy_generation();
    assert_ne!(g1, g0, "turned off");
    svc.update_settings(false, false);
    let g1b = svc.policy_generation();
    assert_ne!(g1b, g1, "turned off again while it reads off");
    svc.update_settings(true, false);
    assert_eq!(svc.policy_generation(), g1b, "turned on");
    // A thread's ceiling moves that thread's generation only (goat2_p0_run_lifecycle review:
    // every child launch records a ceiling for its new thread).
    let other = ThreadId::new("other-thread");
    let g1 = svc.policy_generation_for(&thread);
    let other_g1 = svc.policy_generation_for(&other);
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    assert_eq!(
        svc.policy_generation_for(&thread),
        g1,
        "first ceiling: no change"
    );
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    assert_eq!(svc.policy_generation_for(&thread), g1, "same ceiling");
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    let g2 = svc.policy_generation_for(&thread);
    assert_ne!(g2, g1, "ceiling changed");
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    assert_ne!(svc.policy_generation_for(&thread), g2, "changed back");
    assert_eq!(svc.policy_generation_for(&other), other_g1, "other threads");
    assert_eq!(svc.policy_generation(), g1b, "host-wide generation");
    svc.update_settings(false, false);
    assert_ne!(
        svc.policy_generation_for(&other),
        other_g1,
        "memory off moves every thread"
    );
}

/// P0-01.8: every turn-off moves the durable withdrawal epoch, which a reopened service reads
/// back (a frozen block built before a turn-off is never reused, also after a restart).
#[tokio::test]
async fn the_withdrawal_epoch_moves_on_every_turn_off_and_survives_a_reopen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
        .expect("open service");
    let e0 = svc.withdrawal_epoch();
    svc.update_settings(true, false);
    assert_eq!(svc.withdrawal_epoch(), e0, "on stays on");
    svc.set_thread_ceiling(ThreadId::new("t"), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    assert_eq!(svc.withdrawal_epoch(), e0, "a ceiling is checked by value");
    svc.update_settings(false, false);
    let e1 = svc.withdrawal_epoch();
    assert_ne!(e1, e0);
    drop(svc);
    let reopened = MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
        .expect("reopen service");
    assert_eq!(reopened.withdrawal_epoch(), e1);
}

/// A Codex conversation of `thread` whose frozen L1 (built under the current policy) is
/// persisted in its session sidecar, as the actor does at an engine start.
async fn persisted_frozen_sidecar(
    svc: &MemoryService,
    thread: &ThreadId,
    frozen: Option<crate::memory::context::FrozenL1Context>,
) -> (
    goat2_contracts::EngineRef,
    crate::memory::context::FrozenL1Context,
) {
    let frozen = match frozen {
        Some(frozen) => frozen,
        None => {
            let mut opts = crate::memory::context::SessionMemoryOptions::for_thread(
                svc.is_enabled(),
                ThreadKind::User,
                svc.thread_ceiling(thread),
            );
            opts.thread_id = Some(thread.clone());
            crate::memory::context::build_frozen_session_l1(svc, &opts)
                .await
                .expect("frozen L1")
        }
    };
    let engine_ref = goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Codex,
        id: "conv-1".into(),
    };
    let path = svc.memory_root().join(".sessions").join(format!(
        "{}.json",
        goat2_memory::paths::sanitize_slug(thread.as_str())
    ));
    let _ = std::fs::remove_file(&path);
    crate::memory::context::persist_session_memory_state(
        svc.memory_root().to_path_buf(),
        thread.clone(),
        crate::memory::context::PersistedSessionMemoryState {
            engine_ref: engine_ref.clone(),
            frozen_l1: Some(frozen.clone()),
            provided_receipt_recorded: false,
            recalled_chunks: Vec::new(),
            recalled_turns_count: 0,
            last_user_message: None,
        },
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !path.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("sidecar written");
    (engine_ref, frozen)
}

/// Whether a resumed session of `thread` would reuse its persisted frozen L1 now.
async fn frozen_reusable(
    svc: &MemoryService,
    thread: &ThreadId,
    engine_ref: &goat2_contracts::EngineRef,
) -> bool {
    let effective = svc
        .thread_ceiling(thread)
        .resolve(svc.is_enabled(), &ThreadKind::User);
    crate::memory::context::load_resumed_session_memory_state(
        svc, thread, engine_ref, false, effective,
    )
    .await
    .is_some_and(|state| state.frozen_l1.is_some())
}

fn open_with_user_md(dir: &Path) -> Arc<MemoryService> {
    let svc =
        MemoryService::open(dir.to_path_buf(), "dev-test", true, false).expect("open service");
    std::fs::write(svc.memory_root().join("USER.md"), "- Prefers Rust.\n").unwrap();
    svc
}

/// P0-01.8 (review R2 P1): turning memory off revokes every frozen block built before it,
/// durably and failing closed: after a restart the block is not reused when the revocation
/// record is missing, corrupt, or could not be written.
#[tokio::test]
async fn a_frozen_block_from_before_a_turn_off_is_never_reused_after_a_restart() {
    for case in ["recorded", "missing", "corrupt", "write_failed"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let thread = ThreadId::new("restart-thread");
        let svc = open_with_user_md(dir.path());
        let (engine_ref, _) = persisted_frozen_sidecar(&svc, &thread, None).await;
        assert!(
            frozen_reusable(&svc, &thread, &engine_ref).await,
            "{case}: baseline"
        );
        let record = dir.path().join(WITHDRAWAL_EPOCH_FILE);
        if case == "write_failed" {
            std::fs::create_dir_all(dir.path().join(format!("{WITHDRAWAL_EPOCH_FILE}.tmp")))
                .unwrap();
            std::fs::write(
                dir.path()
                    .join(format!("{WITHDRAWAL_EPOCH_FILE}.tmp"))
                    .join("x"),
                "x",
            )
            .unwrap();
        }
        svc.update_settings(false, false);
        svc.update_settings(true, false);
        assert!(
            !frozen_reusable(&svc, &thread, &engine_ref).await,
            "{case}: in process"
        );
        drop(svc);
        match case {
            "missing" => {
                let _ = std::fs::remove_file(&record);
            }
            "corrupt" => std::fs::write(&record, "not a record").unwrap(),
            _ => {}
        }
        let reopened = open_with_user_md(dir.path());
        assert!(
            !frozen_reusable(&reopened, &thread, &engine_ref).await,
            "{case}: a block from before memory was turned off was reused after a restart"
        );
    }
}

/// P0-01.8 (review R2 P1): a revocation that cannot replace the durable record is refused
/// (the caller refuses the memory-off or ceiling change; this process stops reusing the
/// blocks anyway).
#[tokio::test]
async fn a_revocation_that_cannot_be_recorded_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let thread = ThreadId::new("unrecorded-thread");
    let svc = open_with_user_md(dir.path());
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    let (engine_ref, _) = persisted_frozen_sidecar(&svc, &thread, None).await;
    // The record cannot be removed: a non-empty directory sits where it goes.
    let record = dir.path().join(WITHDRAWAL_EPOCH_FILE);
    let _ = std::fs::remove_file(&record);
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(record.join("x"), "x").unwrap();
    assert!(svc.revoke_frozen_memory().is_err());
    assert!(matches!(
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::None)
            .await,
        Err(PolicyChangeRefused::NotRecorded(_))
    ));
    assert_eq!(
        svc.thread_ceiling(&thread),
        LaunchMemoryCeiling::Explicit(MemoryAccessCeiling::Read),
        "the refused ceiling change changed nothing"
    );
    assert!(
        !frozen_reusable(&svc, &thread, &engine_ref).await,
        "in process"
    );
}

/// P0-01.8 (review R2 P1): a ceiling that changes and comes back (Read -> None -> Read)
/// revokes the blocks built before, also one an old session writes late, and also after a
/// restart.
#[tokio::test]
async fn a_ceiling_that_changes_and_comes_back_revokes_older_frozen_blocks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let thread = ThreadId::new("aba-thread");
    let svc = open_with_user_md(dir.path());
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    let (engine_ref, old) = persisted_frozen_sidecar(&svc, &thread, None).await;
    assert!(
        frozen_reusable(&svc, &thread, &engine_ref).await,
        "baseline"
    );
    for ceiling in [MemoryAccessCeiling::None, MemoryAccessCeiling::Read] {
        svc.set_thread_ceiling(thread.clone(), ceiling)
            .await
            .unwrap();
    }
    assert!(
        !frozen_reusable(&svc, &thread, &engine_ref).await,
        "after A -> B -> A"
    );
    // The old session persists its block late (its write was queued before the change).
    persisted_frozen_sidecar(&svc, &thread, Some(old)).await;
    assert!(
        !frozen_reusable(&svc, &thread, &engine_ref).await,
        "late write"
    );
    drop(svc);
    let reopened = open_with_user_md(dir.path());
    reopened
        .set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    assert!(
        !frozen_reusable(&reopened, &thread, &engine_ref).await,
        "after a restart"
    );
}

/// P0-01.8: a memory-off change waits for a provider write that holds the send fence, holds
/// new writes until it is done, and never waits forever on a write that does not finish.
#[tokio::test(start_paused = true)]
async fn the_send_fence_orders_writes_and_pauses_with_a_bound() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = Arc::new(
        MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service"),
    );
    // No write in flight: the pause takes the fence at once.
    let pause = svc.send_fence_pause().await.expect("free fence");
    // A write that starts now waits for the change to be stored.
    let writer = tokio::spawn({
        let svc = Arc::clone(&svc);
        async move { svc.send_fence_read().await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!writer.is_finished(), "a write started during the pause");
    drop(pause);
    let held = writer.await.expect("writer");
    // A write that never finishes holds the pause only for the bound.
    let started = tokio::time::Instant::now();
    assert!(svc.send_fence_pause().await.is_none(), "the bound ran out");
    assert_eq!(started.elapsed(), SEND_FENCE_PAUSE_BOUND);
    drop(held);
    assert!(svc.send_fence_pause().await.is_some());
}

/// P0-01.8: a ceiling change waits for an admitted write that carries memory, moves the
/// generation only after it, and is refused (nothing changed) when the write outlasts the bound.
#[tokio::test(start_paused = true)]
async fn a_ceiling_change_waits_for_admitted_writes_or_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = Arc::new(
        MemoryService::open(dir.path().to_path_buf(), "dev-test", true, false)
            .expect("open service"),
    );
    let thread = ThreadId::new("ceiling-fence");
    svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    let g0 = svc.policy_generation_for(&thread);
    let admitted = svc.send_fence_read().await;
    let change = tokio::spawn({
        let svc = Arc::clone(&svc);
        let thread = thread.clone();
        async move {
            svc.set_thread_ceiling(thread, MemoryAccessCeiling::None)
                .await
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!change.is_finished(), "changed under an admitted write");
    assert_eq!(svc.policy_generation_for(&thread), g0);
    drop(admitted);
    change
        .await
        .expect("task")
        .expect("changed after the write");
    let g1 = svc.policy_generation_for(&thread);
    assert_ne!(g1, g0);
    // An admitted write that outlasts the bound: the change is refused and nothing moves.
    let stuck = svc.send_fence_read().await;
    assert_eq!(
        svc.set_thread_ceiling(thread.clone(), MemoryAccessCeiling::Read)
            .await,
        Err(PolicyChangeRefused::SendFenceBusy)
    );
    assert_eq!(svc.policy_generation_for(&thread), g1);
    assert_eq!(
        svc.thread_ceiling(&thread),
        LaunchMemoryCeiling::Explicit(MemoryAccessCeiling::None)
    );
    drop(stuck);
}

#[tokio::test]
async fn mcp_handlers_and_context_capture_structured_turn_receipts_and_skip_refused_writes() {
    let (_dir, svc) = open_svc("dev-test", false);
    let caller = test_caller("thread-receipt-e2e", "run-alpha");

    for scope in [
        serde_json::json!({"kind":"thread", "thread":"other-thread"}),
        serde_json::json!({"kind":"thread", "thread":{"environmentId":"other-device", "threadId":"thread-receipt-e2e"}}),
    ] {
        let args =
            serde_json::from_value(serde_json::json!({"query":"test", "scope":scope})).unwrap();
        let SurfaceResult::Error { error } = mcp::handle_search(&svc, &caller, args).await else {
            panic!("foreign scope must be denied")
        };
        assert_eq!(error.code, crate::api::ErrorCode::PermissionDenied);
    }
    let own_args = serde_json::from_value(serde_json::json!({"query":"test", "scope":{"kind":"thread", "thread":{"environmentId":"dev-test", "threadId":"thread-receipt-e2e"}}})).unwrap();
    assert!(matches!(
        mcp::handle_search(&svc, &caller, own_args).await,
        SurfaceResult::Ok { .. }
    ));

    let rem_args: MemoryRememberArgs = serde_json::from_value(serde_json::json!({
        "scope": "user", "memoryId": "pref-det", "sourceId": "run-alpha", "provenance": "verified",
        "text": "Always prefer deterministic builds for release pipelines."
    }))
    .unwrap();
    assert!(matches!(
        mcp::handle_remember(&svc, &caller, rem_args, None).await,
        SurfaceResult::Ok { .. }
    ));

    assert!(
        session_memory_block_with_receipt(
            &svc,
            &caller.thread_id,
            Some(caller.run_id.as_str()),
            true,
            &ThreadKind::User,
            LaunchMemoryCeiling::KindDefault,
        )
        .await
        .is_some()
    );

    let search_args: MemorySearchArgs = serde_json::from_value(serde_json::json!({
        "query": "deterministic builds", "scope": "user", "limit": 5
    }))
    .unwrap();
    assert!(matches!(
        mcp::handle_search(&svc, &caller, search_args).await,
        SurfaceResult::Ok { .. }
    ));
    assert!(matches!(
        mcp::handle_read(
            &svc,
            &caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(false)
            }
        )
        .await,
        SurfaceResult::Ok { .. }
    ));

    let secret_args: MemoryEditArgs = serde_json::from_value(serde_json::json!({
        "path": "concepts/secret-test.md", "content": "Token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
    }))
    .unwrap();
    assert!(matches!(
        mcp::handle_edit(&svc, &caller, secret_args).await,
        SurfaceResult::Error { .. }
    ));

    let forget_args: MemoryForgetArgs =
        serde_json::from_value(serde_json::json!({"memoryId": "pref-det"})).unwrap();
    assert!(matches!(
        mcp::handle_forget(&svc, &caller, forget_args).await,
        SurfaceResult::Ok { .. }
    ));

    let receipt = svc
        .turn_receipt(&caller.thread_id, "run-alpha")
        .expect("turn receipt");
    let kinds: Vec<TurnMemoryEntryKind> = receipt.entries.iter().map(|e| e.kind).collect();
    for k in [
        TurnMemoryEntryKind::Provided,
        TurnMemoryEntryKind::Recalled,
        TurnMemoryEntryKind::Read,
        TurnMemoryEntryKind::Write,
        TurnMemoryEntryKind::Forgotten,
    ] {
        assert!(kinds.contains(&k), "missing {k:?}");
    }
    assert!(receipt.written_ids.iter().any(|id| id == "pref-det"));
    assert!(
        receipt
            .entries
            .iter()
            .filter(|e| e.memory_id.as_deref() == Some("pref-det"))
            .all(|e| e.excerpt.is_none())
    );
    assert!(
        !receipt
            .entries
            .iter()
            .any(|e| e.path.as_deref() == Some("concepts/secret-test.md"))
    );

    let envelope = to_turn_memory_envelope(&receipt);
    assert_eq!(envelope["turnMemory"]["turnId"], "run-alpha");
    assert!(
        !envelope["turnMemory"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let wire = crate::memory::commands::turn_receipt(
        &svc,
        caller.thread_id.clone(),
        "run-alpha".to_owned(),
    )
    .await
    .unwrap();
    assert_eq!(wire.memory_turn_receipt, Some(Box::new(receipt)));
}

#[tokio::test]
async fn service_facade_runs_dreaming_and_unified_bot_notes_end_to_end() {
    let (_dir, svc) = open_svc("dev-test", false);
    let threads = vec![DreamThreadInput {
        source_kind: Default::default(),
        thread_id: "thread-dream-facade".into(),
        project_key: Some("alpha".into()),
        scope: MemoryScope::Project,
        turns: vec![DreamTurn {
            seq: 1,
            turn_id: "t1".into(),
            role: DreamTurnRole::User,
            text: "We always use pnpm workspaces and keep rustfmt strict on project alpha.".into(),
            timestamp: "2026-12-01T10:00:00Z".into(),
        }],
    }];
    let report = svc.run_dream_cycle(&threads, Utc::now()).await.unwrap();
    assert_eq!(report.status, MemoryDreamStatus::Completed);
    assert!(report.facts_verified >= 1 && report.facts_written >= 1);
    assert_eq!(
        svc.last_dream_report().map(|r| r.run_id),
        Some(report.run_id)
    );

    let bot_a = svc
        .write_bot_notes_unified(
            "bot-alpha".into(),
            "- 2026-12-01: 서울 리전 배포에서는 반드시 카나리 검증을 실행한다.\n".into(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(bot_a.notes.len(), 1);
    svc.write_bot_notes_unified(
        "bot-beta".into(),
        "- 2026-12-01: 東京サーバーの監視アラートは専用チャンネルへ通知する。\n".into(),
        None,
    )
    .await
    .unwrap();

    let hits_a = svc
        .search_bot_notes("bot-alpha".into(), "서울 배포에서 카나리".into(), 5)
        .await
        .unwrap();
    assert_eq!(hits_a.hits.len(), 1);
    assert_eq!(hits_a.hits[0].scope, "bot:bot-alpha");
    assert!(
        svc.search_bot_notes("bot-alpha".into(), "東京サーバー".into(), 5)
            .await
            .unwrap()
            .hits
            .is_empty()
    );
    assert_eq!(
        svc.list_bot_notes_unified("bot-alpha".into())
            .await
            .unwrap()
            .revision,
        bot_a.revision
    );
}

#[tokio::test]
async fn invariant_4_permanent_forget_purges_all_layers_blocks_revert_and_tracks_peer_acks() {
    let (_dir, svc) = open_svc("home-mac", true);
    svc.register_trusted_peer("laptop-peer");

    let secret_fact = "Always route secret canary builds through internal-codename-zephyr.";
    seed_shard(
        &svc,
        "2026-12-02",
        "home-mac",
        &format!(
            "# Episodic Log — 2026-12-02 (device: home-mac)\n\n## 10:00 UTC · thread:t1 · project:zephyr\n<!-- e:01JE9Z1A2B3C4D5E6F7G8H9J0K src:user observed:2026-12-02 scope:shared -->\n- {secret_fact}\n"
        ),
    );
    write_doc(
        &svc,
        "projects/zephyr.md",
        &format!("# Zephyr\n\n## Current\n- {secret_fact}\n"),
    )
    .await;

    let runs_before = svc.list_history_runs(Some(10), None).await.unwrap();
    assert_eq!(runs_before.len(), 1);
    let edit_run_id = runs_before[0].run_id.clone();

    let forget_res = svc
        .forget(ForgetRequest {
            sentence: Some("internal-codename-zephyr".to_owned()),
            actor: "ui".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!forget_res.noop);

    let shard_after = fs::read_to_string(svc.memory_root().join("episodic/2026-12-02/home-mac.md"))
        .unwrap_or_default();
    assert!(!shard_after.contains("internal-codename-zephyr"));
    let runs_after = svc.list_history_runs(Some(10), None).await.unwrap();
    assert!(runs_after.iter().all(|r| {
        !r.revertible
            && r.files
                .iter()
                .all(|f| !f.unified_diff.contains("internal-codename-zephyr"))
    }));
    assert!(svc.revert_run(edit_run_id, None).await.is_err());

    let before = svc.tombstone_purge_progress();
    let entry = before
        .iter()
        .find(|p| p.tombstone_id == forget_res.tombstone_id)
        .unwrap();
    assert_eq!(entry.total_devices, 2);
    assert_eq!(entry.acked_devices, vec!["home-mac".to_owned()]);
    assert_eq!(entry.pending_devices, vec!["laptop-peer".to_owned()]);

    let (_, local_vec, _, _) = svc.sync_hello_state().await.unwrap();
    svc.record_peer_ack(
        "laptop-peer".to_owned(),
        Some("node-laptop".to_owned()),
        Some("Laptop".to_owned()),
        local_vec,
    )
    .await
    .unwrap();
    let after = svc.tombstone_purge_progress();
    let entry_after = after
        .iter()
        .find(|p| p.tombstone_id == forget_res.tombstone_id)
        .unwrap();
    assert_eq!(entry_after.acked_devices.len(), 2);
    assert!(entry_after.pending_devices.is_empty());
}

#[tokio::test]
async fn remove_file_is_revertible_and_refuses_a_stale_base_revision() {
    let (_dir, svc) = open_svc("home-mac", false);
    let written = write_doc(
        &svc,
        "projects/removal.md",
        "# Removal\n\n## Current\n- Keep the blue deploy lane.\n",
    )
    .await;

    let stale = svc
        .remove_file(
            "projects/removal.md".to_owned(),
            Some("sha256:stale".to_owned()),
            "ui",
        )
        .await;
    assert!(matches!(stale, Err(MemoryError::Conflict { .. })));
    assert!(svc.memory_root().join("projects/removal.md").exists());

    let run = svc
        .remove_file(
            "projects/removal.md".to_owned(),
            Some(written.revision),
            "ui",
        )
        .await
        .unwrap();
    assert_eq!(run.kind, MemoryHistoryRunKind::Remove);
    assert!(run.revertible && !svc.memory_root().join("projects/removal.md").exists());

    let revert = svc.revert_run(run.run_id, None).await.unwrap();
    assert_eq!(
        revert.restored_files,
        vec!["projects/removal.md".to_owned()]
    );
    assert!(
        read_doc(&svc, "projects/removal.md")
            .await
            .contains("Keep the blue deploy lane.")
    );
}

#[tokio::test]
async fn three_way_reverse_merge_revert_preserves_later_manual_edits() {
    let (_dir, svc) = open_svc("home-mac", false);
    let base = write_doc(
        &svc,
        "concepts/build.md",
        "# Build\n- Keep kache enabled.\n",
    )
    .await;
    let r1 = write_doc_rev(
        &svc,
        "concepts/build.md",
        "# Build\n- Keep kache enabled.\n- Unwanted experimental flag.\n",
        base.revision,
    )
    .await;
    let r1_run_id = svc.list_history_runs(Some(10), None).await.unwrap()[0]
        .run_id
        .clone();
    write_doc_rev(
        &svc,
        "concepts/build.md",
        "# Build\n- Keep kache enabled.\n- Unwanted experimental flag.\n- Manual rule added later.\n",
        r1.revision,
    )
    .await;

    let rev = svc.revert_run(r1_run_id.clone(), None).await.unwrap();
    assert_eq!(rev.target_run_id, r1_run_id);
    assert_eq!(rev.restored_files, vec!["concepts/build.md".to_owned()]);
    assert_eq!(
        rev.merged_with_later_edits,
        vec!["concepts/build.md".to_owned()]
    );

    let final_doc = read_doc(&svc, "concepts/build.md").await;
    assert!(
        final_doc.contains("Keep kache enabled.")
            && !final_doc.contains("Unwanted experimental flag.")
            && final_doc.contains("Manual rule added later.")
    );
    let updated_runs = svc.list_history_runs(Some(10), None).await.unwrap();
    assert_eq!(updated_runs[0].kind, MemoryHistoryRunKind::Revert);
    assert_eq!(
        updated_runs
            .iter()
            .find(|r| r.run_id == r1_run_id)
            .unwrap()
            .reverted_by
            .as_deref(),
        Some(rev.revert_run_id.as_str())
    );
}

#[tokio::test]
async fn effective_prompt_preview_enforces_independent_budgets_excludes_taxonomy_and_isolates_bots()
{
    let (_dir, svc) = open_svc("home-mac", false);
    write_doc(&svc, "USER.md", "- Prefers concise Rust diagnostics.\n").await;
    write_doc(&svc, "MEMORY.md", &format!("- {}\n", "R".repeat(3_000))).await;
    write_doc(
        &svc,
        "TAXONOMY.md",
        "SECRET_TAXONOMY_FILING_GUIDE_NEVER_INJECT\n",
    )
    .await;
    write_doc(
        &svc,
        "bots/ops-bot/MEMORY.md",
        "- Always verify Seoul canary before deploy.\n",
    )
    .await;

    let preview = svc
        .effective_prompt_preview(Some("ops-bot".to_owned()), false)
        .await
        .unwrap();
    assert!(
        preview
            .rendered
            .contains("Prefers concise Rust diagnostics.")
            && preview.rendered.contains("Seoul canary")
    );
    assert!(
        !preview
            .rendered
            .contains("SECRET_TAXONOMY_FILING_GUIDE_NEVER_INJECT")
    );
    let mem_slot = preview
        .slots
        .iter()
        .find(|s| s.slot == "global_rules")
        .unwrap();
    let max_chars = goat2_contracts::limits::MEMORY_RULES_L1_MAX_CHARS as u32;
    assert_eq!(mem_slot.chars_budget, max_chars);
    assert!(mem_slot.chars_used <= max_chars && mem_slot.truncated_chars > 0);

    let isolated = svc
        .effective_prompt_preview(Some("ops-bot".to_owned()), true)
        .await
        .unwrap();
    assert!(isolated.exclude_shared_memory);
    assert!(
        !isolated
            .rendered
            .contains("Prefers concise Rust diagnostics.")
            && !isolated.rendered.contains("RRRR")
    );
    assert!(isolated.rendered.contains("Seoul canary"));
}

fn edit_req(path: &str, content: &str, base_revision: Option<String>) -> EditRequest {
    EditRequest {
        path: path.to_owned(),
        content: content.to_owned(),
        require_base_if_exists: base_revision.is_some(),
        base_revision,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    }
}

#[tokio::test]
async fn wire_commands_and_settings_v2_work_end_to_end() {
    use crate::memory::commands;
    let (_dir, svc) = open_svc("home-mac", false);
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days30,
        true,
        false,
        true,
    );
    assert_eq!(svc.episodic_retention(), MemoryEpisodicRetention::Days30);
    assert!(
        svc.is_dream_enabled() && !svc.dream_require_l1_approval() && svc.is_semantic_enabled()
    );

    assert!(
        commands::dream_now(&svc, Some(true))
            .await
            .unwrap()
            .memory_dream
            .is_some()
    );
    assert_eq!(
        commands::cancel_dream(&svc)
            .await
            .unwrap()
            .memory_dream_cancelled,
        Some(false)
    );
    assert!(
        commands::semantic_action(&svc, "rebuild".into())
            .await
            .unwrap()
            .memory_semantic
            .is_some()
    );
    assert!(
        commands::list_history_runs(&svc, Some(10), None)
            .await
            .unwrap()
            .memory_history_runs
            .is_some()
    );
    assert!(
        commands::effective_prompt(&svc, None, false)
            .await
            .unwrap()
            .memory_effective_prompt
            .is_some()
    );
    assert!(
        commands::dream_pending(&svc)
            .await
            .unwrap()
            .memory_dream_pending
            .is_none()
    );
    assert_eq!(
        commands::resolve_dream(&svc, true, None)
            .await
            .unwrap()
            .memory_dream_resolved,
        Some(false)
    );
    assert!(
        commands::turn_receipt(&svc, ThreadId::new("thread-missing"), "run-missing".into())
            .await
            .unwrap()
            .memory_turn_receipt
            .is_none()
    );
}

struct GatedMockByteSource {
    files: HashMap<String, Vec<u8>>,
    open_calls: std::sync::atomic::AtomicUsize,
    gate: watch::Receiver<bool>,
    entered_tx: watch::Sender<usize>,
}

impl GatedMockByteSource {
    fn new(
        files: HashMap<String, Vec<u8>>,
        gate: watch::Receiver<bool>,
    ) -> (Arc<Self>, watch::Receiver<usize>) {
        let (entered_tx, entered_rx) = watch::channel(0usize);
        (
            Arc::new(Self {
                files,
                open_calls: std::sync::atomic::AtomicUsize::new(0),
                gate,
                entered_tx,
            }),
            entered_rx,
        )
    }

    fn calls(&self) -> usize {
        self.open_calls.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl super::super::model_manager::BekkoByteSource for GatedMockByteSource {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<
        super::super::model_manager::BekkoByteStream,
        super::super::model_manager::BekkoDownloadError,
    > {
        let count = self.open_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.entered_tx.send(count);
        let mut gate_rx = self.gate.clone();
        let _ = gate_rx.wait_for(|released| *released).await;
        let Some(bytes) = self.files.get(url) else {
            return Err(
                super::super::model_manager::BekkoDownloadError::HttpStatus {
                    status: 404,
                    url: url.to_owned(),
                },
            );
        };
        let start = (range_start as usize).min(bytes.len());
        Ok(super::super::model_manager::BekkoByteStream {
            start_offset: start as u64,
            total_bytes: Some(bytes.len() as u64),
            reader: Box::pin(std::io::Cursor::new(bytes[start..].to_vec())),
        })
    }
}

#[derive(Default)]
struct FakeSemanticBackend {
    loaded: AtomicBool,
    embedder: goat2_memory::semantic::DeterministicHashEmbedder,
}

impl goat2_memory::semantic::BekkoInferenceBackend for FakeSemanticBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
        self.loaded.store(true, Ordering::SeqCst);
        Ok(super::super::model_manager::BEKKO_ESTIMATED_RAM_BYTES)
    }

    fn unload(&self) {
        self.loaded.store(false, Ordering::SeqCst);
    }

    fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        use goat2_memory::semantic::Embedder as _;
        self.embedder.embed(texts)
    }
}

pub(super) fn build_mock_bekko_fixture() -> (
    super::super::model_manager::BekkoModelManifest,
    HashMap<String, Vec<u8>>,
) {
    use super::super::model_manager::{
        BEKKO_DEFAULT_REVISION, BEKKO_LICENSE, BEKKO_MODEL_ID, BekkoArtifactSpec,
        BekkoModelManifest, sha256_hex,
    };
    let model_bytes = vec![0x5Au8; 24 * 1024];
    let tok_bytes = b"{\"version\":\"1.0\"}".to_vec();
    let manifest = BekkoModelManifest {
        model_id: BEKKO_MODEL_ID.to_owned(),
        revision: BEKKO_DEFAULT_REVISION.to_owned(),
        license: BEKKO_LICENSE.to_owned(),
        artifacts: vec![
            BekkoArtifactSpec {
                filename: "model_quantized.onnx".to_owned(),
                url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
                sha256: sha256_hex(&model_bytes),
                size_bytes: model_bytes.len() as u64,
            },
            BekkoArtifactSpec {
                filename: "tokenizer.json".to_owned(),
                url: "https://example.test/bekko/tokenizer.json".to_owned(),
                sha256: sha256_hex(&tok_bytes),
                size_bytes: tok_bytes.len() as u64,
            },
        ],
    };
    let mut files = HashMap::new();
    files.insert(manifest.artifacts[0].url.clone(), model_bytes);
    files.insert(manifest.artifacts[1].url.clone(), tok_bytes);
    (manifest, files)
}

#[tokio::test]
async fn ws_download_is_non_blocking_streams_progress_prewarms_indexes_vectors_and_is_idempotent() {
    use goat2_contracts::MemorySemanticState;
    use goat2_memory::paths::INDEX_DIR;
    use goat2_memory::semantic::{VECTOR_INDEX_BIN_FILE, VECTOR_INDEX_META_FILE};

    let dir = tempfile::tempdir().expect("tempdir");
    let (manifest, files) = build_mock_bekko_fixture();
    let (gate_tx, gate_rx) = watch::channel(false);
    let (source, mut entered_rx) = GatedMockByteSource::new(files, gate_rx);

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        source.clone(),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    mgr.set_inference_backend(Arc::new(FakeSemanticBackend::default()));

    let svc = MemoryService::open_with_model_manager(
        dir.path().to_path_buf(),
        "home-mac",
        true,
        false,
        mgr,
    )
    .expect("open service");

    svc.write_file(EditRequest {
        path: "projects/bekko.md".to_owned(),
        content:
            "# Bekko\n\n## Current\n- Folder-first Markdown memory with local semantic vectors.\n"
                .to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write memory file");

    let mut status_rx = svc.watch_status();
    let mut sem_rx = svc.model_manager().watch_status();
    svc.start_background();

    // Explicit WS `"download"` must return immediately with `Downloading` while gate is closed.
    let first = tokio::time::timeout(
        Duration::from_secs(1),
        svc.handle_semantic_action("download"),
    )
    .await
    .expect("WS download must not block")
    .expect("download action");
    assert_eq!(first.state, MemorySemanticState::Downloading);
    assert_eq!(first.download_percent, Some(0));

    // Wait until the background task actually enters the gated byte source.
    tokio::time::timeout(Duration::from_secs(5), entered_rx.wait_for(|&n| n >= 1))
        .await
        .expect("background download started")
        .expect("entered channel open");

    // Concurrent `"download"` call must be idempotent and return immediately without spawning a second fetch.
    let second = tokio::time::timeout(
        Duration::from_secs(1),
        svc.handle_semantic_action("download"),
    )
    .await
    .expect("second WS download must not block")
    .expect("second download action");
    assert_eq!(second.state, MemorySemanticState::Downloading);
    assert_eq!(source.calls(), 1);

    // Release the gate: background download completes, auto-prewarms, and builds vector index.
    let _ = gate_tx.send(true);

    let final_sem = tokio::time::timeout(
        Duration::from_secs(5),
        sem_rx.wait_for(|st| st.state == MemorySemanticState::ReadyWarm && st.indexed_chunks > 0),
    )
    .await
    .expect("model reaches ReadyWarm with indexed vectors")
    .expect("semantic watch channel open")
    .clone();
    assert_eq!(final_sem.download_percent, Some(100));
    assert!(final_sem.ram_bytes > 0);
    assert_eq!(source.calls(), 2, "must fetch each artifact exactly once");

    // Debounced HostFrame::MemoryStatus feed must also receive the ReadyWarm + indexed_chunks update.
    let live_snap = tokio::time::timeout(
        Duration::from_secs(5),
        status_rx.wait_for(|snap| {
            snap.semantic.state == MemorySemanticState::ReadyWarm
                && snap.semantic.indexed_chunks > 0
        }),
    )
    .await
    .expect("status feed receives live semantic update")
    .expect("status channel open")
    .clone();
    assert_eq!(live_snap.semantic.ram_bytes, final_sem.ram_bytes);
    assert!(live_snap.dream_enabled);

    assert!(
        svc.memory_root()
            .join(INDEX_DIR)
            .join(VECTOR_INDEX_BIN_FILE)
            .is_file()
    );
    assert!(
        svc.memory_root()
            .join(INDEX_DIR)
            .join(VECTOR_INDEX_META_FILE)
            .is_file()
    );
    svc.shutdown();
}

#[tokio::test]
async fn startup_auto_download_respects_guard_runs_non_blockingly_and_cancels_on_shutdown() {
    use goat2_contracts::MemorySemanticState;

    // 1. Default in tests: auto-download on startup is OFF.
    let dir_off = tempfile::tempdir().expect("tempdir");
    let (manifest_off, files_off) = build_mock_bekko_fixture();
    let (_gate_off_tx, gate_off_rx) = watch::channel(false);
    let (source_off, _entered_off_rx) = GatedMockByteSource::new(files_off, gate_off_rx);
    let mgr_off = BekkoModelManager::with_manifest_and_source(
        dir_off.path().to_path_buf(),
        true,
        manifest_off,
        source_off.clone(),
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    let svc_off = MemoryService::open_with_model_manager(
        dir_off.path().to_path_buf(),
        "home-mac",
        true,
        false,
        mgr_off,
    )
    .expect("open service off");
    svc_off.start_background();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(source_off.calls(), 0);
    assert_eq!(
        svc_off.semantic_status().state,
        MemorySemanticState::NotDownloaded
    );
    svc_off.shutdown();

    // 2. Enabled explicitly: `start_background` kicks off non-blocking download and `shutdown` cancels cleanly.
    let dir_on = tempfile::tempdir().expect("tempdir");
    let (manifest_on, files_on) = build_mock_bekko_fixture();
    let (_gate_on_tx, gate_on_rx) = watch::channel(false);
    let (source_on, mut entered_on_rx) = GatedMockByteSource::new(files_on, gate_on_rx);
    let mgr_on = BekkoModelManager::with_manifest_and_source(
        dir_on.path().to_path_buf(),
        true,
        manifest_on,
        source_on,
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    let svc_on = MemoryService::open_with_model_manager(
        dir_on.path().to_path_buf(),
        "home-mac",
        true,
        false,
        mgr_on,
    )
    .expect("open service on");
    svc_on.set_auto_download_on_startup(true);
    svc_on.start_background();

    tokio::time::timeout(Duration::from_secs(5), entered_on_rx.wait_for(|&n| n >= 1))
        .await
        .expect("startup auto-download entered source")
        .expect("entered channel open");
    assert_eq!(
        svc_on.semantic_status().state,
        MemorySemanticState::Downloading
    );

    svc_on.shutdown();

    // Wait until the RAII drop guard clears `download_in_flight`.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while svc_on.download_in_flight.load(Ordering::SeqCst) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for cancelled startup download to stop"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_ne!(
        svc_on.semantic_status().state,
        MemorySemanticState::Downloading
    );
    assert!(!svc_on.model_manager().is_installed_on_disk());
}

async fn open_bekko_svc(
    prewarm: bool,
) -> (
    tempfile::TempDir,
    Arc<MemoryService>,
    Arc<BekkoModelManager>,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (manifest, files) = build_mock_bekko_fixture();
    let (_gate_tx, gate_rx) = watch::channel(true);
    let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);
    let mm = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        source,
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    mm.set_inference_backend(Arc::new(FakeSemanticBackend::default()));
    mm.download().await.expect("install test model");
    if prewarm {
        mm.prewarm();
    }
    let svc = MemoryService::open_with_model_manager(
        dir.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");
    (dir, svc, mm)
}

#[tokio::test]
async fn hybrid_rebuild_rebuilds_fts_and_vectors_and_ui_command_search_uses_v2_hybrid() {
    use goat2_contracts::{MemoryMatchKind, MemorySemanticState};
    use goat2_memory::paths::INDEX_DIR;
    use goat2_memory::semantic::{VECTOR_INDEX_BIN_FILE, VECTOR_INDEX_META_FILE};

    // Default open attaches default ONNX backend when available.
    let (_d_def, svc_def) = open_svc("home-mac", false);
    let default_available = goat2_memory::semantic::default_onnx_backend().is_some();
    assert_eq!(
        svc_def.model_manager().has_inference_backend(),
        default_available
    );
    if cfg!(feature = "semantic-onnx") {
        assert!(default_available);
    }

    let (_dir, svc, mm) = open_bekko_svc(false).await;
    assert_eq!(mm.status().state, MemorySemanticState::ReadyUnloaded);
    write_doc(
        &svc,
        "projects/bekko.md",
        "# Bekko\n\n## Current\n- 병준은 마크다운 기반 로컬 메모리와 시맨틱 검색을 사용한다.\n",
    )
    .await;

    let bin_path = svc
        .memory_root()
        .join(INDEX_DIR)
        .join(VECTOR_INDEX_BIN_FILE);
    let meta_path = svc
        .memory_root()
        .join(INDEX_DIR)
        .join(VECTOR_INDEX_META_FILE);
    assert!(!bin_path.exists());

    let sem_status = crate::memory::commands::semantic_action(&svc, "rebuild".to_owned())
        .await
        .unwrap()
        .memory_semantic
        .unwrap();
    assert_eq!(sem_status.state, MemorySemanticState::ReadyWarm);
    assert!(sem_status.indexed_chunks > 0 && sem_status.stale_files == 0);
    let build = sem_status.vector_build.as_ref().unwrap();
    assert_eq!(build.reason, "missing_or_invalid_index");
    assert_eq!(build.outcome, "committed");
    assert_eq!(build.provider, "unknown");
    assert!(
        build.items > 0
            && build.chunks == sem_status.indexed_chunks
            && build.duration_ms.is_some()
            && build.error.is_none()
    );
    assert!(bin_path.is_file() && meta_path.is_file());
    let built_at = sem_status.last_built_at.as_ref().unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(built_at).is_ok());

    let search_res = crate::memory::commands::search(
        &svc,
        "병준 로컬 메모리 시맨틱 검색".to_owned(),
        None,
        None,
        None,
        Some(5),
    )
    .await
    .unwrap()
    .memory_search
    .unwrap();
    assert!(!search_res.hits.is_empty());
    assert_eq!(search_res.hits[0].path, "projects/bekko.md");
    assert!(matches!(
        search_res.hits[0].match_kind,
        MemoryMatchKind::Hybrid | MemoryMatchKind::Semantic | MemoryMatchKind::Fts
    ));

    let snap = svc.refresh_status_now().await.unwrap();
    assert_eq!(snap.semantic.state, MemorySemanticState::ReadyWarm);
    assert_eq!(snap.semantic.indexed_chunks, sem_status.indexed_chunks);
    assert_eq!(snap.semantic.last_built_at.as_ref(), Some(built_at));
}

#[tokio::test]
async fn after_an_idle_unload_turn_recall_rewarms_the_model_and_a_session_start_does_not() {
    use goat2_contracts::MemorySemanticState;

    let (_dir, svc, _) = open_bekko_svc(false).await;
    assert_eq!(
        svc.handle_semantic_action("prewarm").await.unwrap().state,
        MemorySemanticState::ReadyWarm
    );
    assert_eq!(
        svc.handle_semantic_action("unload").await.unwrap().state,
        MemorySemanticState::ReadyUnloaded
    );
    assert!(!svc.model_manager().is_vector_ready());

    let mut sem_rx = svc.model_manager().watch_status();
    svc.on_session_started();
    assert_eq!(svc.model_manager().active_sessions(), 1);
    assert!(!svc.prewarm_in_flight.load(Ordering::SeqCst));

    svc.trigger_turn_prewarm();
    let rewarmed = tokio::time::timeout(
        Duration::from_secs(5),
        sem_rx.wait_for(|st| st.state == MemorySemanticState::ReadyWarm),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(rewarmed.state, MemorySemanticState::ReadyWarm);
    assert!(svc.model_manager().is_vector_ready());
    svc.on_session_ended();
    assert_eq!(svc.model_manager().active_sessions(), 0);
}

#[tokio::test]
async fn ui_commands_search_handles_short_queries_and_deduplicates_per_file_and_tracks_stale() {
    let (_dir, svc) = open_svc("home-mac", false);
    write_doc(
        &svc,
        "concepts/tooling.md",
        "# Tooling\n\n## Current\n- CI pipeline runs Go checks.\n\n## More\n- CI pipeline caches Go modules and rust crates.\n",
    )
    .await;
    assert!(svc.semantic_status().stale_files >= 1);
    assert!(
        svc.handle_semantic_action("rebuild")
            .await
            .unwrap()
            .stale_files
            >= 1
    );

    let ci_res = crate::memory::commands::search(&svc, "CI".to_owned(), None, None, None, Some(5))
        .await
        .unwrap()
        .memory_search
        .unwrap();
    assert!(ci_res.hits.iter().any(|h| h.path == "concepts/tooling.md"));

    let multi_res =
        crate::memory::commands::search(&svc, "pipeline".to_owned(), None, None, None, Some(10))
            .await
            .unwrap()
            .memory_search
            .unwrap();
    assert_eq!(
        multi_res
            .hits
            .iter()
            .filter(|h| h.path == "concepts/tooling.md")
            .count(),
        1
    );
}

#[tokio::test]
async fn vector_rebuild_respects_shutdown_cancel_flag() {
    let (_dir, svc, _) = open_bekko_svc(true).await;
    write_doc(
        &svc,
        "concepts/cancel.md",
        "## Current\n- Cancellation test entry.\n",
    )
    .await;

    let cancel = AtomicBool::new(true);
    assert_eq!(
        rebuild_vectors_unlocked(&svc.store, &svc.model_manager, &cancel, false).unwrap(),
        VectorRebuildOutcome::Skipped
    );
    let chunks = svc
        .run_blocking(|s| s.collect_vector_chunks())
        .await
        .unwrap();
    let built = goat2_memory::semantic::VectorIndex::build_in_memory_batched(
        svc.memory_root(),
        "test-model",
        "test-sha",
        goat2_memory::semantic::BEKKO_EMBEDDING_DIM,
        &chunks,
        Some(&cancel),
        |texts| {
            svc.model_manager()
                .with_ready_embedder(|emb| emb.unwrap().embed(texts))
        },
    );
    assert!(matches!(built, Err(MemoryError::IndexUnavailable(_))));
}

#[tokio::test]
async fn permanent_forget_mid_unlocked_rebuild_never_resurrects_vectors_on_disk_or_in_memory() {
    use goat2_memory::paths::INDEX_DIR;
    use goat2_memory::semantic::VECTOR_INDEX_META_FILE;

    let (_dir, svc, _) = open_bekko_svc(true).await;
    write_doc(
        &svc,
        "projects/secret-terrace.md",
        "# Secret\n\n## Secret Bamboo Terrace\n- Confidential location note.\n",
    )
    .await;
    write_doc(
        &svc,
        "projects/public-keep.md",
        "# Keep\n\n## Public Keep\n- Regular engineering decision.\n",
    )
    .await;
    svc.handle_semantic_action("rebuild").await.unwrap();

    let (snapshot_epoch, pre_forget_chunks) = svc
        .run_blocking(|s| Ok((s.mutation_epoch(), s.collect_vector_chunks()?)))
        .await
        .unwrap();
    assert!(
        pre_forget_chunks
            .iter()
            .any(|c| c.path == "projects/secret-terrace.md")
    );

    let forget_res = svc
        .forget(ForgetRequest {
            path: Some("projects/secret-terrace.md".to_owned()),
            actor: "ui".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!forget_res.noop);

    let (model_id, model_sha, dim) = svc.model_manager().with_ready_embedder(|emb| {
        let e = emb.unwrap();
        (
            e.model_id().to_owned(),
            e.model_sha256().to_owned(),
            e.dimension(),
        )
    });
    let stale_built = goat2_memory::semantic::VectorIndex::build_in_memory_batched(
        svc.memory_root(),
        &model_id,
        &model_sha,
        dim,
        &pre_forget_chunks,
        None,
        |texts| {
            svc.model_manager()
                .with_ready_embedder(|emb| emb.unwrap().embed(texts))
        },
    )
    .unwrap();

    let committed = svc
        .run_blocking(move |s| s.commit_rebuilt_vector_index(snapshot_epoch, stale_built))
        .await
        .unwrap();
    assert_eq!(committed, None);

    let in_mem = svc
        .run_blocking(|s| {
            Ok(s.vector_index().meta().is_some_and(|m| {
                m.entries.iter().any(|e| {
                    e.path == "projects/secret-terrace.md" || e.section_title.contains("Bamboo")
                })
            }))
        })
        .await
        .unwrap();
    assert!(!in_mem);

    let meta_json = fs::read_to_string(
        svc.memory_root()
            .join(INDEX_DIR)
            .join(VECTOR_INDEX_META_FILE),
    )
    .unwrap();
    assert!(!meta_json.contains("secret-terrace") && !meta_json.contains("Bamboo"));
}

#[tokio::test]
async fn failed_prewarm_error_state_is_not_retried_on_session_start_or_search() {
    use goat2_contracts::MemorySemanticState;
    use std::sync::atomic::AtomicUsize;

    struct CountingFailBackend {
        loads: Arc<AtomicUsize>,
    }

    impl goat2_memory::semantic::BekkoInferenceBackend for CountingFailBackend {
        fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, MemoryError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            Err(MemoryError::IndexUnavailable(
                "simulated corrupt onnx".to_owned(),
            ))
        }
        fn unload(&self) {}
        fn is_loaded(&self) -> bool {
            false
        }
        fn embed_batch(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
            Err(MemoryError::IndexUnavailable("not loaded".to_owned()))
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let (manifest, files) = build_mock_bekko_fixture();
    let (_gate_tx, gate_rx) = watch::channel(true);
    let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);
    let loads = Arc::new(AtomicUsize::new(0));
    let mm = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        source,
        Duration::from_secs(600),
    );
    mm.set_inference_backend(Arc::new(CountingFailBackend {
        loads: Arc::clone(&loads),
    }));
    mm.download().await.expect("install model");

    let svc = MemoryService::open_with_model_manager(
        dir.path().to_path_buf(),
        "home-mac",
        true,
        false,
        Arc::clone(&mm),
    )
    .expect("open service");

    // First explicit prewarm fails -> transitions to Error (1 load attempt).
    let failed = svc
        .handle_semantic_action("prewarm")
        .await
        .expect("prewarm result");
    assert_eq!(failed.state, MemorySemanticState::Error);
    assert_eq!(loads.load(Ordering::SeqCst), 1);

    // Subsequent session starts and searches must NOT retry loading in Error state!
    svc.on_session_started();
    let _ = svc
        .search_hybrid(goat2_memory::search::HybridSearchV2Request {
            query: "hello world".to_owned(),
            ..Default::default()
        })
        .await
        .expect("search fallback");
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(
        loads.load(Ordering::SeqCst),
        1,
        "Error state must not retry ONNX load on every session start or search"
    );
    svc.on_session_ended();
}

#[tokio::test]
async fn refresh_status_now_populates_all_v2_runtime_fields_and_stage_subscriber_broadcasts_live_transitions()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false)
        .expect("open service");

    // Initial snapshot from open() already has live v2 fields populated.
    let initial = svc.watch_status().borrow().clone();
    assert_eq!(
        initial.memory_root_path,
        svc.memory_root().display().to_string()
    );
    assert!(initial.semantic.enabled);
    assert_eq!(initial.episodic_retention, MemoryEpisodicRetention::Days90);
    assert!(initial.dream_enabled);
    assert!(!initial.dream_require_l1_approval);
    assert_eq!(initial.dream_leader_device.as_deref(), Some("home-mac"));
    assert_eq!(initial.dream_pending_sessions, 0);
    assert!(initial.dream_stage.is_none());
    assert!(!initial.has_git_dir);
    assert!(initial.pending_l1_approval.is_none());

    // Mutate live v2 settings, create .git dir, record pending sessions, and mark files stale.
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days30,
        false,
        false,
        false,
    );
    fs::create_dir_all(svc.memory_root().join(".git")).expect("mkdir .git");
    svc.dream_engine()
        .cursor_store()
        .record_completed_session()
        .unwrap();
    svc.dream_engine()
        .cursor_store()
        .record_completed_session()
        .unwrap();
    svc.model_manager().update_index_counts(0, 2);

    let refreshed = svc.refresh_status_now().await.expect("refresh_status_now");
    assert_eq!(
        refreshed.memory_root_path,
        svc.memory_root().display().to_string()
    );
    assert!(!refreshed.semantic.enabled);
    assert_eq!(refreshed.semantic.indexed_chunks, 0);
    assert_eq!(refreshed.semantic.stale_files, 2);
    assert_eq!(
        refreshed.episodic_retention,
        MemoryEpisodicRetention::Days30
    );
    assert!(!refreshed.dream_enabled);
    assert!(!refreshed.dream_require_l1_approval);
    assert_eq!(refreshed.dream_leader_device.as_deref(), Some("home-mac"));
    assert_eq!(refreshed.dream_pending_sessions, 2);
    assert!(refreshed.has_git_dir);

    // Verify JSON serialization preserves explicit `false` booleans on the wire.
    let wire = serde_json::to_value(&refreshed).expect("serialize status");
    assert_eq!(wire["dreamEnabled"], serde_json::json!(false));
    assert_eq!(wire["dreamRequireL1Approval"], serde_json::json!(false));
    assert_eq!(wire["semantic"]["enabled"], serde_json::json!(false));
    assert_eq!(wire["hasGitDir"], serde_json::json!(true));

    // Start background tasks and verify stage_tx has an active subscriber that broadcasts live
    // dream_stage transitions on watch_status().
    svc.start_background();
    let mut status_rx = svc.watch_status();
    let _ = status_rx.borrow_and_update();

    let (seen_stage_tx, seen_stage_rx) = tokio::sync::oneshot::channel::<Option<String>>();
    let collector = tokio::spawn(async move {
        let mut seen = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if tokio::time::timeout(Duration::from_millis(500), status_rx.changed())
                .await
                .is_ok_and(|r| r.is_ok())
            {
                let st = status_rx.borrow_and_update().dream_stage.clone();
                if st.is_some() {
                    seen = st;
                    break;
                }
            }
        }
        let _ = seen_stage_tx.send(seen);
    });

    // The counter drains only with durable progress. Give these completed sessions
    // real work so the status transition exercises a successful commit.
    let ep = svc.memory_root().join("episodic/2026-12-13");
    fs::create_dir_all(&ep).unwrap();
    fs::write(ep.join("dev.md"), "# Episodic Log — 2026-12-13 (device: dev)\n\n## 10:00 UTC · thread:status\n<!-- e:01JSTATUS00000000000000001 src:user observed:2026-12-13 scope:shared -->\n- Always check formatting before a release.\n").unwrap();

    // Use a custom leader oracle that briefly yields in Stage 4 so the stage transition task
    // reliably observes a non-None stage.
    struct YieldingLeaderOracle;
    #[async_trait::async_trait]
    impl crate::memory::dream::DreamLeaderOracle for YieldingLeaderOracle {
        async fn leader_status(&self) -> crate::memory::dream::DreamLeaderStatus {
            tokio::time::sleep(Duration::from_millis(25)).await;
            crate::memory::dream::DreamLeaderStatus {
                is_leader: true,
                leader_device: Some("home-mac".to_owned()),
                raft_term: None,
                reason: "test_leader".to_owned(),
            }
        }
    }
    svc.dream_engine()
        .set_leader_oracle(Arc::new(YieldingLeaderOracle));

    let dream_res = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            dry_run: false,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Never,
            model_policy: Some(DreamModelPolicy::DeterministicOnly),
            ..TransactionalDreamOptions::default()
        })
        .await
        .expect("run dream");
    assert_eq!(dream_res.report.status, MemoryDreamStatus::Completed);

    assert_eq!(dream_res.entries_consumed, 1);
    let seen_stage = seen_stage_rx.await.expect("collector result");
    collector.await.expect("collector join");
    assert!(
        seen_stage.is_some(),
        "expected watch_status() to observe a live dream_stage transition"
    );

    let after_dream = svc.refresh_status_now().await.expect("refresh after dream");
    assert!(after_dream.dream_stage.is_none());
    assert!(after_dream.dream_last_run_at.is_some());
    assert_eq!(after_dream.dream_pending_sessions, 0);
}

/// Bounded wait for the outcome a background "Dream now" run publishes under `run_id`.
async fn wait_for_dream_outcome(
    svc: &MemoryService,
    run_id: &str,
) -> goat2_contracts::MemoryDreamRunOutcome {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(found) = svc
            .dream_engine()
            .recent_outcomes()
            .into_iter()
            .find(|o| o.run_id == run_id)
        {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no dream outcome for {run_id}"
        );
        // discipline-allow: test-fixed-sleep bounded 10 s poll of in-process dream outcomes, no child process
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn pending_l1_approval_lifecycle_surfaces_in_status_survives_restart_and_supports_approve_and_reject()
 {
    let (dir, svc) = open_svc("home-mac", false);
    svc.update_dream_model(goat2_contracts::MemoryDreamModelConfig {
        mode: goat2_contracts::MemoryDreamModelMode::DeterministicOnly,
        selection: None,
    });
    assert!(!svc.dream_require_l1_approval());
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        true,
        true,
    );
    assert!(svc.dream_require_l1_approval());

    seed_shard(
        &svc,
        "2026-12-02",
        "home-mac",
        "# Episodic Log — 2026-12-02 (device: home-mac)\n\n## 10:00 UTC · thread:t1 · project:goat2\n<!-- e:01JE9Z2A2B3C4D5E6F7G8H9J0K src:user observed:2026-12-02 scope:shared -->\n- Always run cargo clippy with -D warnings before pushing.\n",
    );

    let started = crate::memory::commands::dream_now(&svc, Some(false))
        .await
        .unwrap()
        .memory_dream
        .unwrap();
    assert_eq!(started.status, MemoryDreamStatus::Running);
    assert_eq!(
        wait_for_dream_outcome(&svc, &started.run_id).await.status,
        MemoryDreamStatus::Completed
    );
    assert!(svc.read_file("MEMORY.md".to_owned(), false).await.is_err());

    let pending = svc.pending_l1_approval().unwrap().unwrap();
    assert!(
        pending
            .proposed_content
            .contains("Always run cargo clippy with -D warnings before pushing.")
    );
    assert!(pending.unified_diff.contains("MEMORY.md"));
    assert_eq!(
        svc.refresh_status_now()
            .await
            .unwrap()
            .pending_l1_approval
            .as_ref(),
        Some(&pending)
    );

    // Restart recovers pending L1 right into initial status snapshot.
    let svc_restarted =
        MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    svc_restarted.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        true,
        true,
    );
    assert_eq!(
        svc_restarted
            .watch_status()
            .borrow()
            .pending_l1_approval
            .as_ref(),
        Some(&pending)
    );
    assert!(
        crate::memory::commands::approve_pending_l1(
            &svc_restarted,
            Some("dream-wrong-id".to_owned())
        )
        .await
        .is_err()
    );

    let reject_res =
        crate::memory::commands::reject_pending_l1(&svc_restarted, Some(pending.run_id.clone()))
            .await
            .unwrap()
            .memory_pending_l1
            .unwrap();
    assert!(!reject_res.approved && reject_res.applied);
    assert_eq!(reject_res.run_id.as_deref(), Some(pending.run_id.as_str()));
    assert!(
        svc_restarted
            .read_file("MEMORY.md".to_owned(), false)
            .await
            .is_err()
    );
    assert!(
        svc_restarted
            .watch_status()
            .borrow()
            .pending_l1_approval
            .is_none()
    );

    // Stage second proposal and approve via RPC.
    seed_shard(
        &svc_restarted,
        "2026-12-02",
        "home-mac",
        "# Episodic Log — 2026-12-02 (device: home-mac)\n\n## 11:00 UTC · thread:t2 · project:goat2\n<!-- e:01JE9Z3A2B3C4D5E6F7G8H9J0L src:user observed:2026-12-02 scope:shared -->\n- Always keep CARGO_BUILD_JOBS=2 on shared lane machines.\n",
    );
    let second = crate::memory::commands::dream_now(&svc_restarted, Some(false))
        .await
        .unwrap()
        .memory_dream
        .unwrap();
    wait_for_dream_outcome(&svc_restarted, &second.run_id).await;
    let pending2 = svc_restarted.pending_l1_approval().unwrap().unwrap();

    let mut sync_rx = svc_restarted.subscribe_sync_triggers();
    let approve_res =
        crate::memory::commands::approve_pending_l1(&svc_restarted, Some(pending2.run_id.clone()))
            .await
            .unwrap()
            .memory_pending_l1
            .unwrap();
    assert!(approve_res.approved && approve_res.applied && approve_res.revision.is_some());
    assert_eq!(
        approve_res.run_id.as_deref(),
        Some(pending2.run_id.as_str())
    );

    assert!(
        read_doc(&svc_restarted, "MEMORY.md")
            .await
            .contains("Always keep CARGO_BUILD_JOBS=2 on shared lane machines.")
    );
    assert!(svc_restarted.pending_l1_approval().unwrap().is_none());
    assert!(
        svc_restarted
            .watch_status()
            .borrow()
            .pending_l1_approval
            .is_none()
    );
    assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));

    let runs = svc_restarted
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(
        runs.iter()
            .any(|r| r.files.iter().any(|f| f.path == "MEMORY.md"))
    );
}

#[tokio::test]
async fn stale_pending_l1_approval_auto_expires_on_startup_and_dream_start() {
    let (dir, svc) = open_svc("home-mac", false);
    write_doc(
        &svc,
        "MEMORY.md",
        "# Memory\n\n## Current\n- Initial rule.\n",
    )
    .await;
    write_doc(&svc, "USER.md", "# User\n\n## Current\n- Prefers Rust.\n").await;

    let pending_path = svc.memory_root().join(".dream/pending_l1_approval.json");
    fs::create_dir_all(pending_path.parent().unwrap()).unwrap();
    let stale_single = serde_json::json!({
        "runId": "dream-stale-single", "at": "2026-12-10T00:00:00Z",
        "baseSha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "proposedContent": "# Memory\n\n## Current\n- Stale proposal.\n",
        "unifiedDiff": "--- a/MEMORY.md\n+++ b/MEMORY.md\n", "path": "MEMORY.md"
    });
    fs::write(
        &pending_path,
        serde_json::to_vec_pretty(&stale_single).unwrap(),
    )
    .unwrap();

    drop(svc);
    let reopened = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    assert!(reopened.pending_l1_approval().unwrap().is_none());
    assert!(
        reopened
            .watch_status()
            .borrow()
            .pending_l1_approval
            .is_none()
    );
    assert!(!pending_path.exists());

    let user_sha = goat2_memory::io::sha256_hex(read_doc(&reopened, "USER.md").await.as_bytes());
    let mixed = serde_json::json!({
        "items": [
            { "runId": "dream-mixed", "at": "2026-12-12T00:00:00Z", "baseSha256": "deadbeef00000000000000000000000000000000000000000000000000000000", "proposedContent": "# Memory\n\n## Current\n- Stale memory edit.\n", "unifiedDiff": "--- a/MEMORY.md\n+++ b/MEMORY.md\n", "path": "MEMORY.md" },
            { "runId": "dream-mixed", "at": (Utc::now() - chrono::Duration::hours(1)).to_rfc3339(), "baseSha256": user_sha, "proposedContent": "# User\n\n## Current\n- Prefers Rust.\n- Likes concise summaries.\n", "unifiedDiff": "--- a/USER.md\n+++ b/USER.md\n", "path": "USER.md" }
        ],
        "cleanupMigration": true
    });
    fs::write(&pending_path, serde_json::to_vec_pretty(&mixed).unwrap()).unwrap();

    let det = |dry_run| TransactionalDreamOptions {
        force: true,
        dry_run,
        require_l1_approval: true,
        model_policy: Some(DreamModelPolicy::DeterministicOnly),
        ..Default::default()
    };
    reopened
        .run_transactional_dream_now(det(true))
        .await
        .unwrap();
    assert_eq!(
        reopened
            .dream_engine()
            .pending_l1_approvals()
            .unwrap()
            .len(),
        2
    );

    reopened
        .run_transactional_dream_now(det(false))
        .await
        .unwrap();
    let remaining = reopened.dream_engine().pending_l1_approvals().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].path.as_deref(), Some("USER.md"));
    assert!(
        fs::read_to_string(&pending_path)
            .unwrap()
            .contains("\"cleanupMigration\": true")
    );
}

#[tokio::test]
async fn watcher_suppresses_remove_revert_forget_remote_sync_and_retention_and_exposes_tombstone_progress()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true)
        .expect("open service");
    svc.register_trusted_peer("laptop-peer");
    // Seed the pre-existing expired episodic shard before starting the watcher so
    // `seed_from_disk()` tracks it and Step 4 exercises only `prune_expired_episodic`
    // without an unsuppressed raw external write.
    let old_dir = svc.memory_root().join("episodic/2025-01-01");
    fs::create_dir_all(&old_dir).unwrap();
    fs::write(
        old_dir.join("home-mac.md"),
        "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
    )
    .unwrap();
    svc.start_watcher(MemoryWatcherConfig {
        debounce: Duration::from_millis(60),
        history_coalesce: Duration::from_secs(300),
    })
    .expect("start watcher");

    // 1. Write then remove_file -> must NOT record a false "Edited/Removed outside GOAT" run.
    svc.write_file(EditRequest {
        path: "concepts/removable.md".to_owned(),
        content: "# Removable\n\nTemporary note.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write removable");
    let remove_run = svc
        .remove_file("concepts/removable.md".to_owned(), None, "ui")
        .await
        .expect("remove_file");

    // 2. Write a second file, forget it by path -> suppresses watcher and exposes
    //    tombstone_purge_progress on refresh_status_now().
    svc.write_file(EditRequest {
        path: "concepts/forgettable.md".to_owned(),
        content: "# Forgettable\n\nSecretly temporary fact.\n".to_owned(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "ui".to_owned(),
        source: None,
    })
    .await
    .expect("write forgettable");
    let forget_res = svc
        .forget(ForgetRequest {
            memory_id: None,
            sentence: None,
            source_id: None,
            path: Some("concepts/forgettable.md".to_owned()),
            actor: "ui".to_owned(),
            caller_thread_id: None,
        })
        .await
        .expect("forget");
    assert!(!forget_res.tombstone_id.is_empty());

    // 3. Revert the remove_file run (restores concepts/removable.md) then revert the revert
    //    (removes concepts/removable.md again via revert_run -> NotFound branch).
    let revert_restore = svc
        .revert_run(remove_run.run_id.clone(), None)
        .await
        .expect("revert restore");
    let revert_remove = svc
        .revert_run(revert_restore.revert_run_id.clone(), None)
        .await
        .expect("revert back to removed");
    assert!(
        revert_remove
            .restored_files
            .iter()
            .any(|p| p == "concepts/removable.md")
    );

    // 4. Prune an expired episodic shard via service facade -> suppresses watcher & syncs.
    let prune_res = svc
        .prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
        .await
        .expect("prune expired episodic");
    assert_eq!(prune_res.pruned_shards, 1);

    // Wait past 2x watcher debounce to confirm no false external-editor runs appear.
    tokio::time::sleep(Duration::from_millis(220)).await;

    let runs = svc.list_history_runs(Some(50), None).await.expect("runs");
    let external_runs: Vec<&MemoryHistoryRun> = runs
        .iter()
        .filter(|r| r.actor == "external-editor")
        .collect();
    assert!(
        external_runs.is_empty(),
        "internal remove/revert/forget/prune must not create external-editor history runs: {external_runs:?}"
    );

    // 5. Status snapshot exposes tombstone_purge_progress for both forget and retention prune.
    let status = svc.refresh_status_now().await.expect("refresh_status_now");
    let progress = status
        .tombstone_purge_progress
        .iter()
        .find(|p| p.tombstone_id == forget_res.tombstone_id)
        .expect("tombstone purge progress present in MemoryStatusSnapshot");
    assert_eq!(progress.total_devices, 2);
    assert_eq!(progress.acked_devices, vec!["home-mac".to_owned()]);
    assert_eq!(progress.pending_devices, vec!["laptop-peer".to_owned()]);

    svc.shutdown();
}

#[tokio::test]
async fn forget_and_remote_forget_scrub_persisted_receipts_across_unloaded_threads_and_cap_progress()
 {
    let (dir, svc) = open_svc("home-mac", true);
    let thread_a = ThreadId::new("thread-persisted-a");
    let caller_a = test_caller("thread-persisted-a", "run-a1");

    write_doc(
        &svc,
        "concepts/sensitive-receipt.md",
        "# Sensitive\n\nSecret phrase OMEGA_RECEIPT_TOKEN_42.\n",
    )
    .await;
    let _ = mcp::handle_read(
        &svc,
        &caller_a,
        MemoryReadArgs {
            path: "concepts/sensitive-receipt.md".into(),
            include_history: Some(false),
        },
    )
    .await;
    svc.receipts()
        .save_thread_receipts(svc.memory_root(), &thread_a)
        .unwrap();

    drop(svc);
    let svc2 = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, true).unwrap();
    assert!(!svc2.receipts().has_receipts(&thread_a));

    svc2.forget(ForgetRequest {
        sentence: Some("OMEGA_RECEIPT_TOKEN_42".into()),
        actor: "ui".to_owned(),
        ..Default::default()
    })
    .await
    .unwrap();

    let reloaded = svc2.receipts().receipts_for_thread(&thread_a);
    assert!(!reloaded.is_empty());
    assert!(reloaded.iter().all(|r| r.entries.iter().all(|e| {
        !e.excerpt
            .as_deref()
            .unwrap_or("")
            .contains("OMEGA_RECEIPT_TOKEN_42")
    })));

    svc2.register_trusted_peer("laptop-peer");
    for i in 0..80u64 {
        svc2.track_tombstone_acks(&[(&format!("tomb-{i:03}"), "home-mac", i + 1)]);
    }
    let status = svc2.refresh_status_now().await.unwrap();
    assert!(status.tombstone_purge_progress.len() <= MAX_WIRE_TOMBSTONE_PURGE_PROGRESS);
}

#[tokio::test]
async fn watcher_post_io_suppression_beats_reconcile_before_await_for_write_revert_and_prune() {
    let (_dir, svc) = open_svc("home-mac", true);
    seed_shard(
        &svc,
        "2025-01-01",
        "home-mac",
        "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
    );
    svc.start_watcher(MemoryWatcherConfig {
        debounce: Duration::from_millis(60),
        history_coalesce: Duration::from_secs(300),
    })
    .unwrap();

    let watcher = svc
        .watcher
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap();
    let captured: Arc<Mutex<Vec<ExternalMemoryChange>>> = Arc::new(Mutex::new(Vec::new()));
    let in_hook = Arc::new(AtomicBool::new(false));
    let (weak_svc, cap_hook, w_hook) = (
        Arc::downgrade(&svc),
        Arc::clone(&captured),
        Arc::clone(&watcher),
    );
    svc.set_after_blocking_hook(Some(Arc::new(move || {
        if in_hook
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let _reset = AtomicFlagResetGuard(Arc::clone(&in_hook));
        let changes = w_hook.reconcile_now_for_test();
        if !changes.is_empty() {
            cap_hook
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend(changes.clone());
            if let Some(svc_ref) = weak_svc.upgrade() {
                svc_ref.handle_external_fs_changes(changes);
            }
        }
    })));

    for (path, body, ensure_ulid) in [
        (
            "concepts/post-io-plain.md",
            "# Post-IO Plain\n\nWritten without ULID frontmatter.\n",
            false,
        ),
        (
            "concepts/post-io-ulid.md",
            "# Post-IO ULID\n\nWritten with ULID frontmatter.\n",
            true,
        ),
    ] {
        svc.write_file_v2(
            edit_req(path, body, None),
            WriteV2Options {
                ensure_ulid,
                ..WriteV2Options::default()
            },
        )
        .await
        .unwrap();
    }

    let remove_run = svc
        .remove_file("concepts/post-io-plain.md".to_owned(), None, "ui")
        .await
        .unwrap();
    let revert_restore = svc.revert_run(remove_run.run_id, None).await.unwrap();
    let revert_remove = svc
        .revert_run(revert_restore.revert_run_id, None)
        .await
        .unwrap();
    assert!(
        revert_remove
            .restored_files
            .iter()
            .any(|p| p == "concepts/post-io-plain.md")
    );
    assert_eq!(
        svc.prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
            .await
            .unwrap()
            .pruned_shards,
        1
    );

    svc.set_after_blocking_hook(None);
    let captured_changes = captured.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let runs = svc.list_history_runs(Some(50), None).await.unwrap();
    svc.shutdown();
    assert!(
        captured_changes.is_empty(),
        "captured: {captured_changes:?}"
    );
    assert!(runs.iter().all(|r| r.actor != "external-editor"));
}

#[tokio::test]
async fn watcher_notifications_and_tracked_state_never_precede_durable_io_or_pollute_on_error() {
    use crate::memory::watcher::sha256_lf_hex;

    let (_dir, svc) = open_svc("home-mac", true);
    seed_shard(
        &svc,
        "2025-01-01",
        "home-mac",
        "# Episodic Log — 2025-01-01\n- Old entry to retire.\n",
    );
    svc.start_watcher(MemoryWatcherConfig::default()).unwrap();
    let watcher = svc
        .watcher
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap();
    let mut sync_rx = svc.subscribe_sync_triggers();

    let (baseline_edit, baseline_run) = svc
        .write_file_v2(
            edit_req(
                "concepts/durable.md",
                "# Durable\n\nBaseline content.\n",
                None,
            ),
            WriteV2Options::default(),
        )
        .await
        .unwrap();
    let baseline_run = baseline_run.unwrap();
    assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
    let durable_abs = svc.memory_root().join("concepts/durable.md");
    let baseline_disk = fs::read_to_string(&durable_abs).unwrap();
    let baseline_sha = sha256_lf_hex(&baseline_disk);
    let tracked = || watcher.tracked_sha256_for_test("concepts/durable.md");
    assert_eq!(tracked().as_deref(), Some(baseline_sha.as_str()));

    // Failing write/revert/remove must not emit SyncTrigger or pollute tracked state.
    let stale_req = edit_req(
        "concepts/durable.md",
        "# Durable\n\nStale overwrite attempt.\n",
        Some("wrong-revision".into()),
    );
    assert!(matches!(
        svc.write_file_v2(stale_req, WriteV2Options::default())
            .await,
        Err(MemoryError::Conflict { .. })
    ));
    assert!(sync_rx.try_recv().is_err() && tracked().as_deref() == Some(baseline_sha.as_str()));

    assert!(matches!(
        svc.revert_run("run-does-not-exist".to_owned(), None).await,
        Err(MemoryError::NotFound { .. })
    ));
    assert!(sync_rx.try_recv().is_err() && tracked().as_deref() == Some(baseline_sha.as_str()));

    assert!(matches!(
        svc.remove_file(
            "concepts/durable.md".into(),
            Some("wrong-revision".into()),
            "ui"
        )
        .await,
        Err(MemoryError::Conflict { .. })
    ));
    assert!(sync_rx.try_recv().is_err() && tracked().as_deref() == Some(baseline_sha.as_str()));

    // Succeeding update, revert-restore, revert-remove, and prune keep disk and watcher in sync.
    let upd_req = edit_req(
        "concepts/durable.md",
        "# Durable\n\nUpdated durable content.\n",
        Some(baseline_edit.revision),
    );
    let (_, updated_run) = svc
        .write_file_v2(
            upd_req,
            WriteV2Options {
                ensure_ulid: true,
                ..WriteV2Options::default()
            },
        )
        .await
        .unwrap();
    let updated_run = updated_run.unwrap();
    assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
    let updated_disk = fs::read_to_string(&durable_abs).unwrap();
    assert!(updated_disk.contains("Updated durable content."));
    assert_eq!(
        tracked().as_deref(),
        Some(sha256_lf_hex(&updated_disk).as_str())
    );

    let revert_restore = svc.revert_run(updated_run.run_id, None).await.unwrap();
    assert!(
        revert_restore
            .restored_files
            .iter()
            .any(|p| p == "concepts/durable.md")
    );
    assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
    let restored_disk = fs::read_to_string(&durable_abs).unwrap();
    assert_eq!(restored_disk, baseline_disk);
    assert_eq!(
        tracked().as_deref(),
        Some(sha256_lf_hex(&restored_disk).as_str())
    );

    let revert_remove = svc.revert_run(baseline_run.run_id, None).await.unwrap();
    assert!(
        revert_remove
            .restored_files
            .iter()
            .any(|p| p == "concepts/durable.md")
    );
    assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
    assert_eq!(
        fs::read_to_string(&durable_abs).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert_eq!(tracked(), None);

    let pruned = svc
        .prune_expired_episodic(MemoryEpisodicRetention::Days30, Utc::now())
        .await
        .unwrap();
    assert_eq!(pruned.pruned_shards, 1);
    assert!(matches!(sync_rx.try_recv(), Ok(SyncTrigger::LocalWrite)));
    let pruned_disk =
        fs::read_to_string(svc.memory_root().join("episodic/2025-01-01/home-mac.md")).unwrap();
    assert!(pruned_disk.contains("<!-- pruned:"));
    assert_eq!(
        watcher
            .tracked_sha256_for_test("episodic/2025-01-01/home-mac.md")
            .as_deref(),
        Some(sha256_lf_hex(&pruned_disk).as_str())
    );
    svc.shutdown();
}

#[tokio::test]
async fn memory_edit_automatically_clears_semantic_stale_files_via_debounced_vector_sync() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (manifest, files) = build_mock_bekko_fixture();
    let (_gate_tx, gate_rx) = watch::channel(true);
    let (source, _entered_rx) = GatedMockByteSource::new(files, gate_rx);

    let mgr = BekkoModelManager::with_manifest_and_source(
        dir.path().to_path_buf(),
        true,
        manifest,
        source,
        Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
    );
    mgr.download().await.expect("install mock bekko artifacts");
    mgr.set_inference_backend(Arc::new(FakeSemanticBackend::default()));

    let svc = MemoryService::open_with_model_manager(
        dir.path().to_path_buf(),
        "home-mac",
        true,
        false,
        mgr,
    )
    .expect("open service");
    svc.set_vector_sync_debounce_ms_for_test(25);
    svc.start_background();

    // Write 3 files in a rapid burst (simulating `memory.edit` batch).
    for i in 0..3 {
        svc.write_file(EditRequest {
            path: format!("projects/auto-vec-{i}.md"),
            content: format!("# Auto Vec {i}\n\n## Current\n- Semantic refresh note {i}.\n"),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "mcp".to_owned(),
            source: None,
        })
        .await
        .expect("write file");
    }

    // Wait boundedly for debounced background vector sync to clear `semantic.staleFiles` to 0.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let sem = svc.semantic_status();
        if sem.stale_files == 0 && sem.indexed_chunks >= 3 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "semantic.staleFiles stayed {} (indexed_chunks={}) after memory.edit burst",
            sem.stale_files,
            sem.indexed_chunks
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    svc.shutdown();
}

#[cfg(unix)]
#[tokio::test]
async fn ui_commands_search_includes_external_folders_only_without_a_narrower_filter() {
    let (_dir, svc) = open_svc("dev-5709", false);
    let vault_base = tempfile::Builder::new()
        .prefix("mem5709-vault-")
        .tempdir()
        .unwrap();
    let vault = vault_base.path().join("notes");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("external.md"),
        "# External\n\nexternal memory needle disposition alpha\n",
    )
    .unwrap();
    let added = svc
        .external_source_add(vault.to_string_lossy().into_owned(), Some("Notes".into()))
        .await
        .unwrap();
    assert_eq!(added.sources[0].file_count, 1);
    let ext_path = format!("external/{}/external.md", added.sources[0].id);
    write_doc(
        &svc,
        "concepts/disposition.md",
        "# Disposition\n\n- Disposition alpha is the internal note.\n",
    )
    .await;

    let run = |scope, project: Option<&str>, thread: Option<&str>, limit| {
        crate::memory::commands::search(
            &svc,
            "disposition alpha".to_owned(),
            scope,
            project.map(str::to_owned),
            thread.map(ThreadId::new),
            Some(limit),
        )
    };
    for scope in [None, Some(MemoryScope::User)] {
        let res = run(scope, None, None, 10)
            .await
            .unwrap()
            .memory_search
            .unwrap();
        let hit = res.hits.iter().find(|h| h.path == ext_path).unwrap();
        assert_eq!(hit.external_source.as_ref().unwrap().label, "Notes");
        assert!(res.hits.iter().any(|h| h.path == "concepts/disposition.md") && !res.incomplete);
    }
    for (scope, project, thread) in [
        (Some(MemoryScope::Project), None, None),
        (None, Some("demo"), None),
        (None, None, Some("thr-5709")),
    ] {
        let res = run(scope, project, thread, 10)
            .await
            .unwrap()
            .memory_search
            .unwrap();
        assert!(res.hits.iter().all(|h| !h.path.starts_with("external/")));
    }
    assert_eq!(
        run(None, None, None, 1)
            .await
            .unwrap()
            .memory_search
            .unwrap()
            .hits
            .len(),
        1
    );
}

impl MemoryService {
    pub(crate) fn installed_extractor(&self) -> Arc<dyn EpisodicLlmExtractor> {
        self.episodic_llm.read().unwrap().clone().unwrap()
    }
}

#[tokio::test]
async fn an_agent_saves_no_mark_syntax_and_a_persons_words_stay() {
    let (_dir, svc) = open_svc("dev-test", false);
    let caller = test_caller("thread-marks", "run-1");
    let rem = serde_json::from_value(serde_json::json!({
        "scope": "user", "memoryId": "deploy",
        "text": "Always deploy from the :mark[release branch]{rank=1 tone=good}."
    }))
    .unwrap();
    assert!(matches!(
        mcp::handle_remember(&svc, &caller, rem, None).await,
        SurfaceResult::Ok { .. }
    ));
    assert!(
        read_doc(&svc, "MEMORY.md")
            .await
            .contains("Always deploy from the release branch.")
    );

    let edit = |path: &str, content: &str| {
        serde_json::from_value(serde_json::json!({"path": path, "content": content})).unwrap()
    };
    assert!(matches!(
        mcp::handle_edit(
            &svc,
            &caller,
            edit(
                "concepts/release.md",
                "# Release\n- Ship on :mark[Friday]{rank=1}\n"
            )
        )
        .await,
        SurfaceResult::Ok { .. }
    ));
    assert!(
        read_doc(&svc, "concepts/release.md")
            .await
            .contains("- Ship on Friday\n")
    );

    let rule = "# Style\n- Write conclusions as :mark[text]{rank=1}\n";
    write_doc(&svc, "concepts/style.md", rule).await;
    let kept = read_doc(&svc, "concepts/style.md").await;
    assert!(kept.contains(":mark[text]{rank=1}"));
    assert!(matches!(
        mcp::handle_edit(
            &svc,
            &caller,
            edit("concepts/style.md", &format!("{kept}- Keep it short\n"))
        )
        .await,
        SurfaceResult::Ok { .. }
    ));
    let kept2 = read_doc(&svc, "concepts/style.md").await;
    assert!(kept2.contains(":mark[text]{rank=1}") && kept2.contains("Keep it short"));
}

#[tokio::test]
async fn p0_1_defaults_disable_l1_approval_and_toggle_drains_clean_pending_l1() {
    assert!(
        !goat2_contracts::HostSettings::default().memory_dream_require_l1_approval,
        "HostSettings default must auto-apply L1"
    );
    assert!(
        !TransactionalDreamOptions::default().require_l1_approval,
        "TransactionalDreamOptions default must auto-apply L1"
    );

    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "home-mac", true, false).unwrap();
    assert!(
        !svc.dream_require_l1_approval(),
        "MemoryService default must auto-apply L1"
    );

    // Enable L1 approval temporarily and stage a clean pending MEMORY.md proposal.
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        true,
        true,
    );
    svc.update_dream_model(goat2_contracts::MemoryDreamModelConfig {
        mode: goat2_contracts::MemoryDreamModelMode::DeterministicOnly,
        selection: None,
    });
    let shard_dir = svc.memory_root().join("episodic/2026-12-26");
    fs::create_dir_all(&shard_dir).unwrap();
    fs::write(
        shard_dir.join("home-mac.md"),
        "# Episodic Log — 2026-12-26 (device: home-mac)\n\n## 10:00 UTC · thread:t1\n<!-- e:01JP01DRAIN00000000000001 src:user observed:2026-12-26 scope:shared -->\n- Always run cargo fmt before opening a pull request.\n",
    )
    .unwrap();
    let staged = svc
        .run_transactional_dream_now(TransactionalDreamOptions {
            force: true,
            require_l1_approval: true,
            model_policy: Some(crate::memory::dream::DreamModelPolicy::DeterministicOnly),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(staged.pending_l1_approvals.len(), 1);
    assert!(svc.read_file("MEMORY.md".into(), false).await.is_err());

    // Toggling true -> false via update_settings_v2 must auto-apply the clean pending L1!
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        false,
        true,
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if svc.read_file("MEMORY.md".into(), false).await.is_ok()
            && svc.pending_l1_approval().unwrap().is_none()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "toggling require_l1_approval true->false did not drain clean pending L1"
        );
        // discipline-allow: test-fixed-sleep bounded 5 s poll of in-process async drain, no child process
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mem = svc.read_file("MEMORY.md".into(), false).await.unwrap();
    assert!(
        mem.content
            .contains("Always run cargo fmt before opening a pull request.")
    );
}

#[tokio::test]
async fn p0_1_boot_drain_enforces_home_leader_and_per_item_fault_isolation() {
    let fresh_at = (Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
    let clean_mem = goat2_contracts::MemoryPendingL1Approval {
        run_id: "dream-boot-clean".into(),
        at: fresh_at.clone(),
        base_sha256: goat2_memory::io::sha256_hex(b""),
        proposed_content: "# Global Operating Rules\n\n- Always verify boot drain.\n".into(),
        unified_diff: "+ boot drain".into(),
        path: Some("MEMORY.md".into()),
    };
    let bad_user = goat2_contracts::MemoryPendingL1Approval {
        run_id: "dream-boot-bad".into(),
        at: fresh_at,
        base_sha256: "deadbeef".into(),
        proposed_content: "# User\n\n- Stale SHA entry.\n".into(),
        unified_diff: "+ stale".into(),
        path: Some("USER.md".into()),
    };

    // 1. Non-Home follower must not auto-apply pending L1 on boot.
    let (_f_dir, follower) = open_svc("laptop", false);
    follower
        .dream_engine()
        .set_leader_oracle(Arc::new(FollowerOracle));
    let f_pending = follower
        .memory_root()
        .join(".dream/pending_l1_approval.json");
    fs::create_dir_all(f_pending.parent().unwrap()).unwrap();
    fs::write(&f_pending, serde_json::to_vec_pretty(&clean_mem).unwrap()).unwrap();
    follower.recover_incomplete_dreams().await.unwrap();
    assert!(follower.read_file("MEMORY.md".into(), false).await.is_err());

    // 2. Home leader applies clean MEMORY.md while dropping sibling stale USER.md.
    let (_h_dir, home) = open_svc("home-mac", false);
    let h_pending = home.memory_root().join(".dream/pending_l1_approval.json");
    fs::create_dir_all(h_pending.parent().unwrap()).unwrap();
    fs::write(
        &h_pending,
        serde_json::to_vec_pretty(
            &serde_json::json!({"items": [bad_user, clean_mem], "cleanupMigration": false}),
        )
        .unwrap(),
    )
    .unwrap();
    home.recover_incomplete_dreams().await.unwrap();
    assert!(
        read_doc(&home, "MEMORY.md")
            .await
            .contains("Always verify boot drain.")
    );
    assert!(home.read_file("USER.md".into(), false).await.is_err());
    assert!(home.pending_l1_approval().unwrap().is_none());
    let runs = home
        .list_history_runs(Some(10), Some(MemoryHistoryRunKind::Dreaming))
        .await
        .unwrap();
    assert!(
        runs.iter()
            .any(|r| r.revertible && r.summary.contains("Auto-applied pending dreamed MEMORY.md"))
    );
}

#[tokio::test]
async fn p1_1_remote_synced_episodic_ops_and_snapshot_trigger_dream_cursor_on_home() {
    use goat2_contracts::{
        MemoryHlc, MemoryOpKind, MemorySnapshotFile, MemorySyncOp, MemoryVersionVector,
    };

    let make_op = |id: &str, ms: u64, body: &str| MemorySyncOp {
        op_id: id.into(),
        origin: "laptop-peer".into(),
        seq: 1,
        hlc: MemoryHlc { ms, c: 0 },
        kind: MemoryOpKind::AppendEpisodic,
        path: "episodic/2026-12-26/laptop-peer.md".into(),
        content_sha256: None,
        base_hlc: None,
        base_origin: None,
        body: Some(body.into()),
        forget_target: None,
    };

    let (_h_dir, home) = open_svc("home-mac", true);
    let op = make_op(
        "op-remote-1",
        1_798_279_200_000,
        "## 10:00 UTC · thread:t-remote\n<!-- e:01JREMOTE0000000000000001 src:user observed:2026-12-26 scope:shared -->\n- Always verify remote sync triggers dreaming.\n",
    );
    home.apply_remote_ops(vec![op.clone()]).await.unwrap();
    assert_eq!(
        home.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .completed_sessions_since_dream,
        1
    );
    home.apply_remote_ops(vec![op]).await.unwrap();
    assert_eq!(
        home.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .completed_sessions_since_dream,
        1
    );

    let mut vec = MemoryVersionVector::default();
    vec.advance("peer-snap", 1);
    home.apply_snapshot(
        vec![MemorySnapshotFile {
            path: "episodic/2026-12-25/peer-snap.md".into(),
            hlc: MemoryHlc { ms: 1_798_192_800_000, c: 0 },
            origin: "peer-snap".into(),
            revision: String::new(),
            content: "# Episodic Log — 2026-12-25 (device: peer-snap)\n\n## 08:00 UTC · thread:t-snap\n<!-- e:01JSNAP00000000000000001 src:user observed:2026-12-25 scope:shared -->\n- Snapshot episodic entry from peer.\n".into(),
        }],
        Vec::new(),
        vec,
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        home.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .completed_sessions_since_dream,
        2
    );

    let (_f_dir, follower) = open_svc("laptop-2", true);
    follower
        .dream_engine()
        .set_leader_oracle(Arc::new(FollowerOracle));
    let op2 = make_op(
        "op-remote-2",
        1_798_279_500_000,
        "## 10:05 UTC · thread:t-remote2\n<!-- e:01JREMOTE0000000000000002 src:user observed:2026-12-26 scope:shared -->\n- Follower should not trigger dreaming.\n",
    );
    follower.apply_remote_ops(vec![op2]).await.unwrap();
    assert_eq!(
        follower
            .dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .completed_sessions_since_dream,
        0
    );
}
