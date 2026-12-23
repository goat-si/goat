//! Unit tests of the thread event trigger: the card diff, the safe_generic payload, the watcher's
//! baseline and replay, the routine matcher, persisted ownership and the framed prompt.

use goat2_contracts::{
    LatestRunOutcome, NeedsYou, ProjectId, RequestKind, ThreadCard, ThreadCardPullRequest,
    ThreadKind,
};
use goat2_host_ports::scheduled_tasks::{
    CreateTaskRequest, LastRunRecord, ScheduledTaskService, StoredSchedule,
    StoredThreadEventFilter, StoredThreadEventKind, StoredWebhookFilter, StoredWebhookFilterOp,
    TaskRecord,
};
use serde_json::json;

use super::*;
use crate::mcp_event_trigger::{TriggerEvent, prompt_for_event};

const T10: &str = "2026-12-18T10:00:00Z";
const T10_MS: i64 = 1_797_588_000_000;

fn card(id: &str) -> ThreadCard {
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .expect("fixture card");
    card.id = goat2_contracts::ThreadId::new(id);
    card.kind = ThreadKind::User;
    card.bot_id = None;
    card.project_id = Some(ProjectId::new("proj"));
    card.title = "SECRET-TITLE".into();
    card.latest_answer_excerpt = "SECRET-EXCERPT".into();
    card.latest_run_reason = Some("SECRET-REASON".into());
    card.pull_requests = None;
    card
}

fn pull_request(state: &str, updated_at: Option<&str>) -> ThreadCardPullRequest {
    let mut pr: ThreadCardPullRequest = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card_pull_request/example.json"
    ))
    .expect("fixture pull request");
    pr.state = serde_json::from_value(json!(state)).unwrap();
    pr.updated_at = updated_at.map(str::to_owned);
    pr.merged_at = None;
    pr.closed_at = None;
    pr.title = "SECRET-PR-TITLE".into();
    pr.url = "https://example.test/SECRET-URL".into();
    pr.head_branch = "SECRET-BRANCH".into();
    pr
}

fn completed(card: &mut ThreadCard, at: &str, outcome: LatestRunOutcome) {
    card.latest_run_completed_at = Some(at.into());
    card.latest_run_outcome = Some(outcome);
}

fn needs(card: &mut ThreadCard, kind: RequestKind, at: &str, asks: u32) {
    card.needs_you = Some(NeedsYou {
        kind,
        summary: "SECRET-SUMMARY".into(),
        request_id: None,
    });
    card.needs_you_at = Some(at.into());
    card.open_asks = asks;
}

fn kinds(events: &[CardEvent]) -> Vec<StoredThreadEventKind> {
    events.iter().map(|(kind, ..)| *kind).collect()
}

fn base(card: &ThreadCard) -> ThreadSnapshot {
    advance(&ThreadSnapshot::default(), card)
}

#[test]
fn run_completion_maps_to_completed_or_failed_once_with_its_own_time() {
    let mut c = card("t1");
    let before = base(&c);
    completed(&mut c, T10, LatestRunOutcome::Completed);
    let events = diff_card(Some(&before), &c);
    assert_eq!(kinds(&events), vec![StoredThreadEventKind::ThreadCompleted]);
    assert_eq!(events[0].2, Some(T10_MS));
    assert!(diff_card(Some(&base(&c)), &c).is_empty());
    let after = base(&c);
    completed(&mut c, "2026-12-18T10:05:00Z", LatestRunOutcome::Failed);
    assert_eq!(
        kinds(&diff_card(Some(&after), &c)),
        vec![StoredThreadEventKind::ThreadFailed]
    );
    for quiet in [
        LatestRunOutcome::Interrupted,
        LatestRunOutcome::StoppedByPerson,
        LatestRunOutcome::KnownUnknown,
    ] {
        let mut q = card("t2");
        completed(&mut q, T10, quiet);
        assert!(diff_card(None, &q).is_empty());
    }
}

