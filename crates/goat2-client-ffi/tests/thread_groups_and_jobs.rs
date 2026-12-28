//! Replays the vectors that also hold the Swift and Kotlin stand-ins for this library to the same rules.

use goat2_client_ffi::{
    ExternalJobsHandle, FfiFillGroup, FfiFillGroupId, FfiFillState, FfiGroupCounts, FfiGroupFilter,
    FfiGroupPageFilter, FfiGroupSummaryPart, FfiJobStatus, FfiJobThreadPlace, FfiMainGroupKind,
    FfiOrderedThread, FfiSheetThread, FfiSheetThreadKey, FfiThreadOrder, FillPlannerHandle,
    GroupSheetHandle, JobSheetHandle, ThreadGroupsHandle, group_page_json, group_summary_parts,
    initial_cards_page_json, mark_group_read_params_json, order_threads,
};
use serde_json::{Value, json};

fn vectors(name: &str) -> Value {
    let all: Value = serde_json::from_str(include_str!("fixtures/thread-groups-and-jobs.json"))
        .expect("fixture");
    all[name].clone()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("array")
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn parsed(json: &str) -> Value {
    serde_json::from_str(json).expect("json")
}

#[test]
fn summaries() {
    for case in list(&vectors("summaries")) {
        let count = |name: &str| case["counts"][name].as_u64().expect("count");
        let counts = FfiGroupCounts {
            total: count("total"),
            running: count("running"),
            needs_you: count("needsYou"),
            unread: count("unread"),
        };
        let parts: Vec<String> = group_summary_parts(case["isJob"] == true, counts)
            .into_iter()
            .map(|part| match part {
                FfiGroupSummaryPart::Threads { count } => format!("threads {count}"),
                FfiGroupSummaryPart::NeedsYou { count } => format!("needsYou {count}"),
                FfiGroupSummaryPart::Running { count } => format!("running {count}"),
                FfiGroupSummaryPart::Unread { count } => format!("unread {count}"),
                FfiGroupSummaryPart::Job => "job".to_owned(),
            })
            .collect();
        assert_eq!(json!(parts), case["parts"]);
    }
}

#[test]
fn pages() {
    for case in list(&vectors("initialPages")) {
        let capabilities = list(&case["capabilities"])
            .iter()
            .filter_map(text)
            .collect();
        assert_eq!(parsed(&initial_cards_page_json(capabilities)), case["page"]);
    }
    for case in list(&vectors("groupPages")) {
        let filter = match case["filter"].as_str() {
            Some("active") => FfiGroupPageFilter::Active,
            Some("completed") => FfiGroupPageFilter::Completed,
            _ => FfiGroupPageFilter::All,
        };
        let key = text(&case["groupKey"]).expect("key");
        let page = group_page_json(key, text(&case["nodeId"]), filter, text(&case["before"]));
        assert_eq!(parsed(&page), case["page"]);
    }
}

#[test]
fn groups() {
    let held = ThreadGroupsHandle::new();
    for step in list(&vectors("groups")["steps"]) {
        if step.get("apply").is_some() {
            assert_eq!(
                json!(held.apply_frame_json(step["apply"].to_string())),
                step["taken"]
            );
        } else {
            let read = &step["markRead"];
            let shown = held.thread_groups(None).into_iter();
            let params = shown
                .filter(|group| json!(group.group_key) == read["groupKey"])
                .map(|group| mark_group_read_params_json(group, text(&read["machineName"])))
                .next();
            assert_eq!(params.map_or(Value::Null, |p| parsed(&p)), step["params"]);
        }
        if let Some(totals) = step.get("totals") {
            let mut now = json!({});
            for row in held.thread_groups(None) {
                now[row.group_key.as_str()] = json!(row.counts.total);
            }
            assert_eq!(&now, totals);
        }
    }
}

fn threads(value: &Value) -> Vec<FfiSheetThread> {
    let read = |v: &Value| FfiSheetThread {
        machine_id: text(&v["machineId"]).expect("machine"),
        thread_id: text(&v["threadId"]).expect("thread"),
        running: v["running"] == true,
        needs_you: v["needsYou"] == true,
        unread: v["unread"] == true,
        archived: v["archived"] == true,
        updated_at_ms: v["updatedAtMs"].as_i64().expect("time"),
        card_seq: v["cardSeq"].as_u64().expect("seq"),
    };
    list(value).iter().map(read).collect()
}

#[test]
fn group_sheets() {
    for case in list(&vectors("groupSheets")) {
        let sheet = GroupSheetHandle::new();
        let mut token = 0;
        for step in list(&case["steps"]) {
            let at = format!("{} {step}", case["name"]);
            if let Some(new) = step.get("upsert") {
                sheet.upsert(threads(new));
            } else if let Some(id) = step.get("remove") {
                sheet.remove(FfiSheetThreadKey {
                    machine_id: "m".into(),
                    thread_id: text(id).expect("id"),
                });
            } else if let Some(begins) = step.get("begin") {
                let load = sheet.begin_load();
                assert_eq!(json!(load.is_some()), *begins, "{at}");
                if let Some(load) = load {
                    assert_eq!(json!(load.cursor), step["cursor"], "{at}");
                    token = load.token;
                }
            } else if let Some(page) = step.get("finish") {
                let remaining = u32::try_from(step["remaining"].as_u64().expect("count"));
                let next = text(&step["nextCursor"]);
                let taken = sheet.finish_load(token, threads(page), next, remaining.expect("u32"));
                assert_eq!(json!(taken), step["taken"], "{at}");
            } else if step.get("fail").is_some() {
                assert!(sheet.fail_load(token), "{at}");
            } else if step.get("close").is_some() {
                sheet.dismiss();
            } else {
                let view = sheet.view(match step["view"].as_str() {
                    Some("running") => FfiGroupFilter::Running,
                    Some("unread") => FfiGroupFilter::Unread,
                    _ => FfiGroupFilter::All,
                });
                let ids: Vec<_> = view.threads.into_iter().map(|t| t.thread_id).collect();
                assert_eq!(json!(ids), step["threads"], "{at}");
                if step.get("hasMore").is_some() {
                    assert_eq!(json!(view.has_more), step["hasMore"], "{at}");
                    assert_eq!(json!(view.load_failed), step["loadFailed"], "{at}");
                }
            }
        }
    }
}

#[test]
fn jobs() {
    for case in list(&vectors("jobs")) {
        let held = ExternalJobsHandle::new();
        held.set_supported(case["supported"] == true);
        assert_eq!(
            json!(held.apply_frame_json(case["frame"].to_string())),
            case["changed"]
        );
        let active = held.active();
        let ids: Vec<_> = active.iter().map(|job| job.job_id.clone()).collect();
        assert_eq!(json!(ids), case["active"]);
        if let Some(statuses) = case.get("statuses") {
            let name = |status| match status {
                FfiJobStatus::NeedsYou => "needsYou",
                FfiJobStatus::Running => "running",
                FfiJobStatus::Failed => "failed",
                FfiJobStatus::Done => "done",
            };
            let shown: Vec<_> = active.iter().map(|job| name(job.status)).collect();
            assert_eq!(json!(shown), *statuses);
        }
        for ask in list(&case["places"]) {
            let id = text(&ask["jobId"]);
            let place = match held.place(id, ask["quiet"] == true, ask["pinned"] == true) {
                FfiJobThreadPlace::OwnRow => "ownRow",
                FfiJobThreadPlace::ActiveJob => "activeJob",
                FfiJobThreadPlace::EndedJob => "endedJob",
            };
            assert_eq!(json!(place), ask["place"], "{ask}");
        }
    }
}

#[test]
fn job_sheets() {
    for case in list(&vectors("jobSheets")) {
        let sheet = JobSheetHandle::new("a".into());
        let mut token = 0;
        for step in list(&case["steps"]) {
            let at = format!("{} {step}", case["name"]);
            let begins = step.get("beginRefresh").or_else(|| step.get("beginMore"));
            if let Some(begins) = begins {
                let load = if step.get("beginMore").is_some() {
                    sheet.begin_more()
                } else {
                    sheet.begin_refresh()
                };
                assert_eq!(json!(load.is_some()), *begins, "{at}");
                if let Some(load) = load {
                    assert_eq!(json!(load.cursor), step["cursor"], "{at}");
                    token = load.token;
                }
            } else if let Some(detail) = step.get("finish") {
                let taken = sheet.finish_load_json(token, detail.to_string());
                assert_eq!(json!(taken), step["taken"], "{at}");
            } else if step.get("fail").is_some() {
                assert!(sheet.fail_load(token), "{at}");
            } else {
                let view = sheet.view();
                let ids = |cards: &[String]| -> Vec<Value> {
                    cards
                        .iter()
                        .map(|card| parsed(card)["id"].clone())
                        .collect()
                };
                assert_eq!(json!(ids(&view.needs_you)), step["needsYou"], "{at}");
                assert_eq!(json!(ids(&view.running)), step["running"], "{at}");
                assert_eq!(json!(ids(&view.completed)), step["completed"], "{at}");
                assert_eq!(json!(view.has_more), step["hasMore"], "{at}");
                let numbers: Vec<_> = view.pull_requests.iter().map(|pr| pr.number).collect();
                assert_eq!(json!(numbers), step["pullRequests"], "{at}");
                let titles: Vec<_> = view.artifacts.iter().map(|a| a.title.clone()).collect();
                assert_eq!(json!(titles), step["artifacts"], "{at}");
            }
        }
    }
}

#[test]
fn main_groups_of_every_machine() {
    let held = ThreadGroupsHandle::new();
    assert!(!held.main_groups(None).is_known);
    let row = |key: &str, kind: &str, extra: Value| {
        let mut row = json!({"groupKey": key, "kind": kind, "total": 5, "running": 1, "needsYou": 2, "failedUnread": 0,
            "unread": 3, "latestActivityAt": "1970-01-01T00:00:02Z", "latestSeq": 8});
        row.as_object_mut()
            .expect("row")
            .extend(extra.as_object().expect("fields").clone());
        row
    };
    let frame = |node: Option<&str>, rows: Vec<Value>, count: u32| {
        let mut frame = json!({"type": "group_rollups", "subId": "c", "epoch": "e", "seq": 9, "reset": true,
            "rows": rows, "groupCount": count,
            "totals": {"total": 0, "running": 0, "needsYou": 0, "failedUnread": 0, "unread": 0}});
        if let Some(node) = node {
            frame["nodeId"] = json!(node);
            frame["stale"] = json!(true);
        }
        frame.to_string()
    };
    let bot = row("bot:b", "bot", json!({"botId": "b"}));
    assert!(held.apply_frame_json(frame(Some("node-b"), vec![bot], 2)));
    let local = vec![
        row("project:p", "project", json!({"projectId": "p"})),
        row("other", "other", json!({})),
        row(
            "thread:gone",
            "thread",
            json!({"ownerThreadId": "gone", "ownerMissing": true}),
        ),
        row("thread:here", "thread", json!({"ownerThreadId": "here"})),
    ];
    assert!(held.apply_frame_json(frame(None, local, 4)));
    let all = held.all_main_groups();
    assert_eq!(
        all,
        [
            held.main_groups(None),
            held.main_groups(Some("node-b".into()))
        ]
    );
    let state = |at: usize| (all[at].is_known, all[at].is_stale, all[at].has_every_group);
    assert_eq!(state(0), (true, false, true));
    assert_eq!(state(1), (true, true, false));
    assert_eq!(all[0].epoch.as_deref(), Some("e"));
    let kinds: Vec<_> = all[0].groups.iter().map(|group| group.kind).collect();
    use FfiMainGroupKind::{Bot, Other, OwnerMissing, Project};
    assert_eq!(kinds, [Other, Project, OwnerMissing]);
    let project = &all[0].groups[1];
    assert_eq!(project.project_id.as_deref(), Some("p"));
    assert_eq!(
        (
            project.latest_activity_ms,
            project.counts.total,
            project.latest_seq
        ),
        (Some(2_000), 5, 8)
    );
    assert_eq!(all[0].groups[2].owner_thread_id.as_deref(), Some("gone"));
    assert_eq!(
        (all[1].groups[0].kind, all[1].groups[0].bot_id.as_deref()),
        (Bot, Some("b"))
    );
}

#[test]
fn a_fill_from_its_first_page_to_the_end() {
    let planner = FillPlannerHandle::new();
    let id = FfiFillGroupId {
        host_id: "h".into(),
        node_id: Some("b".into()),
        group_key: "project:p".into(),
    };
    let group = FfiFillGroup {
        id: id.clone(),
        machine_id: "b".into(),
        total: 101,
        latest_activity_ms: Some(5),
        is_owner_missing: false,
        is_stale: false,
    };
    planner.set_groups(vec![group], true);
    let read = planner.next_reads().remove(0);
    assert_eq!(read.id, id);
    let page = json!({"kind": "group", "groupKey": "project:p", "nodeId": "b", "filter": "all", "limit": 100, "before": null});
    assert_eq!(parsed(&read.project_page_json), page);
    assert_eq!(planner.group_states()[0].state, FfiFillState::Reading);
    assert_eq!(
        planner.finish_read(read.token, vec!["t1".into()], Some("c".into()), Some(4)),
        None
    );
    let read = planner.next_reads().remove(0);
    planner.fail_read(read.token);
    assert!(planner.status().has_failed);
    planner.retry();
    let read = planner.next_reads().remove(0);
    let filled = planner
        .finish_read(read.token, vec!["t2".into()], None, None)
        .expect("the end");
    assert_eq!(
        (filled.id, filled.thread_ids),
        (id, vec!["t1".to_owned(), "t2".to_owned()])
    );
    assert!(planner.status().is_complete);
    planner.restart_machine("h".into(), Some("b".into()));
    planner.load_more(vec![]);
    assert!(!planner.status().is_complete);
    planner.restart_host("h".into());
    assert_eq!(planner.next_reads().len(), 1);
}

#[test]
fn order_of_threads() {
    let thread = |id: &str, created: i64, updated: i64| FfiOrderedThread {
        id: id.into(),
        created_ms: Some(created),
        updated_ms: Some(updated),
    };
    let threads = vec![thread("a", 1, 9), thread("b", 5, 6), thread("c", 3, 7)];
    assert_eq!(
        order_threads(threads.clone(), FfiThreadOrder::LastActivity),
        [0, 2, 1]
    );
    assert_eq!(order_threads(threads, FfiThreadOrder::Created), [1, 2, 0]);
}
