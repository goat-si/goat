//! C5-8 native agent history: the store's fold rules, the bound, and where the history lives
//! (card.json and checkpoints, never the startup index; restored on first touch).

mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::fold;
use serde_json::json;

fn agent(run: &str, item_id: &str, sub: &str, status: &str, prompt: &str) -> LogEvent {
    item(
        run,
        item_id,
        json!({
            "type": "subagent", "subagentId": sub, "origin": "provider_native", "driver": "codex",
            "providerInstanceId": "codex", "childThreadId": null, "prompt": prompt, "result": null,
            "status": status, "title": format!("title {sub}"),
        }),
    )
}

fn native(
    store: &goat2_thread_store::Store,
    id: &str,
) -> (Vec<NativeAgentSummary>, u32, Option<u64>) {
    let f = store.fold(&tid(id)).unwrap().unwrap();
    (
        f.native_agents,
        f.native_agents_truncated,
        f.native_agents_from,
    )
}

fn line(seq: u64, event: LogEvent) -> LogLine {
    LogLine {
        v: LOG_FORMAT_VERSION,
        seq,
        at: "2026-11-30T00:00:00Z".into(),
        event,
    }
}

#[test]
fn native_agents_follow_their_items_and_survive_restart_from_card_json_or_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let long = "p".repeat(300);
    let expected;
    {
        let (store, _) = open(dir.path());
        let t = tid("t");
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i1", "x"),
                    started("r1", &["i1"]),
                    accepted("r1"),
                    agent("r1", "it1", "a1", "completed", &long),
                    agent("r1", "it2", "a2", "completed", "two"),
                    finished("r1", RunOutcome::Completed),
                ],
            )
            .unwrap();
        // A late item after run.finished updates its entry; a later run takes it over.
        store
            .append(&t, vec![agent("r1", "it3", "a2", "failed", "two")])
            .unwrap();
        store
            .append(
                &t,
                vec![
                    input("i2", "y"),
                    started("r2", &["i2"]),
                    accepted("r2"),
                    agent("r2", "it4", "a1", "completed", "again"),
                ],
            )
            .unwrap();
        let (agents, truncated, from) = native(&store, "t");
        assert_eq!((truncated, from), (0, Some(1)));
        assert_eq!(agents.len(), 2);
        let a1 = agents.iter().find(|a| a.subagent_id == "a1").unwrap();
        let a2 = agents.iter().find(|a| a.subagent_id == "a2").unwrap();
        assert_eq!(a1.driver, EngineDriver::Codex);
        assert_eq!(a1.run_id, RunId::new("r2"));
        assert_eq!(a1.task.as_deref(), Some("again"));
        assert!(a1.first_seq < a2.first_seq && a1.last_seq > a2.last_seq);
        assert_eq!(a2.status, TurnItemStatus::Failed);
        assert_eq!(a2.run_id, RunId::new("r1"));
        assert_eq!(a1.title.as_deref(), Some("title a1"));
        assert!(a1.model.is_none());
        // C5-10: the latest item moves with lastSeq; the creating item stays.
        assert_eq!(a1.item_id, Some(ItemId::new("it4")));
        assert_eq!(a1.first_item_id, Some(ItemId::new("it1")));
        assert_eq!(a2.item_id, Some(ItemId::new("it3")));
        assert_eq!(a2.first_item_id, Some(ItemId::new("it2")));
        let first_a1 = a1.first_seq;
        store
            .append(&t, vec![finished("r2", RunOutcome::Completed)])
            .unwrap();
        expected = store.fold(&t).unwrap().unwrap();
        assert_eq!(
            expected
                .native_agents
                .iter()
                .find(|a| a.subagent_id == "a1")
                .unwrap()
                .first_seq,
            first_a1
        );
        let (_, replayed) = replay(dir.path(), "t");
        assert_eq!(replayed, expected, "replay agrees with the live fold");
    }
    // card.json carries the history; the startup index row does not.
    let card_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/t/card.json")).unwrap())
            .unwrap();
    assert_eq!(
        card_json["fold"]["nativeAgents"].as_array().unwrap().len(),
        2
    );
    let conn = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    let doc: String = conn
        .query_row("SELECT doc FROM cards WHERE id = ?1", ["t"], |row| {
            row.get(0)
        })
        .unwrap();
    drop(conn);
    let row: serde_json::Value = serde_json::from_str(&doc).unwrap();
    assert!(row["fold"].get("nativeAgents").is_none(), "{doc}");
    assert!(row["fold"].get("nativeAgentsFrom").is_none(), "{doc}");
    // A clean open reads no log and still hands out the whole history on first touch.
    {
        let (store, report) = open(dir.path());
        assert_eq!(report.logs_opened, 0);
        assert_eq!(store.fold(&tid("t")).unwrap().unwrap(), expected);
        // Lines folded after the restore keep first seqs (the history was in place first).
        store
            .append(
                &tid("t"),
                vec![
                    input("i3", "z"),
                    started("r3", &["i3"]),
                    accepted("r3"),
                    agent("r3", "it5", "a2", "completed", "three"),
                ],
            )
            .unwrap();
        let (agents, _, from) = native(&store, "t");
        assert_eq!(from, Some(1));
        let a2 = agents.iter().find(|a| a.subagent_id == "a2").unwrap();
        let old = expected
            .native_agents
            .iter()
            .find(|a| a.subagent_id == "a2")
            .unwrap();
        assert_eq!(a2.first_seq, old.first_seq);
        assert_eq!(a2.run_id, RunId::new("r3"));
    }
    let live = {
        let (store, _) = open(dir.path());
        store.fold(&tid("t")).unwrap().unwrap()
    };
    // Without card.json the row alone cannot restore the history: the log is replayed.
    std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
    let (store, _) = open(dir.path());
    assert_eq!(store.fold(&tid("t")).unwrap().unwrap(), live);
    assert_eq!(live, replay(dir.path(), "t").1);
}

