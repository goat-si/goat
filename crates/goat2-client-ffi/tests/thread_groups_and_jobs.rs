//! Replays the vectors that also hold the Swift and Kotlin stand-ins for this library to the same rules.

use goat2_client_ffi::{
    ExternalJobsHandle, FfiGroupCounts, FfiGroupFilter, FfiGroupPageFilter, FfiGroupSummaryPart,
    FfiJobStatus, FfiJobThreadPlace, FfiSheetThread, FfiSheetThreadKey, GroupSheetHandle,
    JobSheetHandle, ThreadGroupsHandle, group_page_json, group_summary_parts,
    initial_cards_page_json, mark_group_read_params_json,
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
