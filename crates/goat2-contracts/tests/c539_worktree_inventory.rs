use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn commands_are_closed_and_remove_requires_exactly_one_selector() {
    let list = json!({"type":"list_worktrees","reqId":"r","clientRequestId":"k"});
    assert!(serde_json::from_value::<ClientFrame>(list.clone()).is_ok());
    let mut bad = list;
    bad["repo"] = json!(null);
    assert_eq!(
        serde_json::from_value::<ClientFrame>(bad)
            .unwrap_err()
            .to_string(),
        "invalid client frame"
    );
    let base = json!({"type":"remove_worktree","reqId":"r","clientRequestId":"k"});
    assert!(serde_json::from_value::<ClientFrame>(base.clone()).is_err());
    let mut path = base.clone();
    path["path"] = json!("/repo/worktree");
    assert!(serde_json::from_value::<ClientFrame>(path.clone()).is_ok());
    path["threadId"] = json!("thread-private");
    assert_eq!(
        serde_json::from_value::<ClientFrame>(path)
            .unwrap_err()
            .to_string(),
        "invalid client frame"
    );
    let mut thread = base;
    thread["threadId"] = json!("thread-private");
    assert!(serde_json::from_value::<ClientFrame>(thread.clone()).is_ok());
    thread["unexpected"] = json!("private-token");
    assert_eq!(
        serde_json::from_value::<ClientFrame>(thread)
            .unwrap_err()
            .to_string(),
        "invalid client frame"
    );
}

#[test]
fn command_value_size() {
    println!(
        "CommandValue size: {}",
        std::mem::size_of::<goat2_contracts::CommandValue>()
    );
    println!(
        "WorktreeInventory size: {}",
        std::mem::size_of::<goat2_contracts::WorktreeInventory>()
    );
    println!(
        "WorktreeRemoval size: {}",
        std::mem::size_of::<goat2_contracts::WorktreeRemoval>()
    );
}

#[test]
fn inventory_rejects_missing_nullable_values_and_invalid_writes() {
    use goat2_contracts::{WorktreeInventory, WorktreeInventoryRow};
    let fixture = include_str!("fixtures/worktree_inventory/canonical.json");
    let value: serde_json::Value = serde_json::from_str(fixture).unwrap();
    for field in [
        "branch",
        "dirtyCount",
        "aheadCount",
        "projectId",
        "sizeBytes",
        "lastUsedAt",
        "cleanup",
    ] {
        let mut v = value["worktrees"][0].clone();
        v.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<WorktreeInventoryRow>(v).is_err(),
            "{field}"
        );
    }
    let mut inv: WorktreeInventory = serde_json::from_value(value).unwrap();
    inv.worktrees[0].size_bytes = Some(goat2_contracts::SafeInteger(9_007_199_254_740_992));
    assert!(serde_json::to_value(&inv).is_err());
    inv.worktrees[0].size_bytes = None;
    inv.worktrees[0].threads[0].title.0 = "x".repeat(257);
    assert!(serde_json::to_value(&inv).is_err());
}

#[test]
fn inventory_refuses_serialized_output_over_four_mib() {
    use goat2_contracts::WorktreeInventory;
    let mut inv: WorktreeInventory =
        serde_json::from_str(include_str!("fixtures/worktree_inventory/canonical.json")).unwrap();
    let mut row = inv.worktrees[0].clone();
    let mut thread = row.threads[0].clone();
    thread.title.0 = "x".repeat(256);
    row.threads = vec![thread; 100];
    let raw_row = serde_json::to_value(&row).unwrap();
    let raw = json!({"worktrees": vec![raw_row; 200], "snapshots":[], "truncated":false});
    assert!(serde_json::from_value::<WorktreeInventory>(raw).is_err());
    inv.worktrees = vec![row; 200];
    inv.snapshots.clear();
    assert!(serde_json::to_vec(&inv).is_err());
}

#[test]
fn snapshot_and_thread_check_both_read_and_write() {
    use goat2_contracts::{WorktreeInventoryThread, WorktreeSnapshotRow};
    let mut row: WorktreeSnapshotRow = serde_json::from_str(include_str!(
        "fixtures/worktree_snapshot_row/canonical.json"
    ))
    .unwrap();
    row.snapshot.head_sha.0 = "not-hex".into();
    assert!(serde_json::to_value(&row).is_err());
    let raw = json!({"threadId":"t", "worktreePath":"/repo/wt", "branch":null, "baseRef":null,
        "headSha":"z", "snapshotRef":"x", "snapshotSha":"abcd", "createdAt":"2026-11-30T00:00:00Z", "reason":"x", "restoredAt":null});
    assert!(serde_json::from_value::<WorktreeSnapshotRow>(raw).is_err());
    let mut thread: WorktreeInventoryThread = serde_json::from_str(include_str!(
        "fixtures/worktree_inventory_thread/canonical.json"
    ))
    .unwrap();
    thread.title.0 = " padded ".into();
    assert!(serde_json::to_value(thread).is_err());
}

