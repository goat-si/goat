use super::{Redials, Resume, STREAM_STABLE, launched_machines};
use goat2_contracts::ClientFrame;
use serde_json::json;
use std::time::Duration;

fn subscribe(after: serde_json::Value) -> ClientFrame {
    serde_json::from_value(
        json!({"type": "subscribe_thread", "subId": "s", "threadId": "t", "after": after}),
    )
    .unwrap()
}

fn after(resume: &Resume, original: &ClientFrame) -> serde_json::Value {
    serde_json::to_value(resume.frame(original)).unwrap()["after"].clone()
}

#[test]
fn streams_that_drop_soon_after_catching_up_are_redialed_ever_more_slowly() {
    let within = |wait: Option<Duration>, millis: u64| {
        let (wait, base) = (wait.expect("a re-dial"), Duration::from_millis(millis));
        assert!(
            wait >= base && wait <= base.mul_f64(1.25),
            "{wait:?} for {base:?}"
        );
    };
    let mut redials = Redials::default();
    for millis in [250, 500, 1_000, 2_000, 3_000, 3_000] {
        redials.caught_up(Duration::from_millis(100));
        within(redials.next_wait(), millis);
    }
    // The machine still has all its re-dials before it is reported offline.
    within(redials.next_wait(), 3_000);
    within(redials.next_wait(), 3_000);
    assert_eq!(redials.next_wait(), None);
    // A stream that served for a while starts over.
    redials.caught_up(STREAM_STABLE);
    for millis in [250, 1_000, 3_000] {
        within(redials.next_wait(), millis);
    }
    assert_eq!(redials.next_wait(), None);
}

#[test]
fn a_lost_subscription_resumes_after_the_last_line_relayed_in_the_owner_s_epoch() {
    // A fresh view: no cursor until the owner caught up; replay lines before that name no epoch.
    let fresh = subscribe(json!(null));
    let mut resume = Resume::new(&fresh);
    resume.note("thread_event", &json!({"line": {"seq": 4}}));
    assert_eq!(after(&resume, &fresh), json!(null));
    resume.note(
        "thread_caught_up",
        &json!({"cursor": {"epoch": "e1", "seq": 4}}),
    );
    resume.note("thread_event", &json!({"line": {"seq": 5}}));
    resume.note(
        "thread_event_batch",
        &json!({"lines": [{"seq": 7}, {"seq": 6}]}),
    );
    // Frames that carry no line leave it where it is.
    resume.note("text_append", &json!({"offset": 0, "text": "x"}));
    assert_eq!(after(&resume, &fresh), json!({"epoch": "e1", "seq": 7}));
    // A reset starts over without a cursor; the next catch-up names the new epoch.
    resume.note("thread_reset", &json!({}));
    assert_eq!(after(&resume, &fresh), json!(null));
    resume.note(
        "thread_caught_up",
        &json!({"cursor": {"epoch": "e2", "seq": 2}}),
    );
    assert_eq!(after(&resume, &fresh), json!({"epoch": "e2", "seq": 2}));

    // A view that subscribed with a cursor keeps it and moves on from it.
    let kept = subscribe(json!({"epoch": "e1", "seq": 10}));
    let mut resume = Resume::new(&kept);
    assert_eq!(after(&resume, &kept), json!({"epoch": "e1", "seq": 10}));
    resume.note("thread_event", &json!({"line": {"seq": 11}}));
    assert_eq!(after(&resume, &kept), json!({"epoch": "e1", "seq": 11}));
}

fn created(machine: serde_json::Value) -> serde_json::Value {
    json!({"type": "item.completed", "at": "2026-12-05T01:00:00Z", "item": {"type": "thread_created", "targetThreadId": "t", "targetMachine": machine}})
}

#[test]
fn reads_the_launched_machines_of_relayed_thread_events_only() {
    let c = json!({"nodeId": "device-c", "name": "cc-02"});
    let one = json!({"type": "thread_event", "line": created(c.clone())});
    let found = launched_machines(&one);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0.node_id, "device-c");
    assert_eq!(found[0].1, "2026-12-05T01:00:00Z");
    let batch = json!({"type": "thread_event_batch", "lines": [
        created(c.clone()),
        {"type": "item.completed", "item": {"type": "assistant_message"}},
        created(json!({"nodeId": "bad id with spaces", "name": "x"})),
        {"type": "thread.changed"},
        created(json!({"nodeId": "device-d", "name": "cc-08"})),
    ]});
    let nodes: Vec<String> = launched_machines(&batch)
        .into_iter()
        .map(|(m, _)| m.node_id)
        .collect();
    assert_eq!(nodes, ["device-c", "device-d"]);
    // A local launch's item names no machine; other frames carry no lines.
    assert!(launched_machines(&json!({"type": "thread_event", "line": {"type": "item.completed", "item": {"type": "thread_created"}}})).is_empty());
    assert!(launched_machines(&json!({"type": "thread_caught_up", "line": created(c)})).is_empty());
}