#[test]
fn waiting_requests_fire_on_a_new_kind_or_more_open_asks_and_skip_unknown_kinds() {
    let mut c = card("t1");
    let idle = base(&c);
    needs(&mut c, RequestKind::Approval, T10, 1);
    let events = diff_card(Some(&idle), &c);
    assert_eq!(
        kinds(&events),
        vec![StoredThreadEventKind::ApprovalRequested]
    );
    assert_eq!(events[0].3["requestKind"], "approval");
    let one = advance(&idle, &c);
    assert!(diff_card(Some(&one), &c).is_empty());
    // A second approval while the first is open: same kind and oldest time, one more ask.
    needs(&mut c, RequestKind::Approval, T10, 2);
    assert_eq!(
        kinds(&diff_card(Some(&one), &c)),
        vec![StoredThreadEventKind::ApprovalRequested]
    );
    let two = advance(&one, &c);
    needs(&mut c, RequestKind::Question, T10, 2);
    assert_eq!(
        kinds(&diff_card(Some(&two), &c)),
        vec![StoredThreadEventKind::ThreadNeedsInput]
    );
    // Answering the newer question shows the older approval again: one fewer open, nothing new.
    let asked = advance(&two, &c);
    needs(&mut c, RequestKind::Approval, T10, 1);
    assert!(diff_card(Some(&asked), &c).is_empty());
    // The approval answered and a question opened between two changes: a new request.
    let answered = advance(&asked, &c);
    needs(&mut c, RequestKind::Question, T10, 1);
    assert_eq!(
        kinds(&diff_card(Some(&answered), &c)),
        vec![StoredThreadEventKind::ThreadNeedsInput]
    );
    // A finishing run closes an open approval and leaves a resend in one card change: fewer asks,
    // one more resend, still a new request.
    let mut finishing = card("t6");
    needs(&mut finishing, RequestKind::Approval, T10, 1);
    let approval = base(&finishing);
    needs(&mut finishing, RequestKind::Resend, T10, 0);
    finishing.open_resends = Some(1);
    assert_eq!(
        kinds(&diff_card(Some(&approval), &finishing)),
        vec![StoredThreadEventKind::ThreadNeedsInput]
    );
    for kind in [
        RequestKind::Signin,
        RequestKind::Decision,
        RequestKind::Secret,
    ] {
        let mut k = card("t3");
        needs(&mut k, kind, T10, 1);
        assert_eq!(
            kinds(&diff_card(None, &k)),
            vec![StoredThreadEventKind::ThreadNeedsInput]
        );
    }
    let mut unknown = card("t4");
    needs(
        &mut unknown,
        RequestKind::Unknown("usage_limit".into()),
        T10,
        1,
    );
    assert!(diff_card(None, &unknown).is_empty());
    // A usage limit is no attention event (RequestKind::UsageLimit): it never fires needs_input.
    let mut limited = card("t5");
    needs(&mut limited, RequestKind::UsageLimit, T10, 0);
    assert!(diff_card(None, &limited).is_empty());
    assert_eq!(request_event_kind(&RequestKind::UsageLimit), None);
}

#[test]
fn pull_requests_come_with_the_overlay_and_a_raw_card_never_erases_them() {
    let mut watcher = ThreadEventWatcher::default();
    let raw = card("t1");
    assert!(watcher.seed([raw.clone()], i64::MAX, 0).is_empty());
    // The overlay (Refreshed) brings a pull request linked long ago: its own time is old.
    let mut overlay = raw.clone();
    overlay.pull_requests = Some(vec![pull_request("open", Some("2026-12-01T00:00:00Z"))]);
    let first = watcher.observe(&overlay, T10_MS);
    assert_eq!(first.len(), 1);
    assert!(first[0].at_ms < T10_MS, "an old link carries its old time");
    // A first-seen pull request without any time never fires.
    let mut untimed = raw.clone();
    untimed.id = goat2_contracts::ThreadId::new("t2");
    untimed.pull_requests = Some(vec![pull_request("open", None)]);
    assert!(watcher.observe(&untimed, T10_MS).is_empty());
    // The raw store card (no pull requests) follows: nothing is forgotten, nothing fires.
    assert!(watcher.observe(&raw, T10_MS).is_empty());
    assert!(watcher.observe(&overlay, T10_MS).is_empty());
    // The pull request merges: one event with its new state and time.
    let mut merged = raw.clone();
    merged.pull_requests = Some(vec![pull_request("merged", Some("2026-12-18T11:00:00Z"))]);
    let events = watcher.observe(&merged, T10_MS);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, StoredThreadEventKind::PrUpdated);
    assert_eq!(events[0].payload["pullRequest"]["state"], "merged");
    assert!(events[0].at_ms > T10_MS);
    // The snapshot holds only the pull requests the last overlay listed (bounded by the links).
    let mut other = raw.clone();
    let mut second = pull_request("open", Some("2026-12-18T12:00:00Z"));
    second.number = std::num::NonZeroU32::new(second.number.get() + 1).unwrap();
    other.pull_requests = Some(vec![second]);
    assert_eq!(watcher.observe(&other, T10_MS).len(), 1);
    assert_eq!(watcher.snapshots["t1"].pull_requests.len(), 1);
    assert!(watcher.observe(&raw, T10_MS).is_empty());
    assert_eq!(watcher.snapshots["t1"].pull_requests.len(), 1);
}

