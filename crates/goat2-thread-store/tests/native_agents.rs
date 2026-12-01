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

/// `agent` with the item's own start and end times (absent when None).
fn timed(item_id: &str, sub: &str, started: Option<&str>, completed: Option<&str>) -> LogEvent {
    let LogEvent::ItemCompleted(mut e) = agent("r1", item_id, sub, "completed", "task") else {
        unreachable!()
    };
    e.item.started_at = started.map(str::to_owned);
    e.item.completed_at = completed.map(str::to_owned);
    LogEvent::ItemCompleted(e)
}

/// Owner trace @ cdeaca649fe: a native subagent's item is logged once, when it ends, so the
/// line's time alone made every one read "Completed in 1ms". firstAt comes from the item's
/// startedAt and lastAt from its completedAt; the line's time when one is absent or not RFC 3339,
/// and a start is never after its end.
#[test]
fn native_agent_times_come_from_the_items_own_start_and_end() {
    let (mut card, mut f) = fold::initial(
        &tid("t"),
        &created("t", "/w"),
        &Epoch::new("e"),
        1,
        "2026-11-30T00:00:00Z",
    );
    let at_line = "2026-11-30T00:00:00Z";
    for (seq, event) in [
        (2, input("i1", "x")),
        (3, started("r1", &["i1"])),
        // Both times sent.
        (
            4,
            timed(
                "it1",
                "both",
                Some("2026-11-29T23:58:00Z"),
                Some("2026-11-29T23:59:30.5Z"),
            ),
        ),
        // Neither: the line's time for both, as before.
        (5, timed("it2", "none", None, None)),
        // A start that is not a timestamp, an end that is.
        (
            6,
            timed(
                "it3",
                "badstart",
                Some("yesterday"),
                Some("2026-11-29T23:59:00Z"),
            ),
        ),
        // A start after its end.
        (
            7,
            timed(
                "it4",
                "late",
                Some("2026-11-29T23:59:50Z"),
                Some("2026-11-29T23:59:10Z"),
            ),
        ),
        // Only a start: it ends at the line.
        (
            8,
            timed("it5", "open", Some("2026-11-29T23:00:00+09:00"), None),
        ),
    ] {
        fold::apply(&mut card, &mut f, &line(seq, event));
    }
    let times = |f: &Fold, sub: &str| {
        let a = f
            .native_agents
            .iter()
            .find(|a| a.subagent_id == sub)
            .unwrap();
        (a.first_at.clone(), a.last_at.clone())
    };
    assert_eq!(
        times(&f, "both"),
        (
            "2026-11-29T23:58:00Z".into(),
            "2026-11-29T23:59:30.5Z".into()
        )
    );
    assert_eq!(times(&f, "none"), (at_line.into(), at_line.into()));
    assert_eq!(
        times(&f, "badstart"),
        ("2026-11-29T23:59:00Z".into(), "2026-11-29T23:59:00Z".into())
    );
    assert_eq!(
        times(&f, "late"),
        ("2026-11-29T23:59:10Z".into(), "2026-11-29T23:59:10Z".into())
    );
    assert_eq!(
        times(&f, "open"),
        ("2026-11-29T23:00:00+09:00".into(), at_line.into())
    );
    // A later item for an entry moves only lastAt, to its own end, never before firstAt.
    fold::apply(
        &mut card,
        &mut f,
        &line(
            9,
            timed(
                "it6",
                "both",
                Some("2026-11-30T01:00:00Z"),
                Some("2026-11-30T01:00:05Z"),
            ),
        ),
    );
    assert_eq!(
        times(&f, "both"),
        ("2026-11-29T23:58:00Z".into(), "2026-11-30T01:00:05Z".into())
    );
    fold::apply(
        &mut card,
        &mut f,
        &line(10, timed("it7", "both", None, Some("2026-11-29T00:00:00Z"))),
    );
    assert_eq!(
        times(&f, "both"),
        ("2026-11-29T23:58:00Z".into(), "2026-11-29T23:58:00Z".into())
    );
    // The kept history is valid contract JSON (firstAt and lastAt are checked on read).
    let back: Fold = serde_json::from_value(serde_json::to_value(&f).unwrap()).unwrap();
    assert_eq!(back, f);
}

#[test]
fn native_agent_times_survive_the_store_and_replay() {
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
                timed(
                    "it1",
                    "a1",
                    Some("2026-11-29T23:58:00Z"),
                    Some("2026-11-29T23:59:30Z"),
                ),
            ],
        )
        .unwrap();
    let (agents, _, _) = native(&store, "t");
    assert_eq!(agents[0].first_at, "2026-11-29T23:58:00Z");
    assert_eq!(agents[0].last_at, "2026-11-29T23:59:30Z");
    let (_, replayed) = replay(dir.path(), "t");
    assert_eq!(replayed, store.fold(&t).unwrap().unwrap());
    drop(store);
    let (store, _) = open(dir.path());
    let (agents, _, _) = native(&store, "t");
    assert_eq!(agents[0].first_at, "2026-11-29T23:58:00Z");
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
