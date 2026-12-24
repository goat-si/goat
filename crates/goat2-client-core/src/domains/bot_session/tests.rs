//! Cold-start roster (`IMG_3526`), chat tabs, routines, and approvals unit tests for `MIG-08`.
//!
//! Closed-schema `goat2_contracts::ClientFrame` conformance tests live in `tests_frames.rs`.

use serde_json::json;

use super::*;

fn sample_host(env_id: &str, label: &str, is_online: bool) -> HostRosterConnectionState {
    HostRosterConnectionState {
        environment_id: env_id.to_owned(),
        machine_label: label.to_owned(),
        is_online,
        auth_expired: false,
        can_operate: true,
        can_manage_routines: true,
        is_remote_hub: false,
        pool_owner_node_id: None,
    }
}

fn sample_cached_bot(env_id: &str, bot_id: &str, name: &str, is_main: bool) -> CachedHotShellBot {
    CachedHotShellBot {
        bot_id: bot_id.to_owned(),
        environment_id: env_id.to_owned(),
        name: name.to_owned(),
        purpose: "Assistant".to_owned(),
        is_main,
        session_thread_id: format!("thr-{bot_id}"),
        face: BotFaceSummary::default(),
        last_activity_at_ms: None,
    }
}

#[test]
fn img_3526_early_card_changed_never_wipes_cached_bots_or_clears_syncing() {
    let mut store = BotSessionStore::new();
    let now = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Studio", true));
    store
        .hydrate_hot_shell_bots(
            ALL_ENVIRONMENTS_SCOPE,
            vec![sample_cached_bot("env-a", "bot-main", "GOAT", true)],
            now,
        )
        .expect("hydrate");

    let before = store.project_roster(ALL_ENVIRONMENTS_SCOPE, now);
    assert!(before.is_bots_syncing);
    assert_eq!(before.entries.len(), 1);
    assert!(before.entries[0].from_cache);
    assert_eq!(before.cached_fallback_environments, vec!["env-a"]);

    // Early card_changed arrives BEFORE bot_changed and BEFORE cards_caught_up (IMG_3526 trigger).
    let card_frame = json!({
        "type": "card_changed",
        "subId": "sub-1",
        "card": {
            "threadId": "thr-bot-main",
            "botId": "bot-main",
            "isRunning": true,
            "latestAnswerExcerpt": "Checking status..."
        }
    })
    .to_string();
    let outcome = store
        .ingest_host_frame_json("env-a", &card_frame, now + 100)
        .expect("ingest card_changed");
    assert!(outcome.handled);
    assert!(!outcome.bots_snapshot_ready);
    assert!(outcome.is_bots_syncing);

    let after_card = store.project_roster(ALL_ENVIRONMENTS_SCOPE, now + 100);
    assert!(after_card.is_bots_syncing);
    assert_eq!(
        after_card.entries.len(),
        1,
        "IMG_3526: early card_changed must NEVER wipe cached hot-shell bots"
    );
    assert_eq!(after_card.entries[0].bot_id, "bot-main");
    assert!(after_card.entries[0].from_cache);
}

#[test]
fn scope_isolation_between_all_and_explicit_environment_id() {
    let mut store = BotSessionStore::new();
    let now = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Mac Studio", false));
    store.set_host_connection_state(sample_host("env-b", "Mac Mini", false));

    store
        .hydrate_hot_shell_bots(
            ALL_ENVIRONMENTS_SCOPE,
            vec![
                sample_cached_bot("env-a", "bot-a", "Alpha", true),
                sample_cached_bot("env-b", "bot-b", "Beta", true),
            ],
            now,
        )
        .expect("hydrate __all__");
    store
        .hydrate_hot_shell_bots(
            "env-a",
            vec![sample_cached_bot(
                "env-a",
                "bot-a-scoped",
                "Alpha Scoped",
                true,
            )],
            now,
        )
        .expect("hydrate env-a");

    let all_snap = store.project_roster(ALL_ENVIRONMENTS_SCOPE, now);
    assert!(!all_snap.is_bots_syncing);
    assert_eq!(all_snap.entries.len(), 2);
    assert!(all_snap.entries.iter().any(|e| e.bot_id == "bot-a"));
    assert!(all_snap.entries.iter().any(|e| e.bot_id == "bot-b"));

    let env_a_snap = store.project_roster("env-a", now);
    assert_eq!(env_a_snap.scope_key, "env-a");
    assert_eq!(env_a_snap.entries.len(), 1);
    assert_eq!(env_a_snap.entries[0].bot_id, "bot-a-scoped");
    assert_eq!(env_a_snap.entries[0].environment_id, "env-a");

    // Scope env-b falls back strictly to env-b entries from __all__, NEVER env-a.
    let env_b_snap = store.project_roster("env-b", now);
    assert_eq!(env_b_snap.entries.len(), 1);
    assert_eq!(env_b_snap.entries[0].bot_id, "bot-b");
    assert_eq!(env_b_snap.entries[0].environment_id, "env-b");
}

