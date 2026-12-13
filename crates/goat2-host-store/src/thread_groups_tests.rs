use super::*;
use goat2_contracts::{ThreadGroupMemberRef, ThreadGroupRoleKnown};

const NOW: &str = "2026-12-12T00:00:00.000Z";
const LATER: &str = "2026-12-12T00:01:00.000Z";

fn member(
    machine: Option<&str>,
    thread: &str,
    role: ThreadGroupRoleKnown,
) -> ThreadGroupMemberInput {
    ThreadGroupMemberInput {
        machine_id: machine.map(str::to_owned),
        thread_id: ThreadId::new(thread),
        role: Some(role),
    }
}

fn batch(store: &ThreadGroupStore) -> ThreadGroup {
    store
        .create(
            "studio",
            "parent",
            ThreadGroupCreateInput {
                title: Some("Release".into()),
                members: vec![member(None, "parent", ThreadGroupRoleKnown::Parent)],
                ..Default::default()
            },
            true,
            NOW,
            None,
        )
        .expect("create")
}

#[test]
fn groups_persist_across_a_reopen_in_sidebar_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let first = batch(&store);
    let second = store
        .create(
            "studio",
            THREAD_GROUP_CREATED_BY_PERSON_FOR_TEST,
            ThreadGroupCreateInput {
                title: Some(" Writing ".into()),
                members: vec![member(
                    Some("mini"),
                    "remote-1",
                    ThreadGroupRoleKnown::Member,
                )],
                ..Default::default()
            },
            false,
            NOW,
            None,
        )
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!((first.position, second.position), (0, 1));
    assert_eq!(second.title.as_deref(), Some("Writing"));
    assert!(
        !second.rollback_on_empty,
        "a person's section defaults to kept when empty"
    );
    assert_eq!(second.members[0].machine_id, "mini");
    drop(store);
    let reopened = ThreadGroupStore::open(dir.path()).unwrap();
    let ids: Vec<_> = reopened
        .list(&ThreadGroupListInput::default())
        .into_iter()
        .map(|g| g.group_id)
        .collect();
    assert_eq!(ids, vec![first.group_id.clone(), second.group_id.clone()]);
    let holding = reopened.list(&ThreadGroupListInput {
        thread_id: Some(ThreadId::new("remote-1")),
        ..Default::default()
    });
    assert_eq!(holding.len(), 1);
    assert_eq!(holding[0].group_id, second.group_id);
}

const THREAD_GROUP_CREATED_BY_PERSON_FOR_TEST: &str =
    goat2_contracts::THREAD_GROUP_CREATED_BY_PERSON;

#[test]
fn an_update_at_a_stale_revision_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let group = batch(&store);
    let mut update = ThreadGroupUpdateInput::new(group.group_id.clone());
    update.expected_revision = Some(7);
    update.title = Some("Renamed".into());
    let error = store.update(update, LATER, None).unwrap_err();
    assert_eq!(error.code, "revision_conflict");
    assert_eq!(store.get(&group.group_id).unwrap(), group);

    let mut update = ThreadGroupUpdateInput::new(group.group_id.clone());
    update.expected_revision = Some(1);
    update.title = Some(String::new());
    let ThreadGroupUpdated::Changed(changed) = store.update(update, LATER, None).unwrap() else {
        panic!("changed")
    };
    assert_eq!((changed.revision, changed.title.as_deref()), (2, None));
    assert_eq!(changed.updated_at, LATER);
    let error = store.delete(&group.group_id, Some(1), None).unwrap_err();
    assert_eq!(
        error.code, "revision_conflict",
        "a stale delete keeps the group"
    );
    assert!(store.get(&group.group_id).is_some());
}

#[test]
fn the_spawn_rollback_deletes_only_the_revision_it_wrote_and_only_when_empty() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let group = batch(&store);
    assert!(group.is_empty_batch());
    // Someone added a member meanwhile: the rollback of revision 1 keeps the group.
    let mut update = ThreadGroupUpdateInput::new(group.group_id.clone());
    update.add_members = vec![member(Some("mini"), "child-1", ThreadGroupRoleKnown::Child)];
    store.update(update, LATER, None).unwrap();
    assert!(!store.rollback_if_empty(&group.group_id, 1).unwrap());
    assert!(store.get(&group.group_id).is_some());

    let other = batch(&store);
    assert!(store.rollback_if_empty(&other.group_id, 1).unwrap());
    assert!(store.get(&other.group_id).is_none());
    assert!(
        !store.rollback_if_empty(&other.group_id, 1).unwrap(),
        "a repeat is a no-op"
    );
    let reopened = ThreadGroupStore::open(dir.path()).unwrap();
    assert!(
        reopened.get(&other.group_id).is_none(),
        "the rollback is on disk"
    );
    assert_eq!(reopened.list(&ThreadGroupListInput::default()).len(), 1);
}

