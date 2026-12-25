use super::*;
use serde_json::{Value, json};

fn card(id: &str, at: u32, patch: Value) -> ThreadCard {
    let mut value = json!({
        "id": id, "kind": "worker", "title": id, "projectId": null, "botId": null, "parent": null,
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access", "cwd": "/repo"
        },
        "status": "idle", "needsYou": null, "latestAnswerExcerpt": "", "followUpMode": "steer", "engineRef": null, "archivedAt": null,
        "createdAt": format!("2026-12-01T00:00:{at:02}Z"),
        "updatedAt": "2026-12-01T01:00:00Z", "latestRunCompletedAt": "2026-12-01T01:00:00Z",
        "children": { "running": 0, "total": 0 }, "epoch": "e", "appliedSeq": 1, "cardSeq": 1
    });
    for (key, field) in patch.as_object().unwrap() {
        value[key] = field.clone();
    }
    serde_json::from_value(value).unwrap()
}

fn child(id: &str, parent: &str, at: u32) -> ThreadCard {
    card(
        id,
        at,
        json!({ "parent": { "threadId": parent, "byItemId": "item" } }),
    )
}

fn launched(id: &str, by: &str, at: u32, patch: Value) -> ThreadCard {
    let mut patch = patch;
    patch["kind"] = json!("user");
    patch["launchedBy"] = json!({
        "kind": "launch", "threadId": by, "environmentId": null,
        "environmentLabel": null, "threadTitle": null
    });
    card(id, at, patch)
}

fn ids(rows: &[Below]) -> Vec<&str> {
    rows.iter().map(|r| r.card.id.as_str()).collect()
}

fn under(root: &str, cards: Vec<ThreadCard>) -> Vec<Below> {
    below(&ThreadId::from(root), cards, |_| None)
}

#[test]
fn children_come_before_their_parents_and_nothing_else_is_listed() {
    let cards = vec![
        card("root", 0, json!({ "kind": "user" })),
        child("a", "root", 1),
        child("a1", "a", 2),
        child("a1x", "a1", 3),
        launched("b", "root", 4, json!({})),
        child("other", "elsewhere", 5),
        card("alone", 6, json!({})),
    ];
    let rows = under("root", cards);
    assert_eq!(ids(&rows), ["a1x", "a1", "a", "b"]);
    assert_eq!(rows[0].parent.as_str(), "a1");
}

#[test]
fn a_cycle_and_a_deep_chain_end() {
    let looped = vec![child("a", "b", 1), child("b", "a", 2), child("c", "a", 3)];
    let mut found = ids(&under("a", looped)).join(" ");
    found.push(' ');
    assert_eq!(found.matches("b ").count(), 1);
    assert!(!found.contains("a "), "the named thread is never listed");

    let chain = (1..20_000)
        .map(|n| child(&format!("t{n}"), &format!("t{}", n - 1), 0))
        .collect();
    let rows = under("t0", chain);
    assert_eq!(rows.len(), 19_999);
    assert_eq!(rows[0].card.id.as_str(), "t19999");
}

#[test]
fn a_thread_a_person_moved_away_stays_with_everything_it_owns() {
    let cards = vec![
        launched("top", "root", 1, json!({ "organizedParentThreadId": null })),
        child("tops-worker", "top", 2),
        launched(
            "other",
            "root",
            3,
            json!({ "organizedParentThreadId": "x" }),
        ),
        launched(
            "back",
            "root",
            4,
            json!({ "organizedParentThreadId": "root" }),
        ),
    ];
    let rows = under("root", cards);
    assert_eq!(ids(&rows), ["top", "other", "back"]);
    let why = |row: &Below| keep_reason(row, Live::default());
    assert_eq!(why(&rows[0]), Some(Why::MovedElsewhere));
    assert_eq!(why(&rows[1]), Some(Why::MovedElsewhere));
    assert_eq!(why(&rows[2]), None);
}

#[test]
fn a_launch_only_the_host_recorded_is_found_too() {
    let rows = below(
        &ThreadId::from("root"),
        vec![card("old", 1, json!({ "kind": "user" }))],
        |card| (card.id.as_str() == "old").then(|| ThreadId::from("root")),
    );
    assert_eq!(ids(&rows), ["old"]);
}

#[test]
fn each_unfinished_or_wanted_thread_names_its_reason() {
    let why = |patch: Value, live: Live| {
        let mut patch = patch;
        patch["parent"] = json!({ "threadId": "root", "byItemId": "item" });
        let rows = under("root", vec![card("t", 1, patch)]);
        keep_reason(&rows[0], live)
    };
    let idle = Live::default();
    assert_eq!(why(json!({}), idle), None);
    assert_eq!(why(json!({ "status": "failed" }), idle), None);
    for (patch, expected) in [
        (
            json!({ "status": "running", "activeRunId": "run" }),
            Why::Running,
        ),
        (json!({ "status": "paused_by_a_newer_host" }), Why::Running),
        (json!({ "status": "queued" }), Why::Queued),
        (json!({ "openAsks": 1 }), Why::NeedsYou),
        (json!({ "openResends": 1 }), Why::NeedsYou),
        (json!({ "pinnedAt": "2026-12-01T00:00:00Z" }), Why::Pinned),
        (json!({ "latestRunCompletedAt": null }), Why::NeverFinished),
        (json!({ "kind": "bot", "botId": "bot_1" }), Why::Bot),
    ] {
        assert_eq!(why(patch.clone(), idle), Some(expected.clone()), "{patch}");
    }
    for (live, expected) in [
        (Live { busy: true, ..idle }, Why::Running),
        (
            Live {
                queue_held: true,
                ..idle
            },
            Why::Queued,
        ),
        (
            Live {
                subagents: true,
                ..idle
            },
            Why::BackgroundWork,
        ),
        (
            Live {
                background_processes: true,
                ..idle
            },
            Why::BackgroundWork,
        ),
    ] {
        assert_eq!(why(json!({}), live), Some(expected.clone()), "{live:?}");
    }
}

#[test]
fn a_kept_thread_keeps_every_thread_above_it_but_no_sibling() {
    let cards = vec![
        child("a", "root", 1),
        child("a1", "a", 2),
        child("a1x", "a1", 3),
        child("a2", "a", 4),
    ];
    let rows = under("root", cards);
    let mut kept = BTreeMap::from([(ThreadId::from("a1x"), Why::Running)]);
    keep_ancestors(&rows, &mut kept);
    assert_eq!(kept.get(&ThreadId::from("a1")), Some(&Why::HasKeptChild));
    assert_eq!(kept.get(&ThreadId::from("a")), Some(&Why::HasKeptChild));
    assert_eq!(kept.get(&ThreadId::from("a2")), None);
}
