use goat2_contracts::{ThreadId, TurnItem, TurnItemBody, TurnItemStatus, UsageWindowKind};
use goat2_engine_api::EngineEvent;
use serde_json::{Value, json};

use super::super::Translator;
use super::{MAX_KNOWN, MAX_LISTED};

const SECRET: &str = "sk-live-0123456789abcdef";

fn translator() -> Translator {
    Translator::new(ThreadId::from("t"), "s".into(), "omo", "omo".into())
        .with_secrets([SECRET.to_owned()])
}

fn task(id: &str, status: &str, more: Value) -> Value {
    let mut task = json!({"task_id":id,"status":status,"task_summary":format!("Look at {id}"),"description":format!("Read {id} whole"),"agent_type":"explore","model":"p/child"});
    let fields = task.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    task
}

fn tasks(tasks: &[Value]) -> Value {
    json!({"type":"extension_event","name":"omo.task.updated","data":{"parent_session_id":"s","tasks":tasks}})
}

fn graphs(runs: &[Value]) -> Value {
    json!({"type":"extension_event","name":"omo.dag.updated","data":{"parent_session_id":"s","runs":runs}})
}

/// Each event as id, status and whether it is the finished row.
fn seen(events: &[EngineEvent]) -> Vec<(String, TurnItemStatus, bool)> {
    let read = |event: &EngineEvent| match event {
        EngineEvent::SubagentUpdate {
            subagent_id,
            status,
            ..
        } => (subagent_id.clone(), status.clone(), false),
        EngineEvent::ItemCompleted { item, .. } => {
            let TurnItemBody::Subagent { subagent_id, .. } = &item.body else {
                panic!("{item:?}")
            };
            (subagent_id.clone(), item.status.clone(), true)
        }
        other => panic!("{other:?}"),
    };
    events.iter().map(read).collect()
}

fn rows(events: &[EngineEvent]) -> Vec<(&str, &TurnItem)> {
    let mut rows = Vec::new();
    for event in events {
        if let EngineEvent::ItemCompleted { turn_id, item, .. } = event {
            rows.push((turn_id.as_str(), &**item));
        }
    }
    rows
}

#[test]
fn a_task_is_live_until_its_end_and_finishes_once_under_the_turn_that_started_it() {
    use TurnItemStatus::{Completed, Pending, Running, Waiting};
    let mut omo = translator();
    let a = |status: &str, more: Value| tasks(&[task("a", status, more)]);
    let live = json!({"live_progress":{"last_assistant_line":format!("using {SECRET}"),"current_tool":"grep","tool_calls":3,"total_tokens":70}});
    let mut events = Vec::new();
    for (record, turn) in [
        (tasks(&[]), "one"),
        (a("pending", json!({})), "one"),
        (a("running", live.clone()), "one"),
        // The same again says nothing.
        (a("running", live), "two"),
        (
            a("running", json!({"awaiting_input":{"reason":"question"}})),
            "two",
        ),
        (
            a(
                "completed",
                json!({"final_response":format!("done with {SECRET}"),"run_stats":{"runtime_ms":1200,"total_tokens":90,"tool_calls":4}}),
            ),
            "two",
        ),
        (
            a("completed", json!({"final_response":"done, told again"})),
            "two",
        ),
    ] {
        events.extend(omo.omo_event(&record, Some(turn)));
    }
    let a = |status, row| ("a".to_owned(), status, row);
    assert_eq!(
        seen(&events),
        [
            a(Pending, false),
            a(Running, false),
            a(Waiting, false),
            a(Completed, false),
            a(Completed, true)
        ]
    );
    let EngineEvent::SubagentUpdate {
        turn_id,
        title,
        progress,
        detail,
        ..
    } = &events[1]
    else {
        unreachable!()
    };
    assert_eq!(turn_id.as_deref(), Some("one"));
    assert_eq!(title.as_deref(), Some("Look at a"));
    assert!(progress.as_ref().unwrap().starts_with("using "));
    let detail = detail.as_ref().unwrap();
    assert_eq!(
        (
            detail.last_tool_name.as_deref(),
            detail.tokens,
            detail.tool_calls
        ),
        (Some("grep"), Some(70), Some(3))
    );
    let (turn, item) = rows(&events)[0];
    assert_eq!(turn, "one");
    let TurnItemBody::Subagent {
        prompt,
        result,
        model,
        duration_ms,
        ..
    } = &item.body
    else {
        unreachable!()
    };
    assert_eq!(prompt, "Read a whole");
    assert!(result.as_ref().unwrap().starts_with("done with "));
    assert_eq!(
        (model.as_deref(), *duration_ms),
        (Some("p/child"), Some(1200))
    );
    assert!(!format!("{events:?}").contains(SECRET));
}

