//! Replays the shared golden vectors (`tests/fixtures/card-indexes.json`) through the Rust indexes. The fixture is written
//! and checked by `packages/client-runtime/src/goat2/threadRegistryGolden.test.ts` through `threadRegistry.ts`, so a pass
//! here means both runtimes tell the same lists and hold the same cards, in the same order, after every step.

use goat2_client_core::indexes::child_list_key;
use goat2_client_core::{CardIndexes, ChildCard, LaunchedBy, select_child_cards};
use serde_json::Value;
use std::collections::BTreeSet;

fn golden() -> Value {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/card-indexes.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let golden: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(golden["schema"], "goat2-golden/1");
    assert_eq!(golden["domain"], "card-indexes");
    golden
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// A wire card (only the fields the indexes read) as a [ChildCard]; `null` and a missing field are both `None`.
fn child_card(card: &Value) -> ChildCard {
    let launched_by = card
        .get("launchedBy")
        .filter(|l| !l.is_null())
        .map(|l| LaunchedBy {
            thread_id: text(&l["threadId"]).expect("launchedBy.threadId"),
            environment_id: text(&l["environmentId"]),
            via: text(&l["via"]),
            kind: text(&l["kind"]),
        });
    ChildCard {
        id: text(&card["id"]).expect("id"),
        node_id: text(&card["machine"]["nodeId"]),
        parent_thread_id: text(&card["parent"]["threadId"]),
        launched_by,
        title: text(&card["title"]).expect("title"),
        status: text(&card["status"]).expect("status"),
        active_run_id: text(&card["activeRunId"]),
        active_run_started_at: text(&card["activeRunStartedAt"]),
        latest_run_completed_at: text(&card["latestRunCompletedAt"]),
        latest_run_outcome: text(&card["latestRunOutcome"]),
        latest_answer_excerpt: text(&card["latestAnswerExcerpt"]).expect("latestAnswerExcerpt"),
        archived_at: text(&card["archivedAt"]),
        fenced: card.get("fenced").is_some_and(|f| !f.is_null()),
        needs_you_kind: text(&card["needsYou"]["kind"]),
        open_asks: card["openAsks"]
            .as_u64()
            .map_or(0, |n| u32::try_from(n).unwrap()),
        provider_instance_id: text(&card["engine"]["providerInstanceId"])
            .expect("engine.providerInstanceId"),
        model: text(&card["engine"]["modelSelection"]["model"])
            .expect("engine.modelSelection.model"),
    }
}

#[test]
fn rust_indexes_replay_the_typescript_registry() {
    let golden = golden();
    let vectors = golden["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 8, "hand and seeded vectors");
    let mut steps_checked = 0;
    for vector in vectors {
        let name = vector["name"].as_str().unwrap();
        let host = vector["hostNodeId"].as_str();
        let candidates: Vec<&str> = vector["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        let mut indexes = CardIndexes::new(host);
        let mut environment: Option<String> = None;
        let mut recorded: u64 = 0;
        for (at, step) in vector["steps"].as_array().unwrap().iter().enumerate() {
            let where_ = format!("{name} step {at}");
            let told = match step["op"].as_str().unwrap() {
                "record" => {
                    let cards: Vec<ChildCard> = step["cards"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|c| child_card(&c["card"]))
                        .collect();
                    // Instance revisions count recorded cards from 1, as the fixture numbers its card objects.
                    for c in step["cards"].as_array().unwrap() {
                        recorded += 1;
                        assert_eq!(c["n"].as_u64(), Some(recorded), "{where_}: card numbers");
                    }
                    indexes.record_cards(cards)
                }
                "remove" => {
                    indexes.remove_card(step["threadId"].as_str().unwrap(), step["nodeId"].as_str())
                }
                "environment" => {
                    let env = step["environmentId"].as_str();
                    environment = env
                        .map(|e| goat2_client_core::indexes::js_trim(e).to_owned())
                        .filter(|e| !e.is_empty());
                    indexes.set_environment_id(env)
                }
                "clear" => indexes.clear_cards(),
                other => panic!("{where_}: unknown op {other}"),
            };
            assert_eq!(
                indexes.environment_id(),
                environment.as_deref(),
                "{where_}: environment id"
            );
            // Told keys are canonical; a candidate reader is told when its canonical key is.
            let told_keys: BTreeSet<&str> = told.child_lists.iter().map(String::as_str).collect();
            for key in &told_keys {
                assert_eq!(
                    child_list_key(key),
                    *key,
                    "{where_}: told key {key} is canonical"
                );
            }
            // The whole told set, not only the subscribed candidates: Rust tells no list TypeScript does not.
            let ts_lists: BTreeSet<&str> = step["toldLists"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap())
                .collect();
            assert_eq!(told_keys, ts_lists, "{where_}: told lists");
            let rust_told: Vec<&str> = candidates
                .iter()
                .copied()
                .filter(|c| told_keys.contains(child_list_key(c).as_str()))
                .collect();
            let ts_told: Vec<&str> = step["told"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap())
                .collect();
            assert_eq!(rust_told, ts_told, "{where_}: told");
            assert!(
                told.bots.is_empty() && told.followed_threads.is_empty(),
                "{where_}: card changes tell no follow key"
            );

            let held: Vec<ChildCard> = indexes.held_cards().into_iter().map(|h| h.card).collect();
            for candidate in &candidates {
                let list = indexes.child_cards(candidate);
                let revs: Vec<u64> = list.iter().map(|h| h.rev).collect();
                let expected: Vec<u64> = step["lists"]
                    .get(*candidate)
                    .map(|l| {
                        l.as_array()
                            .unwrap()
                            .iter()
                            .map(|n| n.as_u64().unwrap())
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(revs, expected, "{where_}: list {candidate:?}");
                // The incremental list is the full scan's list.
                let scanned = select_child_cards(&held, candidate, host, environment.as_deref());
                let listed: Vec<&ChildCard> = list.iter().map(|h| &h.card).collect();
                assert_eq!(listed, scanned, "{where_}: scan of {candidate:?}");
            }
            steps_checked += 1;
        }
        let _ = indexes.drain_notifications();
    }
    assert!(steps_checked > 400, "{steps_checked} steps");
}
