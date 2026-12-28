//! Work nobody asked for leaves an external volume alone until macOS allows it (2026-12-29).

use std::path::Path;
use std::time::{Duration, Instant};

use goat2_contracts::ThreadCard;
use goat2_engine_api::external_volume::test_hooks::{Access, mount};

use super::managed_record::adopt_once;
use super::thread_cwd::{resolve_thread_cwd, resolve_thread_cwd_in_background};

/// A thread in the managed worktree `worktree` of `root`.
fn card(root: &Path, worktree: &Path) -> ThreadCard {
    let mut card: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card["kind"] = "user".into();
    card["engine"]["cwd"] = worktree.to_string_lossy().into();
    card["workspace"] = serde_json::json!({
        "mode": "worktree",
        "root": root,
        "worktreePath": worktree,
        "branch": "topic",
        "baseRef": null,
        "managed": true,
        "preparation": null,
    });
    serde_json::from_value(card).unwrap()
}

#[tokio::test]
async fn only_a_person_opens_a_worktree_on_a_volume_that_is_not_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().join("disk/w");
    std::fs::create_dir_all(&worktree).unwrap();
    let card = card(dir.path(), &worktree);
    let path = worktree.to_string_lossy().into_owned();
    {
        let _mounted = mount(&dir.path().join("disk"), Access::Unknown);
        assert!(resolve_thread_cwd_in_background(&card).await.is_err());
        assert_eq!(resolve_thread_cwd(&card).await, Ok(path.clone()));
    }
    let _mounted = mount(&dir.path().join("disk"), Access::Allowed);
    assert_eq!(resolve_thread_cwd_in_background(&card).await, Ok(path));
}

/// The adoption counts as done only once it could look, so the worktrees there are adopted at a later start.
#[tokio::test(flavor = "multi_thread")]
async fn the_adoption_of_old_worktrees_waits_for_the_volume() {
    let dir = tempfile::tempdir().unwrap();
    let (data, disk) = (dir.path().join("data"), dir.path().join("disk"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(disk.join("w")).unwrap();
    let cards = vec![card(dir.path(), &disk.join("w"))];
    let adopt = |cards: Vec<ThreadCard>| {
        let data = data.clone();
        let deadline = Instant::now() + Duration::from_secs(30);
        tokio::task::spawn_blocking(move || adopt_once(&data, cards, deadline))
    };
    // A worktree GOAT does not manage is never read here, so it holds nothing back.
    let mut unmanaged = cards.clone();
    unmanaged[0].workspace.as_mut().unwrap().managed = false;
    let other = dir.path().join("other-data");
    std::fs::create_dir_all(&other).unwrap();
    let mounted = mount(&disk, Access::Unknown);
    let deadline = Instant::now() + Duration::from_secs(30);
    tokio::task::spawn_blocking(move || adopt_once(&other, unmanaged, deadline))
        .await
        .unwrap()
        .unwrap();
    let refused = adopt(cards.clone()).await.unwrap();
    assert_eq!(
        refused.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::PermissionDenied)
    );
    drop(mounted);
    let _mounted = mount(&disk, Access::Allowed);
    adopt(cards.clone()).await.unwrap().unwrap();
    // Done now: a later start does not even look.
    drop(_mounted);
    let _mounted = mount(&disk, Access::Unknown);
    adopt(cards).await.unwrap().unwrap();
}

/// The hourly cleanup drops old snapshots with git, also of projects GOAT no longer lists.
#[tokio::test]
async fn old_snapshots_on_a_volume_that_is_not_allowed_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (data, repo) = (dir.path().join("data"), dir.path().join("disk/repo"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let init = goat2_host_testkit::git()
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(init.success());
    let row = super::snapshot::SnapshotRow {
        thread_id: "t".into(),
        project_id: None,
        workspace_root: repo.clone(),
        worktree_path: repo.join("w"),
        branch: None,
        base_ref: None,
        head_sha: "1".repeat(40),
        snapshot_ref: "refs/goat/snapshots/t".into(),
        snapshot_sha: "1".repeat(40),
        reason: "test".into(),
        created_at: 0,
        restored_at: None,
    };
    let store = super::snapshot::SnapshotStore::new(&data);
    let ledger = serde_json::json!({"version": 1, "snapshots": [row]});
    std::fs::write(data.join("worktree-snapshots.json"), ledger.to_string()).unwrap();
    let git = super::git::Git::default();
    let now = 100 * 24 * 60 * 60 * 1000;
    {
        let _mounted = mount(&dir.path().join("disk"), Access::Unknown);
        assert_eq!(store.expire(&git, now, 30).await, 0);
        assert_eq!(store.rows().unwrap().len(), 1);
    }
    let _mounted = mount(&dir.path().join("disk"), Access::Allowed);
    assert_eq!(store.expire(&git, now, 30).await, 1);
}
