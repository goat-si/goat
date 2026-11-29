mod common;

use common::*;
use serde_json::{Value, json};

#[test]
fn imported_machine_never_reappears_in_new_disk_writes() {
    for source in ["checkpoint", "cache"] {
        let dir = tempfile::tempdir().unwrap();
        let id = tid("t");
        let (store, _) = if source == "checkpoint" {
            goat2_thread_store::Store::open(
                dir.path(),
                goat2_thread_store::StoreOptions {
                    compact_bytes: 1,
                    ..Default::default()
                },
            )
            .unwrap()
        } else {
            open(dir.path())
        };
        store
            .create_thread(Some(id.clone()), created("test", "/w"))
            .unwrap();
        store.append(&id, full_run("r1", "i1", "first")).unwrap();
        drop(store);
        let log = log_path(dir.path(), "t");
        let card_path = dir.path().join("threads/t/card.json");
        let mut card: Value = serde_json::from_slice(&std::fs::read(&card_path).unwrap()).unwrap();
        card["card"]["machine"] = json!({"nodeId":"remote","name":"Remote"});
        std::fs::write(&card_path, serde_json::to_vec(&card).unwrap()).unwrap();
        let mut lines: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        if source == "checkpoint" {
            assert_eq!(lines[1]["type"], "checkpoint");
        }
        let checkpoint = lines
            .iter_mut()
            .rev()
            .find(|v| v["type"] == "checkpoint")
            .unwrap();
        checkpoint["card"]["machine"] = json!({"nodeId":"remote","name":"Remote"});
        let data = lines
            .iter()
            .map(|v| serde_json::to_string(v).unwrap() + "\n")
            .collect::<String>();
        std::fs::write(&log, data).unwrap();
        std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        if source == "checkpoint" {
            std::fs::remove_file(&card_path).unwrap();
        }
        let (store, _) = open(dir.path());
        assert!(
            store.card(&id).unwrap().unwrap().machine.is_none(),
            "{source} loaded card"
        );
        let before = std::fs::metadata(&log).unwrap().len() as usize;
        store.append(&id, full_run("r2", "i2", "second")).unwrap();
        let new_log = std::fs::read(&log).unwrap();
        assert!(
            !String::from_utf8_lossy(&new_log[before..]).contains("\"machine\""),
            "{source} checkpoint"
        );
        assert!(
            !String::from_utf8_lossy(&std::fs::read(&card_path).unwrap()).contains("\"machine\""),
            "{source} card"
        );
    }
}
