use super::{
    ExternalJobs, JobDetail, JobListState, JobSheet, JobStatus, ThreadPlace, job_archive_request,
    job_detail_request, job_list_request,
};
use crate::domains::thread_groups::{GroupKind, SummaryPart, group_summary};
use serde_json::{Value, json};

fn job(id: &str, running: u64, needs_you: u64, updated: &str) -> Value {
    json!({"jobId": id, "jobKey": id, "grouping": "session", "title": id,
        "originClient": {"key": "k", "label": "Client", "kind": "a_new_kind", "transport": "mcp"},
        "createdAt": "2026-12-24T10:00:00Z", "updatedAt": updated, "active": running + needs_you > 0,
        "totalThreads": 8, "runningThreads": running, "needsYouThreads": needs_you, "doneThreads": 5,
        "failedThreads": 0, "unreadThreads": 0, "prCount": 1, "artifactCount": 2, "later": true})
}

fn frame(active: Vec<Value>, active_total: u64) -> Value {
    json!({"type": "external_jobs", "subId": "j", "active": active, "activeTotal": active_total,
        "pastTotal": 4, "archivedTotal": 1, "changedJobIds": ["a"]})
}

fn jobs(active: Vec<Value>, active_total: u64) -> ExternalJobs {
    let mut held = ExternalJobs::new();
    held.set_supported(true);
    held.apply(serde_json::from_value(frame(active, active_total)).expect("frame"));
    held
}

fn card(id: &str, needs_you: bool) -> Value {
    let ask = needs_you.then(|| json!({"kind": "question"}));
    json!({"id": id, "title": id, "needsYou": ask, "openAsks": u32::from(needs_you), "unread": false})
}

fn detail(active: Vec<Value>, completed: &[&str], next: Option<&str>) -> JobDetail {
    let completed: Vec<Value> = completed.iter().map(|id| card(id, false)).collect();
    let mut value = json!({"job": job("a", 1, 1, "2026-12-24T12:00:00Z"), "activeThreads": active,
        "completedThreads": completed, "pullRequests": [], "artifacts": []});
    if let Some(next) = next {
        value["completedNextCursor"] = json!(next);
    }
    serde_json::from_value(value).expect("detail")
}

fn completed(sheet: &JobSheet) -> Vec<&str> {
    sheet.completed().iter().map(|t| t.thread_id()).collect()
}

#[test]
fn active_jobs_that_need_the_person_come_first_then_the_newest() {
    let held = jobs(
        vec![
            job("old", 1, 0, "2026-12-24T09:00:00Z"),
            job("new", 1, 0, "2026-12-24T11:00:00Z"),
            job("asks", 0, 1, "2026-12-24T08:00:00Z"),
        ],
        3,
    );
    let ids: Vec<&str> = held.active().iter().map(|j| j.job_id.as_str()).collect();
    assert_eq!(ids, ["asks", "new", "old"]);
    assert_eq!((held.past_total(), held.archived_total()), (4, 1));
}

#[test]
fn a_job_has_a_summary_line_and_one_status() {
    let held = jobs(vec![job("a", 2, 0, "2026-12-24T09:00:00Z")], 1);
    let first = &held.active()[0];
    assert_eq!(
        group_summary(GroupKind::Job, first.counts()),
        [
            SummaryPart::Threads(8),
            SummaryPart::Running(2),
            SummaryPart::Job
        ]
    );
    assert_eq!(first.status(), JobStatus::Running);
    let mut ended = first.clone();
    ended.running_threads = 0;
    assert_eq!(ended.status(), JobStatus::Done);
    ended.failed_threads = 1;
    assert_eq!(ended.status(), JobStatus::Failed);
    ended.needs_you_threads = 1;
    assert_eq!(ended.status(), JobStatus::NeedsYou);
}

#[test]
fn a_thread_stays_visible_until_it_is_certain_that_its_job_has_ended() {
    let held = jobs(vec![job("a", 1, 0, "2026-12-24T09:00:00Z")], 1);
    assert_eq!(held.place(None, true, false), ThreadPlace::OwnRow);
    assert_eq!(held.place(Some("a"), false, false), ThreadPlace::ActiveJob);
    assert_eq!(
        held.place(Some("a"), true, true),
        ThreadPlace::OwnRow,
        "pinned"
    );
    assert_eq!(held.place(Some("gone"), true, false), ThreadPlace::EndedJob);
    assert_eq!(
        held.place(Some("gone"), false, false),
        ThreadPlace::OwnRow,
        "still works"
    );

    let cut = jobs(vec![job("a", 1, 0, "2026-12-24T09:00:00Z")], 201);
    assert_eq!(cut.place(Some("gone"), true, false), ThreadPlace::OwnRow);

    let mut offline = held.clone();
    offline.disconnected();
    assert_eq!(offline.active().len(), 1, "still shown");
    assert_eq!(
        offline.place(Some("gone"), true, false),
        ThreadPlace::OwnRow
    );
}