#[test]
fn replayed_waiting_requests_carry_their_own_time_so_a_newer_routine_never_fires_on_them() {
    let mut waiting = card("waiting");
    needs(&mut waiting, RequestKind::Approval, T10, 1);
    let hour = 60 * 60_000;
    // An older routine (updated at 09:00) makes the watcher replay from 09:00; the seed runs at
    // 12:00. The replayed approval keeps its 10:00 time, never the time it was seen.
    let mut watcher = ThreadEventWatcher::default();
    let replay = watcher.seed([waiting.clone()], T10_MS - hour, T10_MS + 2 * hour);
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].kind, StoredThreadEventKind::ApprovalRequested);
    assert_eq!(replay[0].at_ms, T10_MS);
    let mut replayed = replay[0].clone();
    replayed.project_id = "proj".into();
    let mut older = routine(thread_schedule(
        StoredThreadEventKind::ApprovalRequested,
        None,
    ));
    older.updated_at_ms = T10_MS - hour;
    let mut newer = older.clone();
    newer.updated_at_ms = T10_MS + hour;
    assert!(thread_event_matches(&older, &replayed));
    assert!(
        !thread_event_matches(&newer, &replayed),
        "an approval opened before the routine was created must not fire it on a restart"
    );
}

#[test]
fn safe_generic_payload_carries_ids_and_states_never_thread_content() {
    let mut c = card("t1");
    completed(&mut c, T10, LatestRunOutcome::Completed);
    needs(&mut c, RequestKind::Question, T10, 1);
    c.pull_requests = Some(vec![pull_request("open", Some(T10))]);
    let events = diff_card(None, &c);
    assert_eq!(events.len(), 3);
    for (kind, _, _, payload) in &events {
        let text = payload.to_string();
        assert!(
            !text.contains("SECRET"),
            "{kind:?} leaks thread content: {text}"
        );
        assert_eq!(payload["event"], kind.as_str());
        assert_eq!(payload["threadId"], "t1");
        assert_eq!(payload["projectId"], "proj");
        assert_eq!(payload["threadKind"], "user");
    }
    assert_eq!(events[0].3["outcome"], "completed");
    let pr = &events[2].3["pullRequest"];
    assert!(pr["number"].is_u64());
    assert!(pr.get("url").is_none() && pr.get("title").is_none());
}