#[test]
fn only_the_newest_256_are_kept_and_evictions_are_counted() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let mut batch = vec![input("i1", "x"), started("r1", &["i1"]), accepted("r1")];
    for n in 0..260 {
        batch.push(agent(
            "r1",
            &format!("it{n}"),
            &format!("a{n}"),
            "completed",
            "x",
        ));
    }
    store.append(&t, batch).unwrap();
    // Touching the oldest kept one makes it the newest: the next eviction skips it.
    store
        .append(
            &t,
            vec![
                agent("r1", "again", "a4", "completed", "x"),
                agent("r1", "new", "z", "completed", "x"),
            ],
        )
        .unwrap();
    let (agents, truncated, _) = native(&store, "t");
    assert_eq!(agents.len(), 256);
    assert_eq!(truncated, 5);
    let ids: std::collections::HashSet<_> = agents.iter().map(|a| a.subagent_id.as_str()).collect();
    for gone in ["a0", "a1", "a2", "a3", "a5"] {
        assert!(!ids.contains(gone), "{gone} kept");
    }
    assert!(ids.contains("a4") && ids.contains("z") && ids.contains("a259"));
    // The bounded history still round-trips through card.json and a restart.
    store
        .append(&t, vec![finished("r1", RunOutcome::Completed)])
        .unwrap();
    let before = store.fold(&t).unwrap().unwrap();
    drop(store);
    let (store, _) = open(dir.path());
    assert!(
        store.fold(&t).unwrap().unwrap() == before,
        "history changed across a restart"
    );
}