#[test]
fn bot_changed_supports_bot_id_and_id_fallback_and_cards_caught_up_seals_snapshot() {
    let mut store = BotSessionStore::new();
    let now = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Studio", true));
    store
        .hydrate_hot_shell_bots(
            ALL_ENVIRONMENTS_SCOPE,
            vec![sample_cached_bot("env-a", "stale-cached", "Old Bot", true)],
            now,
        )
        .expect("hydrate");

    // Incremental bot_changed using legacy `id` fallback instead of `botId`.
    let legacy_bot_frame = json!({
        "type": "bot_changed",
        "subId": "sub-1",
        "bot": {
            "id": "bot-fallback-id",
            "name": "Fallback Bot",
            "role": "main",
            "purpose": "Ops",
            "sessionThreadId": "thr-fb",
            "face": {
                "shape": "circle",
                "color": "#3B82F6",
                "imageUrl": "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
                "imageCrop": "circle"
            }
        }
    })
    .to_string();
    let o1 = store
        .ingest_host_frame_json("env-a", &legacy_bot_frame, now + 10)
        .expect("bot_changed");
    assert!(o1.handled);
    assert!(!o1.bots_snapshot_ready);
    assert_eq!(o1.live_bot_count, 1);
    assert!(o1.is_bots_syncing);

    let mid = store.project_roster("env-a", now + 10);
    assert!(mid.is_bots_syncing);
    assert_eq!(mid.entries.len(), 1);
    assert_eq!(mid.entries[0].bot_id, "bot-fallback-id");
    assert!(!mid.entries[0].from_cache);

    // cards_caught_up seals the authoritative snapshot and flips is_bots_syncing -> false.
    let caught_up = json!({ "type": "cards_caught_up", "subId": "sub-1" }).to_string();
    let o2 = store
        .ingest_host_frame_json("env-a", &caught_up, now + 20)
        .expect("cards_caught_up");
    assert!(o2.bots_snapshot_ready);
    assert!(!o2.is_bots_syncing);
    assert!(!store.is_bots_syncing("env-a"));
    assert!(!store.is_bots_syncing(ALL_ENVIRONMENTS_SCOPE));

    // cards_reset re-arms syncing while keeping cached hot-shell fallback intact until new frames arrive.
    let reset = json!({ "type": "cards_reset", "subId": "sub-2" }).to_string();
    let o3 = store
        .ingest_host_frame_json("env-a", &reset, now + 30)
        .expect("cards_reset");
    assert!(!o3.bots_snapshot_ready);
    assert!(o3.is_bots_syncing);
    let during_reset = store.project_roster("env-a", now + 30);
    assert_eq!(during_reset.entries.len(), 1);
    assert_eq!(during_reset.entries[0].bot_id, "bot-fallback-id");
    assert!(during_reset.entries[0].from_cache);

    // Stale sub-1 cards_caught_up after sub-2 cards_reset is ignored; sub-2 seals authoritative empty.
    let stale_caught_up = store
        .ingest_host_frame_json("env-a", &caught_up, now + 35)
        .expect("stale sub-1 ignored");
    assert!(!stale_caught_up.handled);
    assert!(!stale_caught_up.bots_snapshot_ready);

    let caught_up_sub2 = json!({ "type": "cards_caught_up", "subId": "sub-2" }).to_string();
    let o4 = store
        .ingest_host_frame_json("env-a", &caught_up_sub2, now + 40)
        .expect("authoritative empty caught_up");
    assert!(o4.bots_snapshot_ready);
    assert!(!o4.is_bots_syncing);
    let after_empty = store.project_roster("env-a", now + 40);
    assert!(after_empty.entries.is_empty());
}