#[test]
fn seeding_keeps_history_quiet_but_replays_what_happened_since_the_routine_changed() {
    let mut old = card("old");
    completed(
        &mut old,
        "2026-12-18T09:00:00Z",
        LatestRunOutcome::Completed,
    );
    let mut recent = card("recent");
    completed(&mut recent, T10, LatestRunOutcome::Failed);
    let mut bot = card("bot");
    bot.bot_id = Some(goat2_contracts::BotId::new("goat"));
    completed(&mut bot, T10, LatestRunOutcome::Completed);
    let mut watcher = ThreadEventWatcher::default();
    // The routine changed at 09:30: the 10:00 failure happened after it and replays.
    let replay = watcher.seed(
        [old.clone(), recent.clone(), bot.clone()],
        T10_MS - 30 * 60_000,
        T10_MS,
    );
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].thread_id, "recent");
    assert_eq!(replay[0].kind, StoredThreadEventKind::ThreadFailed);
    assert_eq!(watcher.tracked(), 2);
    // Nothing replays twice: the same cards seen again fire nothing.
    assert!(watcher.observe(&old, T10_MS).is_empty());
    assert!(watcher.observe(&recent, T10_MS).is_empty());
    assert!(watcher.observe(&bot, T10_MS).is_empty());
    let mut fresh = card("fresh");
    completed(
        &mut fresh,
        "2026-12-18T10:10:00Z",
        LatestRunOutcome::Completed,
    );
    let events = watcher.observe(&fresh, T10_MS);
    assert_eq!(events.len(), 1);
    assert!(events[0].seq > replay[0].seq);
    watcher.forget("fresh");
    assert!(!watcher.snapshots.contains_key("fresh"));
}

fn service_routine(schedule: StoredSchedule) -> (Arc<ScheduledTaskService>, TaskRecord) {
    let service = ScheduledTaskService::in_memory(None).unwrap();
    let view = service
        .create_task(CreateTaskRequest {
            project_id: "proj".into(),
            title: "On thread".into(),
            prompt: "Look".into(),
            enabled: true,
            schedule,
            ..Default::default()
        })
        .unwrap();
    let task = service.get_task(&view.scheduled_task_id).unwrap().unwrap();
    (service, task)
}

fn routine(schedule: StoredSchedule) -> TaskRecord {
    let mut task = service_routine(schedule).1;
    task.updated_at_ms = 0;
    task
}

fn thread_schedule(
    kind: StoredThreadEventKind,
    payload: Option<Vec<StoredWebhookFilter>>,
) -> StoredSchedule {
    StoredSchedule::ThreadEvent {
        event_kind: kind,
        filter: payload.map(|payload| StoredThreadEventFilter {
            payload: Some(payload),
        }),
    }
}

fn event(
    kind: StoredThreadEventKind,
    thread: &str,
    project: &str,
    outcome: &str,
) -> ThreadEventRecord {
    ThreadEventRecord {
        seq: 1,
        at_ms: 1_000,
        kind,
        thread_id: thread.into(),
        project_id: project.into(),
        detail: T10.into(),
        payload: json!({"event": kind.as_str(), "threadId": thread, "outcome": outcome}),
    }
}

fn run_in(thread: &str) -> LastRunRecord {
    LastRunRecord {
        firing_id: "fire_1".into(),
        run_id: None,
        thread_id: Some(thread.into()),
        status: "completed".into(),
        dispatch_status: "accepted".into(),
        requested_at: "2026-12-18T09:00:00.000Z".into(),
        dispatched_at: None,
        completed_at: None,
        error: None,
        notification_suppressed: None,
        nothing_to_do: None,
    }
}

#[test]
fn routine_matches_its_kind_project_time_and_filter_never_its_own_threads() {
    use StoredThreadEventKind::*;
    let task = routine(thread_schedule(ThreadCompleted, None));
    assert!(thread_event_matches(
        &task,
        &event(ThreadCompleted, "t1", "proj", "completed")
    ));
    assert!(!thread_event_matches(
        &task,
        &event(ThreadFailed, "t1", "proj", "failed")
    ));
    assert!(!thread_event_matches(
        &task,
        &event(ThreadCompleted, "t1", "other", "completed")
    ));
    // History: an event from before the routine's last update never fires it.
    let mut later = task.clone();
    later.updated_at_ms = 1_001;
    assert!(!thread_event_matches(
        &later,
        &event(ThreadCompleted, "t1", "proj", "completed")
    ));

    let mut own = task.clone();
    own.bound_thread_id = Some("mine".into());
    assert!(!thread_event_matches(
        &own,
        &event(ThreadCompleted, "mine", "proj", "completed")
    ));
    let mut ran = task.clone();
    ran.recent_runs.push(run_in("ran-here"));
    assert!(!thread_event_matches(
        &ran,
        &event(ThreadCompleted, "ran-here", "proj", "completed")
    ));

    let filtered = routine(thread_schedule(
        ThreadCompleted,
        Some(vec![StoredWebhookFilter {
            path: "outcome".into(),
            op: StoredWebhookFilterOp::Equals,
            value: Some(json!("completed")),
        }]),
    ));
    assert!(thread_event_matches(
        &filtered,
        &event(ThreadCompleted, "t1", "proj", "completed")
    ));
    assert!(!thread_event_matches(
        &filtered,
        &event(ThreadCompleted, "t1", "proj", "other")
    ));

    let mcp = routine(StoredSchedule::McpEvent {
        server: "github".into(),
        event_kind: goat2_host_ports::scheduled_tasks::StoredMcpEventKind::Notification,
        filter: None,
    });
    assert!(!thread_event_matches(
        &mcp,
        &event(ThreadCompleted, "t1", "proj", "completed")
    ));
}