#[test]
fn removing_the_last_child_rolls_a_batch_back_but_keeps_a_section() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let group = batch(&store);
    let mut add = ThreadGroupUpdateInput::new(group.group_id.clone());
    add.add_members = vec![
        member(None, "child-1", ThreadGroupRoleKnown::Child),
        member(Some("mini"), "child-2", ThreadGroupRoleKnown::Child),
    ];
    store.update(add, LATER, None).unwrap();
    let mut remove = ThreadGroupUpdateInput::new(group.group_id.clone());
    remove.remove_members = vec![ThreadGroupMemberRef {
        machine_id: None,
        thread_id: ThreadId::new("child-1"),
    }];
    assert!(matches!(
        store.update(remove, LATER, None).unwrap(),
        ThreadGroupUpdated::Changed(_)
    ));
    let mut remove = ThreadGroupUpdateInput::new(group.group_id.clone());
    remove.remove_members = vec![ThreadGroupMemberRef {
        machine_id: Some("mini".into()),
        thread_id: ThreadId::new("child-2"),
    }];
    assert_eq!(
        store.update(remove, LATER, None).unwrap(),
        ThreadGroupUpdated::RolledBack(group.group_id.clone())
    );
    assert!(store.get(&group.group_id).is_none());

    let section = store
        .create(
            "studio",
            "person",
            ThreadGroupCreateInput {
                members: vec![member(None, "t1", ThreadGroupRoleKnown::Member)],
                ..Default::default()
            },
            false,
            NOW,
            None,
        )
        .unwrap();
    let mut remove = ThreadGroupUpdateInput::new(section.group_id.clone());
    remove.remove_members = vec![ThreadGroupMemberRef {
        machine_id: None,
        thread_id: ThreadId::new("t1"),
    }];
    let ThreadGroupUpdated::Changed(left) = store.update(remove, LATER, None).unwrap() else {
        panic!("a section stays")
    };
    assert!(left.members.is_empty());
}

#[test]
fn keyed_requests_replay_their_first_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let input = ThreadGroupCreateInput {
        title: Some("Cases".into()),
        ..Default::default()
    };
    let first = store
        .create("studio", "person", input.clone(), false, NOW, Some("k1"))
        .unwrap();
    let again = store
        .create("studio", "person", input, false, LATER, Some("k1"))
        .unwrap();
    assert_eq!(first, again);
    assert_eq!(store.list(&ThreadGroupListInput::default()).len(), 1);
    assert!(store.delete(&first.group_id, None, Some("d1")).unwrap());
    assert!(
        store.delete(&first.group_id, None, Some("d1")).unwrap(),
        "a repeat answers what the first did"
    );
    assert!(
        !store.delete(&first.group_id, None, Some("d2")).unwrap(),
        "a new delete of a gone group is false"
    );
    let reopened = ThreadGroupStore::open(dir.path()).unwrap();
    assert!(
        reopened.remembered("k1").is_some(),
        "keys survive a restart"
    );
}

#[test]
fn moving_a_group_renumbers_the_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let a = batch(&store);
    let b = batch(&store);
    let c = batch(&store);
    let mut update = ThreadGroupUpdateInput::new(c.group_id.clone());
    update.position = Some(0);
    store.update(update, LATER, None).unwrap();
    let order: Vec<_> = store
        .list(&ThreadGroupListInput::default())
        .into_iter()
        .map(|g| (g.group_id, g.position))
        .collect();
    assert_eq!(
        order,
        vec![(c.group_id, 0), (a.group_id.clone(), 1), (b.group_id, 2)]
    );
    assert_eq!(
        store.get(&a.group_id).unwrap().revision,
        1,
        "a neighbour's revision holds: the order is display state"
    );
}