#[test]
fn work_that_ended_before_the_session_is_not_told_and_work_that_ends_between_two_sets_is() {
    use TurnItemStatus::{Completed, Failed, Running};
    let mut omo = translator();
    let old = task("old", "completed", json!({}));
    let on = task("on", "running", json!({}));
    let first = omo.omo_event(&tasks(&[old.clone(), on.clone()]), None);
    assert_eq!(seen(&first), [("on".into(), Running, false)]);
    let quick = task(
        "quick",
        "error",
        json!({"error_message":"provider said: boom"}),
    );
    let later = omo.omo_event(&tasks(&[old, on, quick]), Some("one"));
    assert_eq!(
        seen(&later),
        [
            ("quick".into(), Failed, false),
            ("quick".into(), Failed, true)
        ]
    );
    assert!(!format!("{later:?}").contains("boom"), "{later:?}");
    // No turn was known when it started: its end is live only.
    let end = omo.omo_event(&tasks(&[task("on", "completed", json!({}))]), Some("one"));
    assert_eq!(seen(&end), [("on".into(), Completed, false)]);
}

#[test]
fn a_finished_task_that_runs_again_gets_a_row_of_its_own() {
    let mut omo = translator();
    let mut events = Vec::new();
    for (status, turn) in [
        ("running", "one"),
        ("completed", "one"),
        ("running", "two"),
        ("cancelled", "two"),
    ] {
        events.extend(omo.omo_event(&tasks(&[task("a", status, json!({}))]), Some(turn)));
    }
    let rows = rows(&events);
    assert_eq!(
        rows.iter().map(|(turn, _)| *turn).collect::<Vec<_>>(),
        ["one", "two"]
    );
    assert_ne!(rows[0].1.id, rows[1].1.id);
    assert_eq!(rows[1].1.status, TurnItemStatus::Cancelled);
}

#[test]
fn a_graph_is_a_workflow_with_its_waves_and_owns_its_tasks() {
    let mut omo = translator();
    let node = |id: &str, state: &str, more: Value| {
        let mut node = json!({"id":id,"label":format!("Step {id}"),"prompt":"p","depends_on":[],"state":state,"attempt":1});
        (node.as_object_mut().unwrap()).extend(more.as_object().unwrap().clone());
        node
    };
    let run = |status: &str, last: &str| {
        json!({"run_id":"g","run_key":"k","name":"Ship","status":status,"nodes":[
            node("a", "completed", json!({"task_id":"ta"})),
            node("b", last, json!({"task_id":"tb","last_error":{"code":"x","message":"provider said: boom"}})),
            node("c", "skipped", json!({})),
        ],"waves":[{"index":0,"node_ids":["a"]},{"index":1,"node_ids":["b","c"]}]})
    };
    let mut events = omo.omo_event(&graphs(&[run("running", "running")]), Some("one"));
    events.extend(omo.omo_event(&tasks(&[task("tb", "running", json!({}))]), Some("one")));
    let EngineEvent::SubagentUpdate { detail, .. } = &events[1] else {
        unreachable!()
    };
    let parent = detail.as_ref().unwrap().parent_task_id.as_deref();
    assert_eq!(parent, Some("g"));
    assert_eq!(omo.running_omo_work("tb"), Some(true));
    assert_eq!(omo.running_omo_work("g"), Some(false));
    let end = omo.omo_event(&graphs(&[run("failed", "failed")]), Some("two"));
    let (turn, item) = rows(&end)[0];
    assert_eq!((turn, &item.status), ("one", &TurnItemStatus::Failed));
    let TurnItemBody::Subagent {
        workflow: Some(run),
        ..
    } = &item.body
    else {
        panic!("{item:?}")
    };
    let shown = serde_json::to_value(run).unwrap();
    assert_eq!(
        (&shown["workflowName"], &shown["status"]),
        (&json!("Ship"), &json!("failed"))
    );
    let phases = shown["phases"].as_array().unwrap();
    assert_eq!(phases[1]["title"], "Wave 2");
    assert_eq!(
        (
            &phases[1]["counts"]["total"],
            &phases[1]["counts"]["failed"]
        ),
        (&json!(2), &json!(1))
    );
    let agents = shown["agents"].as_array().unwrap();
    let states: Vec<_> = agents.iter().map(|agent| &agent["state"]).collect();
    assert_eq!(states, ["failed", "completed", "stopped"]);
    assert_eq!(
        (&agents[0]["agentId"], &agents[0]["label"]),
        (&json!("tb"), &json!("Step b"))
    );
    assert!(agents[0]["error"].is_string() && !format!("{end:?}").contains("boom"));
    assert_eq!(omo.running_omo_work("g"), None);
}

