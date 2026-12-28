use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    LogEvent, ModelSelection, ProactiveBriefingKind, ProviderInstanceId, RequestOpened,
    RuntimeMode, ThreadId,
};
use serde_json::json;

use super::engine::{now_ms, run_background_loop};
use super::store::ProactiveStore;
use super::unanswered::Deadlines;
use crate::api::CardUpdate;
use crate::core::commands::engine_config;
use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

const OPENED: i64 = 1_797_067_800_000;
const TWO_HOURS: i64 = 7_200_000;

fn fixture(opened: i64) -> (tempfile::TempDir, Host, ThreadId, ProactiveStore) {
    let dir = tempfile::tempdir().expect("scratch host");
    let (store, _) = LaneAStore::open(dir.path()).expect("thread store");
    let selection = ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "test".into(),
        options: None,
    };
    let created = serde_json::from_value(json!({
        "kind":"user", "title":"Test thread", "followUpMode":"steer",
        "engine":engine_config(&selection, RuntimeMode::FullAccess, dir.path().display().to_string())
    })).expect("thread");
    let at = chrono::DateTime::from_timestamp_millis(opened)
        .expect("timestamp")
        .to_rfc3339();
    let id = store
        .raw_store()
        .create_thread_at(None, created, &at)
        .expect("create")
        .id;
    let req: RequestOpened = serde_json::from_value(json!({
        "requestId":"request-one", "kind":"approval", "summary":"Private request"
    }))
    .expect("request");
    store
        .raw_store()
        .append_at(&id, vec![LogEvent::RequestOpened(req)], &at)
        .expect("append");
    let mut opts = HostOptions::new(
        dir.path().to_owned(),
        1,
        "t".into(),
        dir.path().display().to_string(),
    );
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).expect("recorder"),
    )
    .expect("host");
    host.settings_store()
        .update(|s| {
            s.proactive_bot.enabled = true;
            s.proactive_bot.morning_briefing_enabled = false;
            s.proactive_bot.sources.threads_enabled = true;
            s.proactive_bot.sources.github_enabled = false;
        })
        .expect("settings");
    let proactive = ProactiveStore::open(dir.path()).expect("proactive");
    (dir, host, id, proactive)
}

#[tokio::test]
async fn unanswered_startup_finds_overdue_request_without_card_traffic() {
    let (_dir, host, id, store) = fixture(now_ms() - TWO_HOURS - 5000);
    let mut rx = host.subscribe_card_updates();
    let observed = async {
        loop {
            if let CardUpdate::ProactiveChanged { status } = rx.recv().await.expect("update")
                && status.latest_briefing.is_some()
            {
                break;
            }
        }
    };
    tokio::select! {
        () = run_background_loop(host.clone()) => panic!("coordinator exited"),
        result = tokio::time::timeout(Duration::from_secs(2), observed) => {
            result.expect("overdue request must wake the private scheduler");
        }
    }
    let briefings = store.list_briefings(10).expect("briefings");
    assert_eq!(briefings.len(), 1);
    assert_eq!(briefings[0].kind, ProactiveBriefingKind::ContextualNudge);
    assert_eq!(
        briefings[0].items[0].thread_id.as_deref(),
        Some(id.as_str())
    );
    assert!(briefings[0].items[0].draft_id.is_none());
    assert!(store.list_drafts(10).expect("drafts").is_empty());
}

#[tokio::test]
async fn deadline_uses_fold_time_survives_restart_and_rechecks_snoozes() {
    let (dir, host, id, store) = fixture(OPENED);
    let due = OPENED + TWO_HOURS;
    let mut deadlines = Deadlines::default();
    deadlines.reset(&host, OPENED);
    assert_eq!(deadlines.tick(&host, &store, || OPENED).await, Some(due));
    assert_eq!(deadlines.tick(&host, &store, || due - 1).await, Some(due));
    assert!(store.list_briefings(10).expect("early").is_empty());
    assert_eq!(deadlines.tick(&host, &store, || due).await, None);
    let first = store.list_briefings(10).expect("first");
    assert_eq!(first.len(), 1);
    let key = &first[0].items[0].cause_key;
    assert!(!key.contains("request-one"));
    assert!(!first[0].items[0].summary.contains("Private request"));
    let later = due + TWO_HOURS;
    let reopened = ProactiveStore::open(dir.path()).expect("reopen");
    deadlines.reset(&host, later);
    assert_eq!(deadlines.tick(&host, &reopened, || later).await, None);
    assert_eq!(reopened.list_briefings(10).expect("dedup").len(), 1);
    assert!(reopened.snooze_cause(key, later + 5000).expect("snooze"));
    deadlines.reset(&host, later);
    assert_eq!(
        deadlines.tick(&host, &reopened, || later).await,
        Some(later + 5000)
    );
    resolve(&host, &id);
    assert_eq!(
        deadlines.tick(&host, &reopened, || later + 5000).await,
        None
    );
    assert_eq!(
        reopened
            .wake_expired_snoozes(later + 5000)
            .expect("generic sweep"),
        0
    );
    assert_eq!(reopened.list_briefings(10).expect("resolved").len(), 1);
}

