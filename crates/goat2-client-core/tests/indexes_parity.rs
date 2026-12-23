//! Replays the shared golden vectors (`tests/fixtures/card-indexes.json`) through the Rust indexes. The fixture was
//! generated from the phone's TypeScript runtime (`threadRegistry.ts`) before that runtime was deleted (2026-12-23), so a
//! pass here means the indexes still tell the same lists and hold the same cards, in the same order, after every step.

use goat2_client_core::indexes::child_list_key;
use goat2_client_core::{CardIndexes, ChildCard, LaunchedBy, select_child_cards};
use goat2_contracts::ThreadCard;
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

/// A contract value's wire string (an id newtype or a string enum, as the host serializes it).
fn wire<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value).unwrap() {
        Value::String(text) => text,
        other => panic!("not a wire string: {other}"),
    }
}

/// The [ChildCard] of a decoded wire card: the mapping a binding applies to every card it records (P12-8 holds the
/// contract types; this crate has no runtime dependency on them).
fn child_card(card: &ThreadCard) -> ChildCard {
    ChildCard {
        id: wire(&card.id),
        node_id: card.machine.as_ref().map(|m| m.node_id.clone()),
        parent_thread_id: card.parent.as_ref().map(|p| wire(&p.thread_id)),
        launched_by: card.launched_by.as_ref().map(|l| LaunchedBy {
            thread_id: wire(&l.thread_id),
            environment_id: l.environment_id.as_ref().map(wire),
            via: l.via.as_ref().map(wire),
            kind: Some(wire(&l.kind)),
        }),
        title: card.title.clone(),
        status: wire(&card.status),
        active_run_id: card.active_run_id.as_ref().map(wire),
        active_run_started_at: card.active_run_started_at.as_ref().map(wire),
        latest_run_completed_at: card.latest_run_completed_at.clone(),
        latest_run_outcome: card.latest_run_outcome.as_ref().map(wire),
        latest_answer_excerpt: card.latest_answer_excerpt.clone(),
        archived_at: card.archived_at.clone(),
        fenced: card.fenced.is_some(),
        needs_you_kind: card.needs_you.as_ref().map(|n| wire(&n.kind)),
        open_asks: card.open_asks,
        provider_instance_id: wire(&card.engine.provider_instance_id),
        model: card.engine.model_selection.model.clone(),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// A fixture card read straight from its JSON (`null` and a missing field both `None`), for the off-wire vector.
fn raw_child_card(card: &Value) -> ChildCard {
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
            .expect("providerInstanceId"),
        model: text(&card["engine"]["modelSelection"]["model"]).expect("model"),
    }
}

/// Decodes a fixture card as the wire contract does, and checks it is exactly what a host sends (re-encoding it
/// gives the same JSON: no \`null\` where a host leaves a field out, no field a host would drop).
fn decode(card: &Value, at: &str) -> ChildCard {
    let decoded: ThreadCard = serde_json::from_value(card.clone())
        .unwrap_or_else(|e| panic!("{at}: not a wire card: {e}\n{card}"));
    assert_eq!(
        &serde_json::to_value(&decoded).unwrap(),
        card,
        "{at}: wire form"
    );
    let mapped = child_card(&decoded);
    assert_eq!(
        mapped,
        raw_child_card(card),
        "{at}: typed and JSON readings agree"
    );
    mapped
}

#[test]
fn rust_indexes_replay_the_typescript_registry() {
    let golden = golden();
    let vectors = golden["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 8, "hand and seeded vectors");
    let mut steps_checked = 0;
    let mut off_wire_vectors = Vec::new();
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
        let off_wire = vector["offWire"].as_bool().unwrap_or(false);
        if off_wire {
            off_wire_vectors.push(name);
        }
        for (at, step) in vector["steps"].as_array().unwrap().iter().enumerate() {
            let where_ = format!("{name} step {at}");
            let told = match step["op"].as_str().unwrap() {
                "record" => {
                    let cards: Vec<ChildCard> = step["cards"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|c| {
                            if off_wire {
                                raw_child_card(&c["card"])
                            } else {
                                decode(&c["card"], &where_)
                            }
                        })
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
                    // The id TypeScript holds after the step, not one this test trims itself.
                    environment = step["normalized"].as_str().map(str::to_owned);
                    indexes.set_environment_id(step["environmentId"].as_str())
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
    // Only the trim vector holds cards no host sends.
    assert_eq!(off_wire_vectors, ["launcher-machine-trim"]);
}