#[test]
fn chat_tabs_active_thread_resolution_and_reopen_ordering() {
    let mut store = BotSessionStore::new();
    let now = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Studio", true));

    let bot_frame = json!({
        "type": "bot_changed",
        "bot": {
            "botId": "goat",
            "name": "GOAT",
            "role": "main",
            "sessionThreadId": "thr-session",
            "chatTabs": [
                { "tabId": "t2", "threadId": "thr-tab-2", "title": "Research" },
                { "tabId": "t3", "threadId": "thr-closed-old", "title": "Old", "closedAt": "2026-12-20T01:00:00Z" },
                { "tabId": "t4", "threadId": "thr-closed-new", "title": "Recent", "closedAt": "2026-12-20T05:30:00+02:00" }
            ]
        }
    })
    .to_string();
    store
        .ingest_host_frame_json("env-a", &bot_frame, now)
        .expect("bot_changed");

    let tabs = store
        .select_chat_tab("env-a", "goat", "thr-tab-2")
        .expect("select open tab");
    assert_eq!(tabs.session_thread_id, "thr-session");
    assert_eq!(tabs.active_thread_id, "thr-tab-2");
    assert_eq!(tabs.open_tabs.len(), 2);
    assert!(tabs.open_tabs[0].is_session);
    assert!(tabs.can_reopen_closed);
    assert_eq!(tabs.closed_tab_count, 2);
    // 05:30+02:00 == 03:30Z > 01:00Z
    assert_eq!(
        tabs.most_recent_closed_thread_id.as_deref(),
        Some("thr-closed-new")
    );

    // Selecting a closed tab falls back cleanly to session_thread_id.
    let fallback = store
        .select_chat_tab("env-a", "goat", "thr-closed-old")
        .expect("fallback to session");
    assert_eq!(fallback.active_thread_id, "thr-session");
}