#[test]
fn removal_checks_nulls_notes_and_branch_on_write() {
    use goat2_contracts::{ProjectText, WorktreeRemoval};
    let original: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/worktree_removal/canonical.json")).unwrap();
    for field in ["branch", "recoverablePath"] {
        let mut raw = original.clone();
        raw.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<WorktreeRemoval>(raw).is_err());
    }
    let mut removal: WorktreeRemoval = serde_json::from_value(original).unwrap();
    removal.notes = vec![goat2_contracts::InventoryNote("a".into()); 51];
    assert!(serde_json::to_value(&removal).is_err());
    removal.notes.clear();
    removal.branch = Some(ProjectText::parse(&"x".repeat(1025)).unwrap());
    assert!(serde_json::to_value(&removal).is_err());
}

#[test]
fn inventory_checks_all_list_bounds_on_write() {
    use goat2_contracts::WorktreeInventory;
    let mut inv: WorktreeInventory =
        serde_json::from_str(include_str!("fixtures/worktree_inventory/canonical.json")).unwrap();
    inv.worktrees[0].threads = vec![inv.worktrees[0].threads[0].clone(); 201];
    assert!(serde_json::to_value(&inv).is_err());
    inv.worktrees[0].threads.truncate(1);
    inv.snapshots = vec![inv.snapshots[0].clone(); 1001];
    assert!(serde_json::to_value(&inv).is_err());
    inv.snapshots.clear();
    inv.worktrees = vec![inv.worktrees[0].clone(); 1001];
    assert!(serde_json::to_value(&inv).is_err());
}

#[test]
fn timestamps_are_bounded_on_read_and_write() {
    use goat2_contracts::{IsoDateTime, WorktreeInventoryRow};
    let value: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/worktree_inventory_row/canonical.json"
    ))
    .unwrap();
    let long = format!("2026-11-30T00:00:00.{}Z", "1".repeat(70));
    let mut raw = value.clone();
    raw["lastUsedAt"] = json!(long);
    assert!(serde_json::from_value::<WorktreeInventoryRow>(raw).is_err());
    let mut row: WorktreeInventoryRow = serde_json::from_value(value).unwrap();
    row.last_used_at = Some(IsoDateTime(long));
    assert!(serde_json::to_value(row).is_err());
}

#[test]
fn paths_have_a_4096_utf16_unit_bound_on_read_and_write() {
    use goat2_contracts::{
        ProjectText, WorktreeInventoryRow, WorktreeRemoval, WorktreeSnapshotRow,
    };
    let max = format!("/{}", "x".repeat(4095));
    let over = format!("/{}", "x".repeat(4096));
    for (kind, key) in [("list_worktrees", "repo"), ("remove_worktree", "path")] {
        let mut raw = json!({"type":kind,"reqId":"r","clientRequestId":"k"});
        raw[key] = json!(max);
        assert!(serde_json::from_value::<ClientFrame>(raw.clone()).is_ok());
        raw[key] = json!(over);
        assert_eq!(
            serde_json::from_value::<ClientFrame>(raw)
                .unwrap_err()
                .to_string(),
            "invalid client frame"
        );
    }
    let mut row: WorktreeInventoryRow = serde_json::from_str(include_str!(
        "fixtures/worktree_inventory_row/canonical.json"
    ))
    .unwrap();
    row.path = ProjectText::parse(&over).unwrap();
    assert!(serde_json::to_value(&row).is_err());
    row.path = ProjectText::parse(&max).unwrap();
    row.repository = ProjectText::parse(&over).unwrap();
    assert!(serde_json::to_value(&row).is_err());
    let mut snapshot: WorktreeSnapshotRow = serde_json::from_str(include_str!(
        "fixtures/worktree_snapshot_row/canonical.json"
    ))
    .unwrap();
    snapshot.snapshot.worktree_path.0 = over.clone();
    assert!(serde_json::to_value(snapshot).is_err());
    let mut removal: WorktreeRemoval =
        serde_json::from_str(include_str!("fixtures/worktree_removal/canonical.json")).unwrap();
    removal.recoverable_path = Some(ProjectText::parse(&over).unwrap());
    assert!(serde_json::to_value(removal).is_err());
}