#[test]
fn the_end_of_the_process_settles_what_still_ran() {
    use TurnItemStatus::Interrupted;
    let mut omo = translator();
    let both = tasks(&[
        task("a", "running", json!({})),
        task("b", "completed", json!({})),
    ]);
    omo.omo_event(&both, Some("one"));
    assert_eq!(
        seen(&omo.end_omo_work()),
        [
            ("a".into(), Interrupted, false),
            ("a".into(), Interrupted, true)
        ]
    );
    assert!(omo.end_omo_work().is_empty());
}

#[test]
fn work_that_leaves_the_set_is_over_unless_the_set_was_cut() {
    use TurnItemStatus::{Interrupted, Running};
    let mut omo = translator();
    omo.omo_event(&tasks(&[]), Some("one"));
    let (a, b) = (
        task("a", "running", json!({})),
        task("b", "running", json!({})),
    );
    omo.omo_event(&tasks(&[a.clone(), b.clone()]), Some("one"));
    // Cut by the engine, or listed in a way this version cannot read: nothing is known of it.
    let mut part = tasks(std::slice::from_ref(&a));
    part["data"]["truncated_tasks"] = json!(1);
    assert!(omo.omo_event(&part, Some("one")).is_empty());
    let unread = task("b", "later-status", json!({}));
    assert!(
        omo.omo_event(&tasks(&[a.clone(), unread]), Some("one"))
            .is_empty()
    );

    let gone = omo.omo_event(&tasks(std::slice::from_ref(&a)), Some("two"));
    let over = |last| ("b".to_owned(), Interrupted, last);
    assert_eq!(seen(&gone), [over(false), over(true)]);
    assert_eq!(rows(&gone)[0].0, "one");
    assert_eq!(omo.running_omo_work("b"), None);
    assert!(
        omo.omo_event(&tasks(std::slice::from_ref(&a)), Some("two"))
            .is_empty()
    );
    // It is listed again: a new run.
    let back = omo.omo_event(&tasks(&[a, b]), Some("two"));
    assert_eq!(seen(&back), [("b".to_owned(), Running, false)]);

    let run = json!({"run_id":"g","status":"running","name":"Ship","waves":[],"nodes":[]});
    omo.omo_event(&graphs(&[run]), Some("two"));
    let gone = omo.omo_event(&graphs(&[]), Some("two"));
    let shown = seen(&gone);
    assert_eq!(shown.last(), Some(&("g".to_owned(), Interrupted, true)));
}