#[test]
fn routines_and_approvals_project_into_bot_session() {
    let mut store = BotSessionStore::new();
    let now = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Studio", true));

    let bot_frame = json!({
        "type": "bot_changed",
        "bot": {
            "botId": "goat",
            "name": "GOAT",
            "role": "main",
            "sessionThreadId": "thr-main",
            "chatTabs": []
        }
    })
    .to_string();
    store
        .ingest_host_frame_json("env-a", &bot_frame, now)
        .expect("bot_changed");

    let routines_json = json!({
        "tasks": [
            {
                "scheduledTaskId": "st-1",
                "title": "Morning check-in",
                "prompt": "Summarize overnight PRs",
                "enabled": true,
                "projectId": "proj-1",
                "boundThreadId": "thr-main",
                "routineMode": "work",
                "schedule": { "type": "fixed_time", "timeOfDay": "09:00", "weekdays": [1, 2, 3, 4, 5] },
                "notificationPolicy": "important_updates",
                "lastRunStatus": "succeeded",
                "runCount": 12,
                "recentRuns": [
                    {
                        "firingId": "f-1",
                        "status": "succeeded",
                        "dispatchStatus": "dispatched",
                        "origin": "schedule",
                        "requestedAt": "2026-12-20T09:00:00Z",
                        "replyText": "All green."
                    }
                ]
            },
            {
                "scheduledTaskId": "st-other",
                "title": "Unrelated bot",
                "prompt": "Ping",
                "enabled": true,
                "projectId": "proj-1",
                "boundThreadId": "thr-other-bot",
                "schedule": { "type": "interval", "everyMs": 300000 }
            }
        ]
    })
    .to_string();
    let parsed_routines = store
        .ingest_routines_json("env-a", &routines_json)
        .expect("ingest routines");
    assert_eq!(parsed_routines.len(), 2);

    let page_json = json!({
        "lines": [
            {
                "seq": 1,
                "type": "checkpoint",
                "fold": {
                    "openRequests": [
                        {
                            "requestId": "req-cp-1",
                            "kind": "approval",
                            "title": "Run tests",
                            "approval": {
                                "kind": "command",
                                "command": "cargo test",
                                "reason": "Verify build"
                            }
                        },
                        {
                            "requestId": "req-q-ignore",
                            "kind": "question",
                            "title": "Pick one"
                        }
                    ]
                }
            },
            {
                "seq": 2,
                "type": "request.opened",
                "requestId": "req-edit-2",
                "kind": "approval",
                "approval": {
                    "kind": "file_change",
                    "detail": "Cargo.toml",
                    "fullAccessOverride": "safety_check"
                }
            },
            {
                "seq": 3,
                "type": "request.resolved",
                "requestId": "req-cp-1",
                "outcome": "accept"
            }
        ]
    })
    .to_string();
    let approvals = store
        .ingest_thread_page_json("env-a", "thr-main", &page_json, true)
        .expect("ingest page");
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].request_id, "req-edit-2");
    assert_eq!(approvals[0].request_kind, ApprovalRequestKind::FileChange);
    assert_eq!(approvals[0].kind_title, "Change files");
    assert_eq!(
        approvals[0].full_access_override,
        Some(FullAccessOverride::SafetyCheck)
    );
    assert_eq!(approvals[0].options.len(), 3);
    assert!(approvals[0].options[0].is_primary);

    let session = store
        .project_bot_session("env-a", "goat")
        .expect("project session");
    assert_eq!(session.schema_version, BOT_SESSION_SCHEMA_VERSION);
    assert_eq!(session.routines.len(), 1);
    assert_eq!(session.routines[0].scheduled_task_id, "st-1");
    assert_eq!(session.routines[0].schedule_label, "Weekdays at 09:00");
    assert_eq!(session.routines[0].last_run_status, "completed");
    assert!(session.routines[0].is_work_trigger);
    assert_eq!(session.routines[0].recent_runs[0].status, "completed");
    assert_eq!(
        session.routines[0].recent_runs[0].tone,
        RoutineRunTone::Success
    );
    assert_eq!(session.pending_approval_count, 1);
}

#[test]
fn multi_host_syncing_ttl_expiration_and_live_approval_events() {
    let mut store = BotSessionStore::new();
    let t0 = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Studio", true));
    store.set_host_connection_state(sample_host("env-b", "Mini", true));
    store
        .hydrate_hot_shell_bots(
            ALL_ENVIRONMENTS_SCOPE,
            vec![
                sample_cached_bot("env-a", "bot-a", "Alpha", true),
                sample_cached_bot("env-b", "bot-b", "Beta", true),
            ],
            t0,
        )
        .expect("hydrate");

    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "bot_changed",
                "bot": { "botId": "bot-a", "name": "Alpha Live", "role": "main", "sessionThreadId": "thr-a" }
            })
            .to_string(),
            t0 + 10,
        )
        .expect("bot_changed");
    store
        .ingest_host_frame_json("env-a", r#"{"type":"cards_caught_up"}"#, t0 + 20)
        .expect("caught_up a");

    assert!(!store.is_bots_syncing("env-a"));
    assert!(store.is_bots_syncing("env-b"));
    assert!(store.is_bots_syncing(ALL_ENVIRONMENTS_SCOPE));

    // Live bot_chat_tab response switches active tab and updates profile.
    let tabs_after_open = store
        .apply_bot_chat_tab_response_json(
            "env-a",
            &json!({
                "botId": "bot-a",
                "threadId": "thr-a-2",
                "bot": {
                    "botId": "bot-a",
                    "name": "Alpha Live",
                    "role": "main",
                    "sessionThreadId": "thr-a",
                    "chatTabs": [
                        { "tabId": "tab-2", "threadId": "thr-a-2", "title": "Deep Dive" }
                    ]
                }
            })
            .to_string(),
            t0 + 30,
        )
        .expect("apply tab response");
    assert_eq!(tabs_after_open.active_thread_id, "thr-a-2");
    assert_eq!(tabs_after_open.open_tabs.len(), 2);

    // Live incremental request.opened / request.resolved frames update approvals without full page reload.
    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "request.opened",
                "threadId": "thr-a-2",
                "requestId": "req-live-1",
                "kind": "approval",
                "approval": { "kind": "command", "command": "rm -rf build" }
            })
            .to_string(),
            t0 + 40,
        )
        .expect("request.opened");
    assert_eq!(store.project_approvals("env-a", "thr-a-2").len(), 1);
    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "request.resolved",
                "threadId": "thr-a-2",
                "requestId": "req-live-1",
                "outcome": "decline"
            })
            .to_string(),
            t0 + 50,
        )
        .expect("request.resolved");
    assert!(store.project_approvals("env-a", "thr-a-2").is_empty());

    // After 7-day TTL expires, offline env-b cached bots are dropped rather than serving stale cache.
    store.set_host_connection_state(sample_host("env-b", "Mini", false));
    assert!(!store.is_bots_syncing(ALL_ENVIRONMENTS_SCOPE));
    let expired = store.project_roster("env-b", t0 + BOT_ROSTER_CACHE_TTL_MS + 1);
    assert!(expired.entries.is_empty());
}