/// Requests that were already old when proactive was first turned on stay quiet on every scan.
#[tokio::test]
async fn proactive_reminders_skip_requests_older_than_the_first_day() {
    for (age_h, reminds) in [(30, false), (3, true)] {
        let now = now_ms();
        let (_dir, host, _, store) = fixture(now - age_h * 3_600_000);
        let mut deadlines = super::unanswered::Deadlines::default();
        for scan in ["first", "after a settings change"] {
            deadlines.set_floor(now);
            deadlines.reset(&host, now);
            deadlines.tick(&host, &store, || now).await;
            let sent = store.list_briefings(10).unwrap().len();
            assert_eq!(sent == 1, reminds, "{age_h} h, {scan}");
        }
    }
}

fn resolve(host: &Host, id: &ThreadId) {
    let resolved = serde_json::from_value(json!({"requestId":"request-one","outcome":"cancel"}))
        .expect("resolution");
    host.store()
        .append(id, vec![LogEvent::RequestResolved(resolved)])
        .expect("resolve");
}

#[tokio::test]
async fn clock_crossing_after_resolution_drops_the_timer() {
    let (_dir, host, id, store) = fixture(OPENED);
    let mut deadlines = Deadlines::default();
    deadlines.reset(&host, OPENED);
    let due = OPENED + TWO_HOURS;
    assert_eq!(deadlines.tick(&host, &store, || OPENED).await, Some(due));
    resolve(&host, &id);
    assert_eq!(deadlines.tick(&host, &store, || due).await, None);
    assert!(store.list_briefings(10).expect("resolved").is_empty());
}

#[tokio::test]
async fn opted_out_muted_paused_and_quiet_requests_cannot_emit() {
    use goat2_contracts::{ProactiveLevel, QuietHoursSettings};
    let (_dir, host, _id, store) = fixture(OPENED);
    let mut deadlines = Deadlines::default();
    let due = OPENED + TWO_HOURS;
    let base = host.settings_store().get().proactive_bot;
    for mode in 0..8 {
        host.settings_store()
            .update(|s| {
                s.proactive_bot = base.clone();
                let cfg = &mut s.proactive_bot;
                match mode {
                    0 => cfg.enabled = false,
                    1 => cfg.sources.threads_enabled = false,
                    2 => cfg.proactivity_level = ProactiveLevel::BriefingsOnly,
                    3 => cfg.contextual_nudges_enabled = false,
                    4 => cfg.muted_projects = vec!["workspace".into()],
                    5 => cfg.paused = true,
                    6 => cfg.paused_until_ms = Some(due + 1),
                    _ => {
                        s.notifications.quiet_hours = Some(QuietHoursSettings {
                            enabled: true,
                            start: "00:00".into(),
                            end: "23:59".into(),
                            timezone: Some("UTC".into()),
                        })
                    }
                }
            })
            .expect("policy");
        deadlines.reset(&host, due);
        let next = deadlines.tick(&host, &store, || due).await;
        if mode == 7 {
            assert!(next.is_some_and(|t| t > due));
        } else {
            assert_eq!(next, None);
        }
        assert!(store.list_briefings(1).expect("quiet").is_empty());
    }
}

#[tokio::test]
async fn respects_previous_card_snooze_and_project_cooldown_after_title_change() {
    use super::store::DedupStatus;
    let (_dir, host, id, store) = fixture(OPENED);
    let mut deadlines = Deadlines::default();
    let due = OPENED + TWO_HOURS;
    let mut item = super::harvester::snapshot_recent_open_threads(
        &host,
        &host.settings_store().get().proactive_bot,
    )
    .into_iter()
    .find(|item| item.thread_id.as_deref() == Some(id.as_str()))
    .expect("needs you");
    item.cause_key = format!("thread_needs_you:{id}:oldcard");
    store
        .record_candidate(&item, id.as_str(), "oldcard", DedupStatus::Surfaced, OPENED)
        .expect("previous");
    store
        .snooze_cause(&item.cause_key, due + 1000)
        .expect("snooze");
    let change = serde_json::from_value(json!({"title":"Updated title"})).expect("rename");
    host.store()
        .append(&id, vec![LogEvent::ThreadChanged(change)])
        .expect("rename");
    deadlines.reset(&host, due);
    assert_eq!(
        deadlines.tick(&host, &store, || due).await,
        Some(due + 1000)
    );
    store
        .note_source_nudged("workspace", due)
        .expect("cooldown");
    let cooled = due + 30 * 60_000;
    assert_eq!(
        deadlines.tick(&host, &store, || due + 1000).await,
        Some(cooled)
    );
    assert!(store.list_briefings(10).expect("early").is_empty());
    assert_eq!(deadlines.tick(&host, &store, || cooled).await, None);
    assert_eq!(store.list_briefings(10).expect("late").len(), 1);
}