#[test]
fn a_spawn_cut_short_by_a_restart_leaves_no_empty_group() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let parent = || ThreadGroupCreateInput {
        members: vec![member(None, "parent", ThreadGroupRoleKnown::Parent)],
        ..Default::default()
    };
    let cut = store
        .create_spawn_group("studio", "parent", parent(), NOW, None)
        .unwrap()
        .0;
    let done = store
        .create_spawn_group("studio", "parent", parent(), NOW, None)
        .unwrap()
        .0;
    let mut add = ThreadGroupUpdateInput::new(done.group_id.clone());
    add.add_members = vec![member(Some("mini"), "child", ThreadGroupRoleKnown::Child)];
    store.update(add, LATER, None).unwrap();
    store.finish_spawn(&done.group_id).unwrap();
    let kept = store
        .create_spawn_group("studio", "parent", parent(), NOW, None)
        .unwrap()
        .0;
    store.finish_spawn(&kept.group_id).unwrap();
    drop(store);
    let reopened = ThreadGroupStore::open(dir.path()).unwrap();
    assert!(
        reopened.get(&cut.group_id).is_none(),
        "the cut spawn is rolled back at the next open"
    );
    assert!(reopened.get(&done.group_id).is_some());
    assert!(
        reopened.get(&kept.group_id).is_some(),
        "a finished spawn keeps its group"
    );
    drop(reopened);
    let again = ThreadGroupStore::open(dir.path()).unwrap();
    assert_eq!(
        again.list(&ThreadGroupListInput::default()).len(),
        2,
        "the sweep is on disk"
    );
}

#[test]
fn remembered_outcomes_replay_across_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    store
        .remember_outcome("person:k", serde_json::json!({"status": "stopped"}))
        .unwrap();
    drop(store);
    let reopened = ThreadGroupStore::open(dir.path()).unwrap();
    assert_eq!(
        reopened.remembered("person:k").unwrap()["status"],
        "stopped"
    );
}

#[test]
fn bad_members_are_refused_and_members_are_unique() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let error = store
        .create(
            "studio",
            "p",
            ThreadGroupCreateInput {
                members: vec![member(Some("a/b"), "t", ThreadGroupRoleKnown::Member)],
                ..Default::default()
            },
            true,
            NOW,
            None,
        )
        .unwrap_err();
    assert_eq!(error.code, "invalid_params");
    let group = store
        .create(
            "studio",
            "p",
            ThreadGroupCreateInput {
                members: vec![
                    member(None, "t", ThreadGroupRoleKnown::Parent),
                    member(Some("studio"), "t", ThreadGroupRoleKnown::Child),
                ],
                ..Default::default()
            },
            true,
            NOW,
            None,
        )
        .unwrap();
    assert_eq!(group.members.len(), 1);
    assert_eq!(group.members[0].role, ThreadGroupRole::Parent);
    assert!(store.list(&ThreadGroupListInput::default()).len() == 1);
}

#[test]
fn a_repeated_keyed_spawn_finds_the_group_the_first_made_while_it_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let parent = || ThreadGroupCreateInput {
        members: vec![member(None, "parent", ThreadGroupRoleKnown::Parent)],
        ..Default::default()
    };
    let key = Some("spawn:parent:k1");
    let (first, replayed) = store
        .create_spawn_group("studio", "parent", parent(), NOW, key)
        .unwrap();
    assert!(!replayed);
    let (again, replayed) = store
        .create_spawn_group("studio", "parent", parent(), LATER, key)
        .unwrap();
    assert_eq!(
        again.group_id, first.group_id,
        "a retry makes no second group"
    );
    assert!(replayed, "the retry is told the group is the first call's");
    let (other, _) = store
        .create_spawn_group("studio", "parent", parent(), LATER, Some("spawn:parent:k2"))
        .unwrap();
    assert_ne!(other.group_id, first.group_id);
    // The first call found nothing started and rolled its group back: a retry then makes a new group rather than
    // answer one that is gone.
    assert!(
        store
            .rollback_if_empty(&first.group_id, first.revision)
            .unwrap()
    );
    let (after, replayed) = store
        .create_spawn_group("studio", "parent", parent(), LATER, key)
        .unwrap();
    assert!(!replayed);
    assert_ne!(after.group_id, first.group_id);
    assert!(store.get(&after.group_id).is_some());
}