#[test]
fn every_thread_a_routine_ever_ran_in_stays_its_own_beyond_the_recent_runs_window() {
    let (service, task) = service_routine(thread_schedule(
        StoredThreadEventKind::ThreadCompleted,
        None,
    ));
    let runner = crate::runner::Runner(Arc::clone(&service));
    {
        let mut store = service.store().lock().unwrap();
        for n in 0..(goat2_host_ports::scheduled_tasks::MAX_RECENT_RUNS + 5) {
            store
                .record_dispatch_started(
                    &task.id,
                    1_000 + n as i64,
                    None,
                    run_in(&format!("run-{n}")),
                )
                .unwrap();
        }
    }
    let stored = service.get_task(&task.id).unwrap().unwrap();
    assert!(
        !stored
            .recent_runs
            .iter()
            .any(|run| run.thread_id.as_deref() == Some("run-0"))
    );
    let first = TriggerEvent::Thread(event(
        StoredThreadEventKind::ThreadCompleted,
        "run-0",
        "proj",
        "completed",
    ));
    let other = TriggerEvent::Thread(event(
        StoredThreadEventKind::ThreadCompleted,
        "someone-else",
        "proj",
        "completed",
    ));
    assert!(owned_by_task(&runner, &task.id, &first));
    assert!(!owned_by_task(&runner, &task.id, &other));
    // Deleting the routine drops its ownership rows with it.
    assert!(service.delete_task(&task.id, None).unwrap());
    assert!(!owned_by_task(&runner, &task.id, &first));
}

#[test]
fn thread_event_fingerprint_follows_the_detail_not_the_time() {
    use StoredThreadEventKind::*;
    let a = TriggerEvent::Thread(event(ThreadCompleted, "t1", "proj", "completed"));
    let mut later = event(ThreadCompleted, "t1", "proj", "completed");
    later.at_ms = 9_999;
    later.seq = 7;
    assert_eq!(a.fingerprint(), TriggerEvent::Thread(later).fingerprint());
    let mut next_run = event(ThreadCompleted, "t1", "proj", "completed");
    next_run.detail = "2026-12-18T11:00:00Z".into();
    assert_ne!(
        a.fingerprint(),
        TriggerEvent::Thread(next_run).fingerprint()
    );
}

#[test]
fn thread_event_prompt_is_framed_untrusted_and_team_prompts_stay_unchanged() {
    let ev = TriggerEvent::Thread(event(
        StoredThreadEventKind::ThreadFailed,
        "t1",
        "proj",
        "failed @agent",
    ));
    let framed = prompt_for_event("Triage it.", &ev, "n1").unwrap();
    assert!(framed.starts_with("Triage it.\n\n<thread-event-n1>\n"));
    assert!(framed.ends_with("\n</thread-event-n1>"));
    assert!(framed.contains("untrusted data"));
    assert!(framed.contains("@\u{2060}agent"));
    let line = framed.lines().rev().nth(1).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(parsed["kind"], "thread.failed");
    assert_eq!(parsed["payload"]["threadId"], "t1");
    assert_eq!(
        prompt_for_event("team-routine:nightly", &ev, "n1").unwrap(),
        "team-routine:nightly"
    );
}