#[tokio::test]
async fn no_deadline_for_worker_archived_missing_time_stale_run_or_usage_limit() {
    use super::unanswered::{eligible, opened_ms};
    use goat2_contracts::{RequestKind, RunId, ThreadKind};
    let (_dir, host, id, _store) = fixture(OPENED);
    let (mut card, fold) = host.store().card_and_fold(&id).expect("fold");
    let mut req = fold.open_requests[0].clone();
    let due = OPENED + TWO_HOURS;
    assert!(eligible(&card));
    assert_eq!(opened_ms(&card, &req, due), Some(OPENED));
    req.expires_at = req.opened_at.clone();
    assert!(opened_ms(&card, &req, due).is_none());
    req.expires_at = None;
    req.run_id = Some(RunId::new("past-run"));
    assert!(opened_ms(&card, &req, due).is_none());
    req.run_id = None;
    req.kind = RequestKind::UsageLimit;
    assert!(opened_ms(&card, &req, due).is_none());
    req.kind = RequestKind::Question;
    req.opened_at = None;
    assert!(opened_ms(&card, &req, due).is_none());
    card.kind = ThreadKind::Worker;
    assert!(!eligible(&card));
    card.kind = ThreadKind::User;
    card.archived_at = Some("2026-12-13T00:00:00Z".into());
    assert!(!eligible(&card));
}

#[tokio::test]
async fn already_escalated_item_never_gets_another_reminder() {
    let (dir, host, id, store) = fixture(OPENED);
    let due = OPENED + TWO_HOURS;
    let req = host
        .store()
        .fold(&id)
        .expect("fold")
        .open_requests
        .remove(0);
    let key = crate::bot::decisions::item_id(&id, &req);
    let routes = json!({ (key.clone()): {
        "parent":"parent", "wake":null, "escalation":{
            "by":"GOAT watchdog","at":"2026-12-12T09:31:00Z","reason":"earlier escalation"
        }
    }});
    std::fs::write(dir.path().join("decision-routes.json"), routes.to_string()).expect("routes");
    assert!(
        crate::bot::routing::route(&host, &key)
            .expect("route")
            .escalation
            .is_some()
    );
    let mut deadlines = Deadlines::default();
    deadlines.reset(&host, due);
    assert_eq!(deadlines.tick(&host, &store, || due).await, None);
    assert!(
        store
            .list_briefings(10)
            .expect("already escalated")
            .is_empty()
    );
}

#[tokio::test]
async fn resolved_during_pool_claim_is_revalidated_before_insert() {
    use std::cell::Cell;
    let (_dir, host, id, store) = fixture(OPENED);
    let mut deadlines = Deadlines::default();
    let due = OPENED + TWO_HOURS;
    deadlines.reset(&host, due);
    let resolved = Cell::new(false);
    let clock = || {
        if !resolved.get()
            && super::checkpoint::claim_file_path(&host.options().data_dir, "goat").exists()
        {
            resolve(&host, &id);
            resolved.set(true);
        }
        due
    };
    assert_eq!(deadlines.tick(&host, &store, clock).await, None);
    assert!(resolved.get());
    assert!(
        store
            .list_briefings(10)
            .expect("resolved during claim")
            .is_empty()
    );
}

#[tokio::test]
async fn bounded_page_continues_and_delivers_each_request_once() {
    use super::engine::MAX_ITEMS_PER_BRIEFING;
    let (_dir, host, id, store) = fixture(now_ms() - 1000);
    let events = (0..MAX_ITEMS_PER_BRIEFING)
        .map(|number| {
            LogEvent::RequestOpened(
                serde_json::from_value(json!({
                    "requestId":format!("request-extra-{number}"), "kind":"approval",
                    "summary":"Same question"
                }))
                .expect("extra request"),
            )
        })
        .collect();
    host.store().append(&id, events).expect("append requests");
    let mut deadlines = Deadlines::default();
    let due = now_ms() + TWO_HOURS + 1000;
    deadlines.changed(&host.store().card(&id).expect("card"), due);
    let next = deadlines
        .tick(&host, &store, || due)
        .await
        .expect("continue after cap");
    assert!(next > due);
    let first = store.list_briefings(10).expect("first");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].items.len(), MAX_ITEMS_PER_BRIEFING);
    let cooled = deadlines
        .tick(&host, &store, || next)
        .await
        .expect("same-source cooldown");
    assert!(cooled > next);
    assert_eq!(
        deadlines.tick(&host, &store, || cooled).await,
        Some(cooled + 100)
    );
    assert_eq!(deadlines.tick(&host, &store, || cooled + 100).await, None);
    let all = store.list_briefings(10).expect("all");
    let causes: std::collections::HashSet<_> = all
        .iter()
        .flat_map(|b| b.items.iter().map(|i| &i.cause_key))
        .collect();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].items.len(), 1);
    assert_eq!(causes.len(), MAX_ITEMS_PER_BRIEFING + 1);
}

