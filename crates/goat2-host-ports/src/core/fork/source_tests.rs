use super::source::{
    ForkStrategy, choose_strategy, native_fork_fallback, read_source_lines, resolve_source_point,
};
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{
    Checkpoint, EngineDriver, EngineRef, EngineTurnRef, Fold, FollowUpMode, LogEvent, LogLine,
    NativeRefStrength, ProviderCapabilities, RunAccepted, RunFinished, RunId, RunOutcome,
    RunStarted, ThreadCard, ThreadChanged, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_engine_api::EngineError;

#[test]
fn fork_read_source_lines_pages_real_store_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("fork-paging");
    let card = card();
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: card.title,
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    for index in 0..260 {
        store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some(format!("title {index}")),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }
    let lines = read_source_lines(&store, &id).unwrap();
    assert_eq!(lines.len(), 261);
    assert_eq!(
        lines.iter().map(|line| line.seq).collect::<Vec<_>>(),
        (1..=261).collect::<Vec<_>>()
    );
    assert!(
        matches!(&lines[260].event, LogEvent::ThreadChanged(change) if change.title.as_deref() == Some("title 259"))
    );
    assert!(read_source_lines(&store, &ThreadId::new("missing")).is_err());
}

#[test]
fn fork_reused_session_resolves_effective_ref_from_real_store() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::new("reused-session");
    let template = card();
    store
        .create(
            &id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: template.title.clone(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: template.engine.clone(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let original = engine_ref("original");
    store
        .append(
            &id,
            vec![
                started(0, "one", Some(original.clone())).event,
                accepted(0, "one").event,
                finished(0, "one", RunOutcome::Completed).event,
                started(0, "two", None).event,
                accepted(0, "two").event,
                finished(0, "two", RunOutcome::Completed).event,
            ],
        )
        .unwrap();
    let stored_card = store.card(&id).unwrap();
    let lines = read_source_lines(&store, &id).unwrap();
    let first = resolve_source_point(&stored_card, &lines, Some(&RunId::new("one"))).unwrap();
    let second = resolve_source_point(&stored_card, &lines, None).unwrap();
    assert_eq!(first.forked_from.epoch, Some(stored_card.epoch.clone()));
    assert_eq!(second.forked_from.epoch, Some(stored_card.epoch.clone()));
    assert_eq!(second.forked_from.run_id, Some(RunId::new("two")));
    assert_eq!(first.engine_ref, Some(original.clone()));
    assert_eq!(second.engine_ref, Some(original));
    assert!(!first.native_head);
    assert!(second.native_head);
}

#[test]
fn fork_unsupported_falls_back_only_with_portable_capabilities() {
    let error = EngineError::Unsupported("fork".into());
    assert_eq!(
        native_fork_fallback(error.clone(), &caps()).unwrap(),
        ForkStrategy::Portable
    );
    for missing in 0..3 {
        let mut caps = caps();
        match missing {
            0 => caps.context.accepts_synthetic_user_context = false,
            1 => caps.context.can_consume_handoff_summaries = false,
            _ => caps.context.supports_full_thread_handoff = false,
        }
        assert_eq!(
            *native_fork_fallback(error.clone(), &caps).unwrap_err(),
            error
        );
    }
}

#[test]
fn fork_transport_and_other_errors_propagate_without_fallback() {
    for error in [
        EngineError::Transport("uncertain".into()),
        EngineError::Unavailable("offline".into()),
        EngineError::StartFailed("failed".into()),
    ] {
        assert_eq!(
            *native_fork_fallback(error.clone(), &caps()).unwrap_err(),
            error
        );
    }
}

fn card() -> ThreadCard {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.kind = ThreadKind::User;
    card.engine_ref = Some(engine_ref("thread"));
    card
}

fn caps() -> ProviderCapabilities {
    let mut caps: ProviderCapabilities = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .unwrap();
    caps.identity.native_thread_ids = NativeRefStrength::Strong;
    caps.identity.native_turn_ids = NativeRefStrength::Strong;
    caps.threads.can_fork_thread = true;
    caps.threads.can_fork_from_turn = true;
    caps.threads.can_fork_while_source_running = Some(true);
    caps.threads.can_fork_from_subagent_thread = true;
    caps.threads.fork_honors_target_cwd = Some(true);
    caps.context.accepts_synthetic_user_context = true;
    caps.context.can_consume_handoff_summaries = true;
    caps.context.supports_full_thread_handoff = true;
    caps
}

fn engine_ref(id: &str) -> EngineRef {
    EngineRef {
        driver: EngineDriver::Codex,
        id: id.into(),
    }
}

fn line(seq: u64, event: LogEvent) -> LogLine {
    LogLine::new(seq, "2026-11-29T00:00:00Z", event)
}

fn started(seq: u64, id: &str, source: Option<EngineRef>) -> LogLine {
    line(
        seq,
        LogEvent::RunStarted(RunStarted {
            run_id: RunId::new(id),
            input_ids: vec![],
            generation: 1,
            engine_ref: source,
        }),
    )
}

fn accepted(seq: u64, id: &str) -> LogLine {
    line(
        seq,
        LogEvent::RunAccepted(RunAccepted {
            run_id: RunId::new(id),
            engine_turn_ref: Some(EngineTurnRef {
                driver: EngineDriver::Codex,
                id: "turn".into(),
            }),
            actual_execution: None,
        }),
    )
}

fn finished(seq: u64, id: &str, outcome: RunOutcome) -> LogLine {
    line(
        seq,
        LogEvent::RunFinished(RunFinished {
            run_id: RunId::new(id),
            outcome,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }),
    )
}

fn checkpoint(seq: u64, card: &ThreadCard) -> LogLine {
    line(
        seq,
        LogEvent::Checkpoint(Box::new(Checkpoint {
            card: card.clone(),
            fold: Fold::default(),
        })),
    )
}

fn completed(card: &ThreadCard) -> Vec<LogLine> {
    vec![
        started(1, "one", card.engine_ref.clone()),
        accepted(2, "one"),
        finished(3, "one", RunOutcome::Completed),
        checkpoint(4, card),
    ]
}

#[test]
fn fork_latest_stable_and_explicit_boundaries() {
    let card = card();
    let mut lines = completed(&card);
    lines.extend([
        started(5, "two", card.engine_ref.clone()),
        accepted(6, "two"),
        finished(7, "two", RunOutcome::Completed),
        checkpoint(8, &card),
        started(9, "three", card.engine_ref.clone()),
        finished(10, "three", RunOutcome::Completed),
    ]);
    let latest = resolve_source_point(&card, &lines, None).unwrap();
    assert_eq!(latest.forked_from.epoch, Some(card.epoch.clone()));
    assert_eq!(latest.forked_from.run_id, Some(RunId::new("two")));
    assert_eq!(latest.forked_from.seq, 8);
    assert!(!latest.native_head);
    let explicit = resolve_source_point(&card, &lines, Some(&RunId::new("one"))).unwrap();
    assert_eq!(explicit.forked_from.seq, 3);
    assert_eq!(explicit.engine_turn_ref.unwrap().id, "turn");
    assert_eq!(explicit.engine_ref, card.engine_ref);
    assert!(resolve_source_point(&card, &lines[8..], None).is_err());
}

#[test]
fn fork_missing_active_unknown_and_failed_outcomes() {
    let card = card();
    let mut lines = vec![started(1, "active", card.engine_ref.clone())];
    assert!(resolve_source_point(&card, &lines, Some(&RunId::new("missing"))).is_err());
    assert!(resolve_source_point(&card, &lines, Some(&RunId::new("active"))).is_err());
    lines.push(finished(2, "active", RunOutcome::KnownUnknown));
    assert!(resolve_source_point(&card, &lines, Some(&RunId::new("active"))).is_err());
    for outcome in [RunOutcome::Failed, RunOutcome::Interrupted] {
        lines[1] = finished(2, "active", outcome);
        let point = resolve_source_point(&card, &lines, Some(&RunId::new("active"))).unwrap();
        assert_eq!(
            choose_strategy(&card, &point, false, false, &caps()).unwrap(),
            ForkStrategy::Portable
        );
    }
}

#[test]
fn native_head_acp_style_requires_neither_turn_nor_turn_fork_capability() {
    let card = card();
    let mut lines = completed(&card);
    lines.remove(1);
    let point = resolve_source_point(&card, &lines, None).unwrap();
    assert!(point.native_head);
    let mut caps = caps();
    caps.threads.can_fork_from_turn = false;
    caps.identity.native_turn_ids = NativeRefStrength::Weak;
    assert_eq!(
        choose_strategy(&card, &point, false, false, &caps).unwrap(),
        ForkStrategy::Native
    );
    assert_eq!(
        choose_strategy(&card, &point, true, false, &caps).unwrap(),
        ForkStrategy::Portable
    );
}

#[test]
fn fork_native_policy_capability_matrix() {
    let mut card = card();
    let mut lines = completed(&card);
    lines.push(started(5, "later", card.engine_ref.clone()));
    let point = resolve_source_point(&card, &lines, None).unwrap();
    assert!(!point.native_head);
    let base = caps();
    assert_eq!(
        choose_strategy(&card, &point, false, false, &base).unwrap(),
        ForkStrategy::Native
    );
    let mut variants = Vec::new();
    let mut c = base.clone();
    c.threads.can_fork_thread = false;
    variants.push(c);
    let mut c = base.clone();
    c.threads.can_fork_from_turn = false;
    variants.push(c);
    let mut c = base.clone();
    c.identity.native_thread_ids = NativeRefStrength::Weak;
    variants.push(c);
    let mut c = base.clone();
    c.identity.native_turn_ids = NativeRefStrength::Weak;
    variants.push(c);
    for c in variants {
        assert_eq!(
            choose_strategy(&card, &point, false, false, &c).unwrap(),
            ForkStrategy::Portable
        );
    }
    let mut c = base.clone();
    c.threads.fork_honors_target_cwd = None;
    assert_eq!(
        choose_strategy(&card, &point, false, true, &c).unwrap(),
        ForkStrategy::Portable
    );
    let mut c = base.clone();
    c.threads.can_fork_while_source_running = Some(false);
    assert_eq!(
        choose_strategy(&card, &point, true, false, &c).unwrap(),
        ForkStrategy::Portable
    );
    card.kind = ThreadKind::Worker;
    let mut c = base.clone();
    c.threads.can_fork_from_subagent_thread = false;
    assert_eq!(
        choose_strategy(&card, &point, false, false, &c).unwrap(),
        ForkStrategy::Native
    );
    let mut missing = point.clone();
    missing.engine_ref = None;
    assert_eq!(
        choose_strategy(&card, &missing, false, false, &base).unwrap(),
        ForkStrategy::Portable
    );
    let mut missing = point.clone();
    missing.engine_turn_ref = None;
    assert_eq!(
        choose_strategy(&card, &missing, true, false, &base).unwrap(),
        ForkStrategy::Portable
    );
    let mut other = point.clone();
    other.engine_ref.as_mut().unwrap().driver = EngineDriver::Pi;
    assert_eq!(
        choose_strategy(&card, &other, false, false, &base).unwrap(),
        ForkStrategy::Portable
    );
}

#[test]
fn fork_portable_requires_all_three_capabilities() {
    let card = card();
    let point = resolve_source_point(&card, &completed(&card), None).unwrap();
    for missing in 0..3 {
        let mut c = caps();
        c.threads.can_fork_thread = false;
        match missing {
            0 => c.context.accepts_synthetic_user_context = false,
            1 => c.context.can_consume_handoff_summaries = false,
            _ => c.context.supports_full_thread_handoff = false,
        }
        assert!(choose_strategy(&card, &point, false, false, &c).is_err());
    }
}
