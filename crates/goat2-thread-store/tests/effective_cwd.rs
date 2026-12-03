mod common;

use common::*;
use goat2_thread_store::contract::*;
use serde_json::json;

#[test]
fn effective_cwd_tracks_workspace_and_backfills_legacy_cards() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(id.clone()), created("t", "/project"))
            .unwrap();
        assert_eq!(
            store.card(&id).unwrap().unwrap().effective_cwd.as_deref(),
            Some("/project")
        );
        let change: ThreadChanged = serde_json::from_value(json!({
            "workspace": {"mode":"worktree", "root":"/project", "worktreePath":"/worktree",
                "branch":null, "baseRef":null, "managed":true, "preparation":null}
        }))
        .unwrap();
        store
            .append(&id, vec![LogEvent::ThreadChanged(Box::new(change))])
            .unwrap();
        assert_eq!(
            store.card(&id).unwrap().unwrap().effective_cwd.as_deref(),
            Some("/worktree")
        );
    }
    let path = dir.path().join("threads/t/card.json");
    let mut cached: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    cached["card"]
        .as_object_mut()
        .unwrap()
        .remove("effectiveCwd");
    std::fs::write(&path, serde_json::to_vec(&cached).unwrap()).unwrap();
    // Force index reconstruction from the legacy card file.
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, _) = open(dir.path());
    assert_eq!(
        store.card(&id).unwrap().unwrap().effective_cwd.as_deref(),
        Some("/worktree")
    );
}

#[test]
fn preparing_worktree_card_omits_effective_cwd_and_clears_stale_cache() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t-prep");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(id.clone()), created("t-prep", "/project"))
            .unwrap();
        let preparing: ThreadChanged = serde_json::from_value(json!({
            "workspace": {
                "mode": "worktree",
                "root": "/project",
                "worktreePath": null,
                "branch": null,
                "baseRef": "HEAD",
                "managed": true,
                "preparation": "preparing"
            }
        }))
        .unwrap();
        store
            .append(&id, vec![LogEvent::ThreadChanged(Box::new(preparing))])
            .unwrap();
        assert_eq!(store.card(&id).unwrap().unwrap().effective_cwd, None);
    }
    // Simulate a card.json written by an older build that leaked workspace.root into effectiveCwd.
    let path = dir.path().join("threads/t-prep/card.json");
    let mut cached: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    cached["card"]["effectiveCwd"] = json!("/project");
    std::fs::write(&path, serde_json::to_vec(&cached).unwrap()).unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();

    let (store, _) = open(dir.path());
    assert_eq!(store.card(&id).unwrap().unwrap().effective_cwd, None);
}