/// Fold-level rules the store's append validation cannot reach (it only takes finished items).
#[test]
fn run_end_interrupts_unfinished_agents_and_old_folds_start_tracking_at_their_next_line() {
    let mut card = fold::initial(
        &tid("t"),
        &created("t", "/w"),
        &Epoch::new("e"),
        1,
        "2026-11-30T00:00:00Z",
    )
    .0;
    // An older build's fold: no native history tracked.
    let mut f = Fold::default();
    fold::apply(&mut card, &mut f, &line(7, started("r1", &[])));
    assert_eq!(f.native_agents_from, Some(7));
    fold::apply(
        &mut card,
        &mut f,
        &line(8, agent("r1", "x1", "run", "running", "a")),
    );
    fold::apply(
        &mut card,
        &mut f,
        &line(9, agent("r1", "x2", "done", "completed", "b")),
    );
    fold::apply(
        &mut card,
        &mut f,
        &line(10, agent("r9", "x3", "other", "running", "c")),
    );
    // Not native-trackable: an unknown driver slug with no matching engine ref, an empty id.
    fold::apply(
        &mut card,
        &mut f,
        &line(
            11,
            item(
                "r1",
                "x4",
                json!({"type": "subagent", "subagentId": "acp", "origin": "provider_native", "driver": "acpRegistry", "providerInstanceId": "r", "childThreadId": null, "prompt": "p", "result": null}),
            ),
        ),
    );
    fold::apply(
        &mut card,
        &mut f,
        &line(12, agent("r1", "x5", "", "completed", "e")),
    );
    fold::apply(
        &mut card,
        &mut f,
        &line(13, finished("r1", RunOutcome::Interrupted)),
    );
    let status = |id: &str| {
        f.native_agents
            .iter()
            .find(|a| a.subagent_id == id)
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(status("run"), TurnItemStatus::Interrupted);
    assert_eq!(status("done"), TurnItemStatus::Completed);
    assert_eq!(
        status("other"),
        TurnItemStatus::Running,
        "another run's agent is untouched"
    );
    assert_eq!(f.native_agents.len(), 3);
    // With the thread's engine ref an ACP registry slug resolves to that driver.
    card.engine_ref = Some(EngineRef {
        driver: EngineDriver::AcpRegistry {
            agent_id: "kimi".into(),
        },
        id: "s".into(),
    });
    fold::apply(
        &mut card,
        &mut f,
        &line(
            14,
            item(
                "r2",
                "x6",
                json!({"type": "subagent", "subagentId": "acp", "origin": "provider_native", "driver": "acpRegistry", "providerInstanceId": "r", "childThreadId": null, "prompt": "p", "result": null}),
            ),
        ),
    );
    let acp = f
        .native_agents
        .iter()
        .find(|a| a.subagent_id == "acp")
        .unwrap();
    assert_eq!(
        acp.driver,
        EngineDriver::AcpRegistry {
            agent_id: "kimi".into()
        }
    );
}

/// Review cc-03 P2: an append can be the first touch after a restart. It must fold onto the restored
/// history, and card.json that does not hold exactly the row's state (other id, other epoch, other
/// appliedSeq) must not be used for the restore: the log is replayed instead.
#[test]
fn an_append_as_first_touch_folds_onto_the_restored_history() {
    for case in ["matching", "applied_seq", "id", "epoch"] {
        let dir = tempfile::tempdir().unwrap();
        let before = {
            let (store, _) = open(dir.path());
            let t = tid("t");
            store
                .create_thread(Some(t.clone()), created("t", "/w"))
                .unwrap();
            store
                .append(
                    &t,
                    vec![
                        input("i1", "x"),
                        started("r1", &["i1"]),
                        accepted("r1"),
                        agent("r1", "it1", "a1", "completed", "one"),
                        agent("r1", "it2", "a2", "completed", "two"),
                        finished("r1", RunOutcome::Completed),
                    ],
                )
                .unwrap();
            store.fold(&t).unwrap().unwrap()
        };
        let path = dir.path().join("threads/t/card.json");
        if case != "matching" {
            // A card.json the restore must refuse, with its history blanked so a wrong use shows.
            let mut doc: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            doc["fold"].as_object_mut().unwrap().remove("nativeAgents");
            match case {
                "applied_seq" => {
                    let seq = doc["card"]["appliedSeq"].as_u64().unwrap();
                    doc["card"]["appliedSeq"] = json!(seq - 1);
                }
                "id" => doc["card"]["id"] = json!("other"),
                _ => doc["card"]["epoch"] = json!("another-epoch"),
            }
            std::fs::write(&path, doc.to_string()).unwrap();
        }
        let (store, _) = open(dir.path());
        store
            .append(&tid("t"), vec![agent("r1", "late", "a1", "failed", "one")])
            .unwrap();
        let fold = store.fold(&tid("t")).unwrap().unwrap();
        assert_eq!(fold.native_agents.len(), 2, "{case}");
        assert_eq!(fold.native_agents_from, Some(1), "{case}");
        let a1 = fold
            .native_agents
            .iter()
            .find(|a| a.subagent_id == "a1")
            .unwrap();
        let old = before
            .native_agents
            .iter()
            .find(|a| a.subagent_id == "a1")
            .unwrap();
        assert_eq!(a1.first_seq, old.first_seq, "{case}");
        assert_eq!(a1.status, TurnItemStatus::Failed, "{case}");
        assert!(
            fold == replay(dir.path(), "t").1,
            "{case}: live and replay differ"
        );
        drop(store);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written["fold"]["nativeAgents"].as_array().map(Vec::len),
            Some(2),
            "{case}"
        );
        assert_eq!(written["card"]["id"], "t", "{case}");
    }
}