#[test]
fn p1_unscoped_error_canonical_thread_card_and_thread_event_approvals() {
    let mut store = BotSessionStore::new();
    let t0 = 1_700_000_000_000i64;
    store.set_host_connection_state(sample_host("env-a", "Studio", true));
    store
        .hydrate_hot_shell_bots(
            ALL_ENVIRONMENTS_SCOPE,
            vec![sample_cached_bot("env-a", "goat", "GOAT", true)],
            t0,
        )
        .expect("hydrate");

    // Start cards subscription `sub-cards-1`.
    store
        .ingest_host_frame_json(
            "env-a",
            r#"{"type":"cards_reset","subId":"sub-cards-1"}"#,
            t0 + 1,
        )
        .expect("reset");

    // P1-2: Unrelated error frame (different subId or no subId) MUST NOT wipe cache or stop syncing.
    let unrelated = store
        .ingest_host_frame_json(
            "env-a",
            r#"{"type":"error","subId":"sub-other","message":"transient"}"#,
            t0 + 2,
        )
        .expect("unrelated error");
    assert!(!unrelated.handled);
    assert!(unrelated.is_bots_syncing);
    assert_eq!(store.project_roster("env-a", t0 + 2).entries.len(), 1);

    // Matching cards subscription error still preserves cached hot-shell fallback (no blank IMG_3526).
    let cards_err = store
        .ingest_host_frame_json(
            "env-a",
            r#"{"type":"error","subId":"sub-cards-1","message":"cards err"}"#,
            t0 + 3,
        )
        .expect("matching error");
    assert!(cards_err.handled);
    let after_err = store.project_roster("env-a", t0 + 3);
    assert!(!after_err.is_bots_syncing);
    assert_eq!(after_err.entries.len(), 1);
    assert!(after_err.entries[0].from_cache);

    // P1-3: Canonical goat2_contracts::ThreadCard fields (status=needs_you, needsYou, activeRunId,
    // activeRunStartedAt RFC3339, usage_limit excluded from owned_asks, relayed machine ignored).
    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "bot_changed",
                "subId": "sub-cards-1",
                "bot": { "botId": "goat", "name": "GOAT", "role": "main", "sessionThreadId": "thr-goat" }
            })
            .to_string(),
            t0 + 4,
        )
        .expect("bot_changed");
    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "cards_changed",
                "subId": "sub-cards-1",
                "cards": [
                    {
                        "id": "thr-goat",
                        "botId": "goat",
                        "status": "running",
                        "activeRunId": "run-1",
                        "activeRunStartedAt": "2026-12-20T10:00:00Z"
                    },
                    {
                        "id": "thr-child-ask",
                        "botId": "goat",
                        "status": "needs_you",
                        "needsYou": { "kind": "approval", "summary": "Approve deploy" }
                    },
                    {
                        "id": "thr-child-limit",
                        "botId": "goat",
                        "status": "needs_you",
                        "needsYou": { "kind": "usage_limit", "summary": "Quota" }
                    },
                    {
                        "id": "thr-remote-relayed",
                        "botId": "goat",
                        "status": "needs_you",
                        "needsYou": { "kind": "approval", "summary": "Remote" },
                        "machine": { "nodeId": "remote-node", "name": "Remote" }
                    }
                ]
            })
            .to_string(),
            t0 + 5,
        )
        .expect("cards_changed");

    // Matching cards_caught_up recovers cleanly from prior error!
    let recovered = store
        .ingest_host_frame_json(
            "env-a",
            r#"{"type":"cards_caught_up","subId":"sub-cards-1"}"#,
            t0 + 6,
        )
        .expect("cards_caught_up");
    assert!(recovered.bots_snapshot_ready);
    assert!(!recovered.is_bots_syncing);
    let roster = store.project_roster("env-a", t0 + 6);
    assert_eq!(roster.entries.len(), 1);
    assert_eq!(roster.entries[0].owned_asks, 1);
    assert!(roster.entries[0].waiting);
    assert!(roster.entries[0].started_at_ms.is_some());

    // P1-4: Canonical thread_event_batch / thread_event / thread_reset with RequestOpened.{summary,item}
    // and exclusion of secret/handoff/resend/signin.
    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "thread_event_batch",
                "subId": "sub-thr-1",
                "threadId": "thr-goat",
                "lines": [
                    {
                        "seq": 1,
                        "type": "request.opened",
                        "requestId": "req-secret",
                        "kind": "secret",
                        "summary": "Enter API key"
                    },
                    {
                        "seq": 2,
                        "type": "request.opened",
                        "requestId": "req-handoff",
                        "kind": "handoff",
                        "summary": "Complete login"
                    },
                    {
                        "seq": 3,
                        "type": "request.opened",
                        "requestId": "req-resend",
                        "kind": "resend",
                        "summary": "Retry unknown run"
                    },
                    {
                        "seq": 4,
                        "type": "request.opened",
                        "requestId": "req-real",
                        "kind": "approval",
                        "summary": "Approve shell command",
                        "computerUseApp": "Terminal",
                        "item": { "kind": "command", "command": "cargo fmt --check" }
                    }
                ]
            })
            .to_string(),
            t0 + 7,
        )
        .expect("thread_event_batch");
    let approvals = store.project_approvals("env-a", "thr-goat");
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].request_id, "req-real");
    assert_eq!(approvals[0].thread_title, "Approve shell command");
    assert_eq!(approvals[0].detail.as_deref(), Some("cargo fmt --check"));
    assert_eq!(approvals[0].app_name.as_deref(), Some("Terminal"));

    // thread_event resolves the approval; thread_reset clears thread approvals.
    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "thread_event",
                "subId": "sub-thr-1",
                "threadId": "thr-goat",
                "line": { "seq": 5, "type": "request.resolved", "requestId": "req-real", "outcome": "accept" }
            })
            .to_string(),
            t0 + 8,
        )
        .expect("thread_event resolve");
    assert!(store.project_approvals("env-a", "thr-goat").is_empty());

    store
        .ingest_host_frame_json(
            "env-a",
            &json!({
                "type": "thread_event",
                "subId": "sub-thr-1",
                "threadId": "thr-goat",
                "line": { "seq": 6, "type": "request.opened", "requestId": "req-reset-me", "kind": "approval", "summary": "Test" }
            })
            .to_string(),
            t0 + 9,
        )
        .expect("reopen");
    assert_eq!(store.project_approvals("env-a", "thr-goat").len(), 1);
    store
        .ingest_host_frame_json(
            "env-a",
            r#"{"type":"thread_reset","subId":"sub-thr-1","threadId":"thr-goat","reason":"compacted","epoch":"ep-2"}"#,
            t0 + 10,
        )
        .expect("thread_reset");
    assert!(store.project_approvals("env-a", "thr-goat").is_empty());
}