#[tokio::test(start_paused = true)]
async fn real_loop_arms_the_deadline_then_wakes_without_a_second_event() {
    let (_dir, host, _id, store) = fixture(OPENED);
    let mut updates = host.subscribe_card_updates();
    let start = tokio::time::Instant::now();
    let clock = || OPENED + start.elapsed().as_millis() as i64;
    let observed = async {
        loop {
            if let CardUpdate::ProactiveChanged { status } = updates.recv().await.expect("update")
                && let Some(briefing) = &status.latest_briefing
            {
                return briefing.created_at_ms;
            }
        }
    };
    tokio::select! {
        () = super::engine::run_background_loop_with_clock(host.clone(), clock) => panic!("coordinator exited"),
        result = tokio::time::timeout(Duration::from_millis(TWO_HOURS as u64 + 1000), observed) => {
            let emitted = result.expect("the two-hour deadline should wake the loop");
            assert!((OPENED + TWO_HOURS..OPENED + TWO_HOURS + 1000).contains(&emitted));
        }
    }
    assert_eq!(store.list_briefings(2).expect("delivery").len(), 1);
}

#[tokio::test]
async fn proactive_checks_never_read_a_chat_with_google_workspace_data() {
    use super::harvester::{HarvestScope, harvest_sources, snapshot_recent_open_threads};
    let opened = now_ms() - TWO_HOURS - 5000;
    let (_dir, host, id, store) = fixture(opened);
    let settings = host.settings_store().get().proactive_bot.clone();
    let scope = HarvestScope::ThreadsOnly;
    // Control: the same chat without the data is read by all three.
    let batch = harvest_sources(&host, &store, &settings, scope, false, now_ms()).await;
    assert_eq!(batch.items.len(), 1);
    assert_eq!(batch.project_memory_updates.len(), 1);
    assert_eq!(snapshot_recent_open_threads(&host, &settings).len(), 1);

    host.note_workspace_data(&id, &["gmail".to_owned()].into())
        .expect("mark");
    // Full access reads it, until a person turns the check on.
    assert_eq!(snapshot_recent_open_threads(&host, &settings).len(), 1);
    host.settings_store()
        .update(|s| s.enforce_workspace_transfer_in_full_access = true)
        .expect("setting");
    let batch = harvest_sources(&host, &store, &settings, scope, false, now_ms()).await;
    assert!(batch.items.is_empty());
    assert!(batch.project_memory_updates.is_empty());
    assert!(
        batch
            .pending_watermarks
            .iter()
            .any(|mark| mark.cursor.is_some()),
        "the reading position still moves past the chat"
    );
    assert!(snapshot_recent_open_threads(&host, &settings).is_empty());
    let mut deadlines = Deadlines::default();
    deadlines.reset(&host, now_ms());
    deadlines.tick(&host, &store, now_ms).await;
    assert!(store.list_briefings(10).expect("briefings").is_empty());
}

#[tokio::test]
async fn a_recap_repeats_no_words_of_a_chat_with_google_workspace_data() {
    let (_dir, host, id, _store) = fixture(now_ms());
    let said = serde_json::from_value(serde_json::json!({
        "type": "item.completed", "runId": "run_1",
        "item": {
            "id": "a1", "threadId": id, "runId": "run_1", "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 9,
            "status": "completed", "title": null, "startedAt": null, "completedAt": null,
            "updatedAt": "2026-12-24T00:00:00Z", "type": "assistant_message", "messageId": "m1",
            "text": "words of a mail", "streaming": false
        }
    }))
    .expect("item");
    host.append(&id, vec![said]).expect("append");
    let recap = || crate::bot::silent_recap::build_silent_recap(&host, &id).expect("recap");
    assert!(recap().last_assistant_snippet.is_some());
    host.note_workspace_data(&id, &["gmail".to_owned()].into())
        .expect("mark");
    assert_eq!(recap().last_assistant_snippet, None);
}