// C5-13: itemOrdinal follows the latest updating item (insert and update), and is set even when
// that item's id is too long for the contract and left out.
#[test]
fn native_agent_ordinal_follows_the_latest_item_even_without_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    let with_ordinal = |id: &str, ordinal: u32, status: &str| {
        let LogEvent::ItemCompleted(mut e) = agent("r1", id, "a1", status, "task") else {
            unreachable!()
        };
        e.item.ordinal = ordinal;
        LogEvent::ItemCompleted(e)
    };
    store
        .append(
            &t,
            vec![
                input("i1", "x"),
                started("r1", &["i1"]),
                accepted("r1"),
                with_ordinal("it1", 4, "completed"),
            ],
        )
        .unwrap();
    let (agents, _, _) = native(&store, "t");
    assert_eq!(agents[0].item_ordinal, Some(4));
    let long_id = "i".repeat(257);
    store
        .append(&t, vec![with_ordinal(&long_id, 9, "failed")])
        .unwrap();
    let (agents, _, _) = native(&store, "t");
    assert_eq!(
        agents[0].item_id, None,
        "an id over 256 UTF-16 units is left out"
    );
    assert_eq!(agents[0].item_ordinal, Some(9), "the ordinal is still set");
    assert_eq!(agents[0].first_item_id, Some(ItemId::new("it1")));
    let (_, replayed) = replay(dir.path(), "t");
    assert_eq!(replayed, store.fold(&t).unwrap().unwrap());
}