#[test]
fn unreadable_entries_are_left_out_and_ended_ones_are_forgotten() {
    let mut omo = translator();
    for record in [
        json!({"type":"extension_event","name":"omo.task.updated"}),
        json!({"type":"extension_event","name":"omo.dag.updated","data":{"runs":7}}),
        json!({"type":"extension_event","name":"omo.memory","data":{"tasks":[task("x", "running", json!({}))]}}),
        tasks(&[
            json!({"task_id":"","status":"running"}),
            json!(3),
            task("n", "new", json!({})),
        ]),
    ] {
        assert!(omo.omo_event(&record, Some("one")).is_empty(), "{record}");
    }
    omo.omo_event(&tasks(&[]), Some("one"));
    for round in 0..8 {
        let batch: Vec<Value> = (0..MAX_LISTED)
            .map(|n| task(&format!("{round}-{n}"), "completed", json!({})))
            .collect();
        let told = omo.omo_event(&tasks(&batch), Some("one"));
        assert_eq!(rows(&told).len(), MAX_LISTED);
        assert!(omo.omo.tasks.len() <= MAX_KNOWN);
    }
}

#[test]
fn a_cut_set_tells_no_old_end_and_never_fills_the_memory() {
    let cut = |entries: &[Value]| {
        let mut set = tasks(entries);
        set["data"]["truncated_tasks"] = json!(3);
        set
    };
    let old = task("old", "completed", json!({}));
    let mut omo = translator();
    // Left out of the first set, listed by the next: it can have ended long ago.
    assert!(omo.omo_event(&cut(&[]), Some("one")).is_empty());
    assert!(omo.omo_event(&tasks(&[old]), Some("one")).is_empty());

    for round in 0..8 {
        let batch: Vec<Value> = (0..MAX_LISTED)
            .map(|n| task(&format!("{round}-{n}"), "running", json!({})))
            .collect();
        let told = omo.omo_event(&cut(&batch), Some("one"));
        assert!(omo.omo.tasks.len() <= MAX_KNOWN, "{round}");
        // What is no longer followed is shown as ended.
        assert_eq!(rows(&told).is_empty(), round < 4, "{round}");
    }
    assert_eq!(omo.running_omo_work("0-0"), None);
    assert_eq!(omo.running_omo_work("7-0"), Some(true));
}

#[test]
fn limits_are_those_of_the_models_provider_and_say_when_a_used_up_one_ends() {
    let mut omo = translator();
    let limits = |provider: &str, used: f64| {
        json!({"type":"subscription_limits","provider":provider,"account":"work","reportedAt":"2026-12-27T00:00:00.000Z","windows":[
            {"id":"w:5h","label":"5h","windowMinutes":300,"usedPercent":used,"resetsAt":"2026-12-27T05:00:00.000Z"},
            {"id":"w:7d","label":"7d","windowMinutes":10080,"usedPercent":12},
            {"id":"broken","label":"x"},
        ]})
    };
    assert_eq!(
        omo.omo_limits(&limits("claude", 40.0)),
        None,
        "no model yet"
    );
    omo.set_model(&json!({"provider":"claude","id":"m"}));
    assert!(omo.omo_usage().is_some());
    let Some(EngineEvent::ProviderUsage { usage }) = omo.omo_limits(&limits("claude", 130.0))
    else {
        panic!("no usage");
    };
    assert_eq!(usage.provider_instance_id.as_str(), "omo");
    assert_eq!(usage.account_id.as_deref(), Some("work"));
    let windows: Vec<_> = (usage.windows.iter())
        .map(|window| (window.kind.clone(), window.used_percent))
        .collect();
    assert_eq!(
        windows,
        [
            (UsageWindowKind::Session, 100.0),
            (UsageWindowKind::Weekly, 12.0)
        ]
    );
    assert_eq!(
        omo.omo_reset_at().as_deref(),
        Some("2026-12-27T05:00:00.000Z")
    );
    assert_eq!(
        omo.omo_limits(&json!({"provider":"claude","windows":[]})),
        None
    );
    omo.set_model(&json!({"provider":"other","id":"m"}));
    assert_eq!((omo.omo_usage(), omo.omo_reset_at()), (None, None));
    assert_eq!(omo.omo_limits(&limits("claude", 1.0)), None);
}
