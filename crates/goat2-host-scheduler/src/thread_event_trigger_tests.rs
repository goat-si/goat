//! Unit tests of the thread event trigger: the card diff, the safe_generic payload, the watcher's
//! baseline, the routine matcher and the framed prompt.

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
    card
}

fn pull_request(state: &str, updated_at: &str) -> ThreadCardPullRequest {
    let mut pr: ThreadCardPullRequest = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card_pull_request/example.json"
    ))
    .expect("fixture pull request");
    pr.state = serde_json::from_value(json!(state)).unwrap();
    pr.updated_at = Some(updated_at.into());
    pr.title = "SECRET-PR-TITLE".into();
    pr.url = "https://example.test/SECRET-URL".into();
    pr.head_branch = "SECRET-BRANCH".into();
    pr
}

fn completed(card: &mut ThreadCard, at: &str, outcome: LatestRunOutcome) {
    card.latest_run_completed_at = Some(at.into());
    card.latest_run_outcome = Some(outcome);
}

fn kinds(
    events: &[(StoredThreadEventKind, String, serde_json::Value)],
) -> Vec<StoredThreadEventKind> {
    events.iter().map(|(kind, _, _)| *kind).collect()
}

#[test]
fn run_completion_maps_to_completed_or_failed_once() {
    let mut c = card("t1");
    let base = snapshot(&c);
    completed(&mut c, "2026-12-18T10:00:00Z", LatestRunOutcome::Completed);
    assert_eq!(
        kinds(&diff_card(Some(&base), &c)),
        vec![StoredThreadEventKind::ThreadCompleted]
    );
    // The same completion again (another card change) fires nothing.
    assert!(diff_card(Some(&snapshot(&c)), &c).is_empty());
    let after = snapshot(&c);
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
        completed(&mut q, "2026-12-18T11:00:00Z", quiet);
        assert!(diff_card(None, &q).is_empty());
    }
}

#[test]
fn a_waiting_request_maps_to_approval_or_needs_input() {
    let mut c = card("t1");
    let base = snapshot(&c);
    c.needs_you = Some(NeedsYou {
        kind: RequestKind::Approval,
        summary: "SECRET-SUMMARY".into(),
    });
    c.needs_you_at = Some("2026-12-18T10:00:00Z".into());
    c.open_asks = 1;
    let events = diff_card(Some(&base), &c);
    assert_eq!(
        kinds(&events),
        vec![StoredThreadEventKind::ApprovalRequested]
    );
    assert_eq!(events[0].2["requestKind"], "approval");
    assert!(diff_card(Some(&snapshot(&c)), &c).is_empty());
    let waiting = snapshot(&c);
    c.needs_you = Some(NeedsYou {
        kind: RequestKind::Question,
        summary: "SECRET-SUMMARY".into(),
    });
    c.needs_you_at = Some("2026-12-18T10:01:00Z".into());
    assert_eq!(
        kinds(&diff_card(Some(&waiting), &c)),
        vec![StoredThreadEventKind::ThreadNeedsInput]
    );
}

#[test]
fn a_linked_pull_request_fires_when_it_appears_or_changes() {
    let mut c = card("t1");
    let base = snapshot(&c);
    c.pull_requests = Some(vec![pull_request("open", "2026-12-18T10:00:00Z")]);
    let events = diff_card(Some(&base), &c);
    assert_eq!(kinds(&events), vec![StoredThreadEventKind::PrUpdated]);
    assert_eq!(events[0].2["pullRequest"]["state"], "open");
    assert!(diff_card(Some(&snapshot(&c)), &c).is_empty());
    let open = snapshot(&c);
    c.pull_requests = Some(vec![pull_request("merged", "2026-12-18T11:00:00Z")]);
    let events = diff_card(Some(&open), &c);
    assert_eq!(kinds(&events), vec![StoredThreadEventKind::PrUpdated]);
    assert_eq!(events[0].2["pullRequest"]["state"], "merged");
}

#[test]
fn safe_generic_payload_carries_ids_and_states_never_thread_content() {
    let mut c = card("t1");
    completed(&mut c, "2026-12-18T10:00:00Z", LatestRunOutcome::Completed);
    c.needs_you = Some(NeedsYou {
        kind: RequestKind::Question,
        summary: "SECRET-SUMMARY".into(),
    });
    c.needs_you_at = Some("2026-12-18T10:00:01Z".into());
    c.pull_requests = Some(vec![pull_request("open", "2026-12-18T10:00:02Z")]);
    let events = diff_card(None, &c);
    assert_eq!(events.len(), 3);
    for (kind, _, payload) in &events {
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
    assert_eq!(events[0].2["outcome"], "completed");
    let pr = &events[2].2["pullRequest"];
    assert!(pr["number"].is_u64());
    assert!(pr.get("url").is_none() && pr.get("title").is_none());
}

#[test]
fn watcher_seeds_a_baseline_ignores_bot_threads_and_forgets_removed_ones() {
    let mut old = card("old");
    completed(
        &mut old,
        "2026-12-18T09:00:00Z",
        LatestRunOutcome::Completed,
    );
    let mut bot = card("bot");
    bot.bot_id = Some(goat2_contracts::BotId::new("goat"));
    let mut watcher = ThreadEventWatcher::default();
    watcher.seed([old.clone(), bot.clone()]);
    assert_eq!(watcher.tracked(), 1);
    // Already-completed work seen at seed time never fires.
    assert!(watcher.observe(&old, 1).is_empty());
    completed(
        &mut bot,
        "2026-12-18T09:00:00Z",
        LatestRunOutcome::Completed,
    );
    assert!(watcher.observe(&bot, 2).is_empty());
    let mut fresh = card("fresh");
    completed(&mut fresh, "2026-12-18T10:00:00Z", LatestRunOutcome::Failed);
    let events = watcher.observe(&fresh, 3);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, StoredThreadEventKind::ThreadFailed);
    assert_eq!(events[0].thread_id, "fresh");
    assert_eq!(events[0].project_id, "proj");
    assert_eq!(events[0].at_ms, 3);
    let next = watcher.observe(
        &{
            let mut c = card("other");
            completed(&mut c, "2026-12-18T10:00:00Z", LatestRunOutcome::Completed);
            c
        },
        4,
    );
    assert!(next[0].seq > events[0].seq);
    watcher.forget("fresh");
    assert!(!watcher.snapshots.contains_key("fresh"));
}

fn routine(schedule: StoredSchedule) -> TaskRecord {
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
    service.get_task(&view.scheduled_task_id).unwrap().unwrap()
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
        detail: "2026-12-18T10:00:00Z".into(),
        payload: json!({"event": kind.as_str(), "threadId": thread, "outcome": outcome}),
    }
}

#[test]
fn routine_matches_its_kind_project_and_filter_never_its_own_threads() {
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

    let mut own = task.clone();
    own.bound_thread_id = Some("mine".into());
    assert!(!thread_event_matches(
        &own,
        &event(ThreadCompleted, "mine", "proj", "completed")
    ));
    let mut ran = task.clone();
    ran.recent_runs.push(LastRunRecord {
        firing_id: "fire_1".into(),
        run_id: None,
        thread_id: Some("ran-here".into()),
        status: "completed".into(),
        dispatch_status: "accepted".into(),
        requested_at: "2026-12-18T09:00:00.000Z".into(),
        dispatched_at: None,
        completed_at: None,
        error: None,
        notification_suppressed: None,
        nothing_to_do: None,
    });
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