#[test]
fn inventory_branch_uses_project_text_normalization() {
    let mut row: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/worktree_inventory_row/canonical.json"
    ))
    .unwrap();
    row["branch"] = json!("  topic  ");
    let parsed: goat2_contracts::WorktreeInventoryRow = serde_json::from_value(row).unwrap();
    assert_eq!(parsed.branch.unwrap().as_str(), "topic");
}

#[test]
fn remove_worktree_rejects_invalid_selectors_on_write() {
    let mut frame: ClientFrame = serde_json::from_value(
        json!({"type":"remove_worktree","reqId":"r","clientRequestId":"k","path":"/repo/worktree"}),
    )
    .unwrap();
    assert!(serde_json::to_value(&frame).is_ok());
    if let ClientFrame::RemoveWorktree { thread_id, .. } = &mut frame {
        *thread_id = Some("thread".into());
        assert!(serde_json::to_value(&frame).is_err());
        if let ClientFrame::RemoveWorktree {
            path, thread_id, ..
        } = &mut frame
        {
            *path = None;
            *thread_id = None;
        }
    } else {
        panic!("wrong variant");
    }
    assert!(serde_json::to_value(&frame).is_err());
}

// P5-09: clean_worktree_build_artifacts is closed and needs a path; rows carry buildArtifacts only
// when the host looked (older rows without it still parse), and the lists keep their caps.
#[test]
fn build_artifacts_frame_and_row_field() {
    use goat2_contracts::{WorktreeBuildArtifacts, WorktreeBuildArtifactsCleanup};
    let frame = json!({"type":"clean_worktree_build_artifacts","reqId":"r","clientRequestId":"k","path":"/repo/wt"});
    let parsed = serde_json::from_value::<ClientFrame>(frame.clone()).unwrap();
    assert_eq!(parsed.client_request_id(), Some("k"));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
    for bad in [
        json!({"type":"clean_worktree_build_artifacts","reqId":"r","clientRequestId":"k"}),
        json!({"type":"clean_worktree_build_artifacts","reqId":"r","clientRequestId":"k","path":"/repo/wt","force":true}),
        json!({"type":"clean_worktree_build_artifacts","reqId":"r","clientRequestId":"k","path":"x".repeat(4097)}),
    ] {
        assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
    }
    let fixture = include_str!("fixtures/worktree_inventory/canonical.json");
    let mut value: serde_json::Value = serde_json::from_str(fixture).unwrap();
    let row = &mut value["worktrees"][0];
    let old: goat2_contracts::WorktreeInventoryRow = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(old.build_artifacts, None);
    assert!(
        serde_json::to_value(&old)
            .unwrap()
            .get("buildArtifacts")
            .is_none()
    );
    row["buildArtifacts"] =
        json!({"folders":["target","node_modules"],"bytes":4096,"dsymCount":64});
    let new: goat2_contracts::WorktreeInventoryRow = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(new.build_artifacts.as_ref().map(|a| a.dsym_count), Some(64));
    assert_eq!(serde_json::to_value(&new).unwrap(), *row);
    row["buildArtifacts"] = json!(null);
    assert!(serde_json::from_value::<goat2_contracts::WorktreeInventoryRow>(row.clone()).is_err());
    let many: Vec<String> = (0..41).map(|i| format!("f{i}")).collect();
    assert!(
        serde_json::from_value::<WorktreeBuildArtifacts>(
            json!({"folders":many,"bytes":null,"dsymCount":0})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<WorktreeBuildArtifacts>(
            json!({"folders":[""],"bytes":null,"dsymCount":0})
        )
        .is_err()
    );
    let done: WorktreeBuildArtifactsCleanup = serde_json::from_value(
        json!({"removed":["target"],"bytesFreed":null,"notes":["build: git tracks files in it"]}),
    )
    .unwrap();
    assert_eq!(done.removed.len(), 1);
}

#[test]
fn inventory_rows_accept_at_most_200_threads() {
    use goat2_contracts::{WorktreeInventoryRow, codegen::schema_value};
    let mut row: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/worktree_inventory_row/canonical.json"
    ))
    .unwrap();
    let schema = jsonschema::validator_for(&schema_value::<WorktreeInventoryRow>()).unwrap();
    for n in [200, 201] {
        row["threads"] = json!(vec![row["threads"][0].clone(); n]);
        assert_eq!(schema.is_valid(&row), n == 200);
        assert_eq!(
            serde_json::from_value::<WorktreeInventoryRow>(row.clone()).is_ok(),
            n == 200
        );
    }
}