#[test]
fn a_host_without_external_jobs_shows_none() {
    let mut held = jobs(vec![job("a", 1, 0, "2026-12-24T09:00:00Z")], 1);
    held.set_supported(false);
    assert!(held.active().is_empty());
    assert!(!held.apply(serde_json::from_value(frame(vec![], 0)).expect("frame")));
    assert_eq!(held.place(Some("a"), true, false), ThreadPlace::OwnRow);
}

#[test]
fn a_job_needs_only_the_fields_that_are_shown() {
    let mut held = ExternalJobs::new();
    held.set_supported(true);
    let job = json!({"jobId": "a", "title": "A", "originClient": {"label": "Client", "kind": "other"},
        "updatedAt": "2026-12-24T09:00:00Z", "totalThreads": 1, "runningThreads": 1, "needsYouThreads": 0,
        "failedThreads": 0, "unreadThreads": 0});
    let frame = serde_json::from_value(frame(vec![job], 1)).expect("frame");
    assert!(held.apply(frame));
    assert_eq!(held.active().len(), 1);
}

#[test]
fn requests_match_the_contract() {
    assert_eq!(
        job_list_request(JobListState::Past, Some("c")),
        json!({"state": "past", "limit": 25, "cursor": "c"})
    );
    assert_eq!(job_detail_request("a", None), json!({"jobId": "a"}));
    assert_eq!(
        job_detail_request("a", Some("c")),
        json!({"jobId": "a", "completedCursor": "c"})
    );
    assert_eq!(
        job_archive_request("a", true),
        json!({"jobId": "a", "archived": true})
    );
}

#[test]
fn the_sheet_separates_what_needs_the_person_and_pages_ended_threads() {
    let mut sheet = JobSheet::new("a");
    let first = sheet.begin_refresh().expect("first load");
    assert_eq!(first.completed_cursor, None);
    let active = vec![card("runs", false), card("asks", true)];
    assert!(sheet.finish_load(first.token, detail(active, &["d1", "d2"], Some("c1"))));
    let ids = |threads: Vec<&super::JobThread>| -> Vec<String> {
        threads.iter().map(|t| t.thread_id().to_owned()).collect()
    };
    assert_eq!(ids(sheet.needs_you().collect()), ["asks"]);
    assert_eq!(ids(sheet.running().collect()), ["runs"]);

    let more = sheet.begin_more().expect("second page");
    assert_eq!(more.completed_cursor.as_deref(), Some("c1"));
    assert!(sheet.finish_load(more.token, detail(vec![], &["d3"], None)));
    assert_eq!(completed(&sheet), ["d1", "d2", "d3"]);
    assert_eq!(
        sheet.running().count(),
        1,
        "a page leaves active threads alone"
    );
    assert!(sheet.begin_more().is_none());
}

#[test]
fn a_refresh_keeps_loaded_pages_when_they_join_and_starts_over_when_they_do_not() {
    let mut sheet = JobSheet::new("a");
    let load = sheet.begin_refresh().expect("first");
    sheet.finish_load(load.token, detail(vec![], &["d1", "d2"], Some("c1")));
    let load = sheet.begin_more().expect("more");
    sheet.finish_load(load.token, detail(vec![], &["d3"], Some("c2")));

    let load = sheet.begin_refresh().expect("refresh");
    sheet.finish_load(load.token, detail(vec![], &["d0", "d2"], Some("x1")));
    assert_eq!(completed(&sheet), ["d0", "d2", "d3"], "d1 is gone");
    let load = sheet.begin_more().expect("more");
    assert_eq!(load.completed_cursor.as_deref(), Some("c2"));
    sheet.fail_load(load.token);
    assert!(sheet.load_failed());

    let load = sheet.begin_refresh().expect("refresh");
    sheet.finish_load(load.token, detail(vec![], &["n1", "n2"], Some("y1")));
    assert_eq!(completed(&sheet), ["n1", "n2"]);
    let load = sheet.begin_more().expect("more");
    assert_eq!(load.completed_cursor.as_deref(), Some("y1"));
}

#[test]
fn a_change_during_a_load_asks_for_another_refresh_and_closing_frees_everything() {
    let mut sheet = JobSheet::new("a");
    let load = sheet.begin_refresh().expect("first");
    assert!(sheet.begin_refresh().is_none());
    assert!(sheet.finish_load(load.token, detail(vec![card("r", false)], &["d1"], None)));
    assert!(sheet.wants_refresh());
    let load = sheet.begin_refresh().expect("again");
    assert!(!sheet.wants_refresh());
    sheet.close();
    assert!(!sheet.finish_load(load.token, detail(vec![], &["d1"], None)));
    assert!(sheet.job().is_none() && sheet.completed().is_empty());
    assert_eq!(sheet.running().count(), 0);
    assert!(sheet.begin_refresh().is_none());
}