/// Lane E: the history a read hands out is exactly as of the cursor it returns, never newer, so a
/// resumed reader and a fresh one see the same list for the same cursor.
#[test]
fn a_read_hands_out_the_history_as_of_its_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("i1", "x"),
                started("r1", &["i1"]),
                accepted("r1"),
                agent("r1", "it1", "a1", "completed", "one"),
            ],
        )
        .unwrap();
    let old = store.read(&t, None).unwrap();
    let old_cursor = old.cursor.clone().unwrap();
    assert_eq!(old.native_agents.agents.len(), 1);
    assert_eq!(
        old.native_agents.agents[0].status,
        TurnItemStatus::Completed
    );
    // Newer lines: a1 fails, a2 appears, the run ends.
    store
        .append(
            &t,
            vec![
                agent("r1", "it2", "a1", "failed", "one"),
                agent("r1", "it3", "a2", "completed", "two"),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let resumed = store.read(&t, Some(&old_cursor)).unwrap();
    let fresh = store.read(&t, None).unwrap();
    let cursor = resumed.cursor.clone().unwrap();
    assert_eq!(fresh.cursor, Some(cursor.clone()));
    assert_eq!(resumed.lines.last().unwrap().seq, cursor.seq);
    assert_eq!(resumed.native_agents, fresh.native_agents);
    // Exactly the fold of every line up to the returned cursor.
    let (_, replayed) = replay(dir.path(), "t");
    assert_eq!(replayed.counters.items, 3);
    assert_eq!(resumed.native_agents.agents, replayed.native_agents);
    assert_eq!(resumed.native_agents.from, Some(1));
    let a2 = resumed
        .native_agents
        .agents
        .iter()
        .find(|a| a.subagent_id == "a2")
        .unwrap();
    assert_eq!(a2.status, TurnItemStatus::Completed);
    let a1 = resumed
        .native_agents
        .agents
        .iter()
        .find(|a| a.subagent_id == "a1")
        .unwrap();
    assert_eq!(a1.status, TurnItemStatus::Failed);
    // At the head the resumed read returns no lines and the same history.
    let at_head = store.read(&t, Some(&cursor)).unwrap();
    assert!(at_head.lines.is_empty());
    assert_eq!(at_head.native_agents, fresh.native_agents);
    let (sub, _rx) = store.subscribe_thread(&t, Some(&old_cursor)).unwrap();
    assert_eq!(sub.native_agents, fresh.native_agents);
    let (head, native) = store.native_agents(&t).unwrap().unwrap();
    assert_eq!(head, cursor.seq);
    assert_eq!(native, fresh.native_agents);
    // The old read's list was the history as of its own cursor, not the newer one.
    assert_ne!(old.native_agents, fresh.native_agents);
    // A missing thread: empty history, no cursor.
    let missing = store.read(&tid("nope"), None).unwrap();
    assert!(missing.native_agents.agents.is_empty() && missing.cursor.is_none());
    assert!(store.native_agents(&tid("nope")).unwrap().is_none());
}

/// E2's finding 1: checkpoint lines leave the native history out (all three fields). The history
/// survives restarts through card.json; a store that must rebuild a compacted log without
/// card.json resumes from the checkpoint and tracks from the next line, so the history reads as
/// partial (nativeAgentsFrom > 1) and never as complete-but-wrong.
#[test]
fn checkpoints_leave_the_native_history_out() {
    let dir = tempfile::tempdir().unwrap();
    let opts = || goat2_thread_store::StoreOptions {
        compact_bytes: 8 * 1024,
        ..Default::default()
    };
    let t = tid("t");
    let full = {
        let (store, _) = goat2_thread_store::Store::open(dir.path(), opts()).unwrap();
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
        for n in 0..12 {
            let (i, r) = (format!("i{n}"), format!("r{n}"));
            store
                .append(
                    &t,
                    vec![
                        input(&i, &"x".repeat(900)),
                        started(&r, &[&i]),
                        accepted(&r),
                        agent(&r, &format!("it{n}"), &format!("a{n}"), "completed", "task"),
                        finished(&r, RunOutcome::Completed),
                    ],
                )
                .unwrap();
        }
        store.fold(&t).unwrap().unwrap()
    };
    assert_eq!(full.native_agents.len(), 12);
    assert_eq!(full.native_agents_from, Some(1));
    // No checkpoint line carries any of the three fields; card.json carries the history.
    let log = log_text(dir.path(), "t");
    let checkpoints: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("\"type\":\"checkpoint\""))
        .collect();
    assert!(!checkpoints.is_empty());
    for line in &checkpoints {
        assert!(!line.contains("nativeAgents"), "{line}");
    }
    let compacted = std::fs::read_dir(dir.path().join("threads/t"))
        .unwrap()
        .any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".jsonl.zst")
        });
    assert!(compacted, "the log was compacted");
    // A restart restores it whole from card.json.
    {
        let (store, _) = goat2_thread_store::Store::open(dir.path(), opts()).unwrap();
        assert_eq!(store.fold(&t).unwrap().unwrap(), full);
    }
    // Without card.json and the index the compacted log is rebuilt from its first checkpoint:
    // tracking starts after it, and only agents folded since are listed.
    std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, _) = goat2_thread_store::Store::open(dir.path(), opts()).unwrap();
    let rebuilt = store.fold(&t).unwrap().unwrap();
    let hot_first: LogLine =
        serde_json::from_str(log_text(dir.path(), "t").lines().nth(1).unwrap()).unwrap();
    assert_eq!(hot_first.event.type_tag(), "checkpoint");
    // Partial either way: absent while nothing was folded after the checkpoint, else the first
    // seq after it.
    assert!(
        rebuilt
            .native_agents_from
            .is_none_or(|from| from > hot_first.seq),
        "{:?}",
        rebuilt.native_agents_from
    );
    assert!(rebuilt.native_agents.len() < full.native_agents.len());
    for a in &rebuilt.native_agents {
        assert!(a.first_seq > hot_first.seq);
        assert!(full.native_agents.contains(a), "{a:?}");
    }
}