#[tokio::test]
async fn subscribers_wake_on_changes_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let mut rx = store.subscribe();
    let group = batch(&store);
    tokio::time::timeout(std::time::Duration::from_secs(5), rx.changed())
        .await
        .expect("woken")
        .unwrap();
    assert_eq!(*rx.borrow_and_update(), 1);
    let _ = store.list(&ThreadGroupListInput::default());
    let _ = store.get(&group.group_id);
    assert!(!rx.has_changed().unwrap(), "reads wake nobody");
    assert!(!store.rollback_if_empty(&group.group_id, 9).unwrap());
    assert!(
        !rx.has_changed().unwrap(),
        "a refused rollback wakes nobody"
    );
    store
        .remember_outcome(
            "person:force-stop-1",
            serde_json::json!({"status": "stopped"}),
        )
        .unwrap();
    assert!(
        !rx.has_changed().unwrap(),
        "a remembered answer changes no group and wakes nobody"
    );
}

#[test]
fn the_shared_store_is_one_per_data_dir() {
    let dir = tempfile::tempdir().unwrap();
    let a = ThreadGroupStore::shared(dir.path()).unwrap();
    let b = ThreadGroupStore::shared(dir.path()).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    let other = tempfile::tempdir().unwrap();
    assert!(!Arc::ptr_eq(
        &a,
        &ThreadGroupStore::shared(other.path()).unwrap()
    ));
}

#[test]
fn an_unreadable_file_is_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let groups = dir.path().join(THREAD_GROUPS_DIR);
    std::fs::create_dir_all(&groups).unwrap();
    std::fs::write(groups.join(GROUPS_FILE), b"{not json").unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    assert!(store.list(&ThreadGroupListInput::default()).is_empty());
    assert!(groups.join("groups.json.unreadable").exists());
}

#[test]
fn the_force_stop_audit_appends_and_rotates() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let entry = |n: usize| ThreadForceStopAudit {
        audit_id: format!("fs_{n}"),
        at: NOW.into(),
        thread_id: ThreadId::new("t"),
        by: "person".into(),
        reason: Some("x".repeat(400)),
        status: goat2_contracts::ThreadForceStopStatus::Stopped,
        had_run: true,
        had_session: true,
        stopped_run_id: None,
    };
    store.append_force_stop_audit(&entry(0)).unwrap();
    store.append_force_stop_audit(&entry(1)).unwrap();
    let read = store.force_stop_audit(10);
    assert_eq!(
        read.iter().map(|e| e.audit_id.as_str()).collect::<Vec<_>>(),
        ["fs_0", "fs_1"]
    );
    let path = dir.path().join(THREAD_GROUPS_DIR).join(AUDIT_FILE);
    let file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.set_len(FORCE_STOP_AUDIT_MAX_BYTES).unwrap();
    store.append_force_stop_audit(&entry(2)).unwrap();
    assert!(
        dir.path()
            .join(THREAD_GROUPS_DIR)
            .join(AUDIT_ROTATED)
            .exists()
    );
    let read = store.force_stop_audit(10);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].audit_id, "fs_2");
}

#[test]
fn open_sweeps_crash_torn_temp_files_without_touching_live_pid_or_groups() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadGroupStore::open(dir.path()).unwrap();
    let created = store
        .create(
            "local",
            "person",
            ThreadGroupCreateInput {
                title: Some("Durable Group".into()),
                ..Default::default()
            },
            false,
            NOW,
            None,
        )
        .unwrap();
    drop(store);

    let groups_dir = dir.path().join(THREAD_GROUPS_DIR);
    let stale_tmp = groups_dir.join(".groups.json.99999991.deadbeef.tmp");
    let active_tmp = groups_dir.join(format!(".groups.json.{}.inflight.tmp", std::process::id()));
    std::fs::write(&stale_tmp, b"partial-crash").unwrap();
    std::fs::write(&active_tmp, b"in-flight").unwrap();

    let reopened = ThreadGroupStore::open(dir.path()).unwrap();
    assert!(
        !stale_tmp.exists(),
        "dead-PID crash-torn temp must be swept"
    );
    assert!(active_tmp.exists(), "live-PID temp must not be unlinked");
    assert_eq!(
        reopened.get(&created.group_id).unwrap().title.as_deref(),
        Some("Durable Group")
    );
}
