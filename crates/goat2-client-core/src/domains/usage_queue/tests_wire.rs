//! Real `goat2_contracts::ClientFrame` contract validation tests for all 41 wire frame builders
//! (`PAR-07` + `PAR-11` + `PAR-13` + `PAR-08` VCS/Memory slice).

use goat2_contracts::ClientFrame;
use serde_json::json;

use super::*;

fn assert_builds_valid_client_frame(frame_type: &str, params: serde_json::Value) -> ClientFrame {
    let built = build_client_frame(frame_type, &params.to_string())
        .unwrap_or_else(|err| panic!("builder failed for `{frame_type}`: {err}"));
    assert_eq!(built.schema_version, USAGE_QUEUE_SCHEMA_VERSION);
    assert_eq!(built.frame_type, frame_type);
    serde_json::from_str::<ClientFrame>(&built.frame_json).unwrap_or_else(|err| {
        panic!(
            "generated wire frame `{frame_type}` failed real goat2_contracts::ClientFrame deserialization: {err}\njson: {}",
            built.frame_json
        )
    })
}

#[test]
fn supported_frame_registry_covers_all_41_required_frames() {
    let all = supported_wire_frame_types();
    assert_eq!(all.len(), 41);
    assert_eq!(SUPPORTED_THREAD_QUEUE_FRAME_TYPES.len(), 17);
    assert_eq!(SUPPORTED_SUBSCRIPTION_FRAME_TYPES.len(), 8);
    assert_eq!(SUPPORTED_VCS_MEMORY_FRAME_TYPES.len(), 16);
}

#[test]
fn par07_all_17_thread_worktree_goal_and_queue_frames_validate_against_client_frame() {
    let machine = json!({ "nodeId": "mac-studio", "name": "Mac Studio" });

    assert!(matches!(
        assert_builds_valid_client_frame(
            "goal_control",
            json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "threadId": "thr-1",
                "action": "pause",
                "machine": machine
            })
        ),
        ClientFrame::GoalControl { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "persistence_control",
            json!({
                "reqId": "r2",
                "clientRequestId": "c2",
                "threadId": "thr-1",
                "action": "resume",
                "expectedRunId": "run-1",
                "machine": machine
            })
        ),
        ClientFrame::PersistenceControl { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "merge_back",
            json!({
                "reqId": "r3",
                "clientRequestId": "c3",
                "threadId": "thr-fork",
                "targetThreadId": "thr-origin",
                "runId": "run-9",
                "machine": machine
            })
        ),
        ClientFrame::MergeBack { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "restore_thread_workspace",
            json!({
                "reqId": "r4",
                "clientRequestId": "c4",
                "threadId": "thr-1",
                "mode": "restore",
                "machine": machine
            })
        ),
        ClientFrame::RestoreThreadWorkspace { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "change_thread_workspace",
            json!({
                "reqId": "r5",
                "clientRequestId": "c5",
                "threadId": "thr-1",
                "workspaceStrategy": { "type": "worktree", "baseRef": "goat2", "branch": "feat/x", "startFromOrigin": true },
                "expectedWorktreePath": "/Users/jun/worktrees/x",
                "expectedBranch": null,
                "machine": machine
            })
        ),
        ClientFrame::ChangeThreadWorkspace { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "reorder_queued",
            json!({
                "reqId": "r6",
                "clientRequestId": "c6",
                "threadId": "thr-1",
                "inputIds": ["in-2", "in-1"],
                "expectedQueueRevision": 7,
                "machine": machine
            })
        ),
        ClientFrame::ReorderQueued { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "promote_to_steer",
            json!({
                "reqId": "r7",
                "clientRequestId": "c7",
                "threadId": "thr-1",
                "inputId": "in-2",
                "machine": machine
            })
        ),
        ClientFrame::PromoteToSteer { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "stop_held_turn",
            json!({
                "reqId": "r8",
                "clientRequestId": "c8",
                "threadId": "thr-1",
                "nativeTurnId": "turn-42",
                "machine": machine
            })
        ),
        ClientFrame::StopHeldTurn { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "revert_checkpoint",
            json!({
                "reqId": "r9",
                "clientRequestId": "c9",
                "threadId": "thr-1",
                "turn": 3,
                "restoreFiles": true,
                "undo": false,
                "machine": machine
            })
        ),
        ClientFrame::RevertCheckpoint { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "approve_worktree_script",
            json!({
                "reqId": "r10",
                "clientRequestId": "c10",
                "threadId": "thr-1",
                "expectedRunId": "prep-1",
                "expectedDigest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "machine": machine
            })
        ),
        ClientFrame::ApproveWorktreeScript { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "resync_item",
            json!({
                "subId": "sub-1",
                "itemId": "item-1"
            })
        ),
        ClientFrame::ResyncItem { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "retry_thread",
            json!({
                "reqId": "r12",
                "clientRequestId": "c12",
                "threadId": "thr-1",
                "skipSetup": true,
                "expectedRunId": "run-1",
                "machine": machine
            })
        ),
        ClientFrame::RetryThread { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "edit_queued",
            json!({
                "reqId": "r13",
                "clientRequestId": "c13",
                "threadId": "thr-1",
                "inputId": "in-1",
                "text": "updated queued prompt",
                "expectedQueueRevision": 8,
                "machine": machine
            })
        ),
        ClientFrame::EditQueued { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "resume_queue",
            json!({
                "reqId": "r14",
                "clientRequestId": "c14",
                "threadId": "thr-1",
                "expectedQueueRevision": 9,
                "machine": machine
            })
        ),
        ClientFrame::ResumeQueue { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "stop_agents",
            json!({
                "reqId": "r15",
                "clientRequestId": "c15",
                "threadId": "thr-1",
                "targets": [
                    { "kind": "thread", "threadId": "thr-child", "expectedRunId": "run-c" },
                    { "kind": "native", "driver": "claudeAgent", "subagentId": "sub-1", "expectedRunId": "run-p" }
                ],
                "machine": machine
            })
        ),
        ClientFrame::StopAgents { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "get_turn_item",
            json!({
                "reqId": "r16",
                "clientRequestId": "c16",
                "threadId": "thr-1",
                "itemId": "item-9",
                "runId": "run-2",
                "machine": machine
            })
        ),
        ClientFrame::GetTurnItem { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "set_machine_interest",
            json!({
                "reqId": "r17",
                "clientRequestId": "c17",
                "machine": machine,
                "level": "focus"
            })
        ),
        ClientFrame::SetMachineInterest { .. }
    ));
}

#[test]
fn par11_all_8_live_subscription_frames_validate_against_client_frame() {
    let machine = json!({ "nodeId": "mac-studio", "name": "Mac Studio" });

    assert!(matches!(
        assert_builds_valid_client_frame(
            "subscribe_pull_request",
            json!({
                "subId": "s1",
                "cwd": "/work/repo",
                "pullRequest": { "host": "github.com", "repository": "goat-si/goat", "number": 42 },
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::SubscribePullRequest { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "subscribe_pull_request_refreshes",
            json!({ "subId": "s2" })
        ),
        ClientFrame::SubscribePullRequestRefreshes { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "subscribe_vcs_branch",
            json!({
                "subId": "s3",
                "cwd": "/work/repo",
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::SubscribeVcsBranch { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "subscribe_vcs_status",
            json!({
                "subId": "s4",
                "cwd": "/work/repo",
                "threadId": "thr-1",
                "includePr": false,
                "includeBranchChanges": true,
                "machine": machine
            })
        ),
        ClientFrame::SubscribeVcsStatus { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "subscribe_workspace",
            json!({
                "subId": "s5",
                "cwd": "/work/repo",
                "directories": ["", "crates", "apps/mobile-ios"],
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::SubscribeWorkspace { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame("subscribe_usage", json!({ "subId": "s6" })),
        ClientFrame::SubscribeUsage { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame("subscribe_fleet_usage", json!({ "subId": "s7" })),
        ClientFrame::SubscribeFleetUsage { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame("subscribe_project_clones", json!({ "subId": "s8" })),
        ClientFrame::SubscribeProjectClones { .. }
    ));
}

#[test]
fn par13_and_par08_all_16_git_workspace_vcs_memory_frames_validate_against_client_frame() {
    let machine = json!({ "nodeId": "mac-studio", "name": "Mac Studio" });

    assert!(matches!(
        assert_builds_valid_client_frame(
            "git_delete_branch",
            json!({
                "reqId": "g1",
                "clientRequestId": "gc1",
                "cwd": "/work/repo",
                "branch": "feat/old",
                "force": false,
                "threadId": "thr-1",
                "cwdOnlyIntent": "project",
                "machine": machine
            })
        ),
        ClientFrame::GitDeleteBranch { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "git_prepare_pull_request_thread",
            json!({
                "reqId": "g2",
                "clientRequestId": "gc2",
                "cwd": "/work/repo",
                "reference": 42,
                "mode": "worktree",
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::GitPreparePullRequestThread { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "pull_request_diff_file_contents",
            json!({
                "reqId": "g3",
                "clientRequestId": "gc3",
                "cwd": "/work/repo",
                "pullRequest": { "host": "github.com", "repository": "goat-si/goat", "number": 42 },
                "commit": "abcdef123456",
                "changeType": "rename-changed",
                "oldPath": "src/a.rs",
                "newPath": "src/b.rs",
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::PullRequestDiffFileContents { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "vcs_refresh_upstream",
            json!({
                "reqId": "g4",
                "clientRequestId": "gc4",
                "cwd": "/work/repo",
                "threadId": "thr-1",
                "includePr": true,
                "includeBranchChanges": true,
                "machine": machine
            })
        ),
        ClientFrame::VcsRefreshUpstream { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "vcs_commits",
            json!({
                "reqId": "g5",
                "threadId": "thr-1",
                "runId": "run-1",
                "machine": machine
            })
        ),
        ClientFrame::VcsCommits { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "vcs_patch",
            json!({
                "reqId": "g6",
                "threadId": "thr-1",
                "from": "1111111111111111111111111111111111111111",
                "to": "2222222222222222222222222222222222222222",
                "paths": ["src/a.rs", "src/b.rs"],
                "ignoreWhitespace": false,
                "machine": machine
            })
        ),
        ClientFrame::VcsPatch { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "workspace_git_status",
            json!({
                "reqId": "g7",
                "clientRequestId": "gc7",
                "cwd": "/work/repo",
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::WorkspaceGitStatus { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "workspace_search_contents",
            json!({
                "reqId": "g8",
                "clientRequestId": "gc8",
                "input": {
                    "cwd": "/work/repo",
                    "query": "fn main",
                    "limit": 100,
                    "caseSensitive": false,
                    "wholeWord": true,
                    "useRegex": false
                },
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::WorkspaceSearchContents { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "workspace_write_file",
            json!({
                "reqId": "g9",
                "clientRequestId": "gc9",
                "cwd": "/work/repo",
                "threadId": "thr-1",
                "relativePath": "src/main.rs",
                "contents": "fn main() {}\n",
                "expectedVersion": "v1:abc",
                "textFormat": { "encoding": "utf-8", "bom": false, "lineEnding": "lf" },
                "machine": machine
            })
        ),
        ClientFrame::WorkspaceWriteFile { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "browse_directory",
            json!({
                "reqId": "g10",
                "clientRequestId": "gc10",
                "partialPath": "./src",
                "cwd": "/work/repo",
                "machine": machine
            })
        ),
        ClientFrame::BrowseDirectory { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "forge_providers",
            json!({
                "reqId": "g11",
                "clientRequestId": "gc11",
                "cwd": "/work/repo",
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::ForgeProviders { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "publish_repository",
            json!({
                "reqId": "g12",
                "clientRequestId": "gc12",
                "cwd": "/work/repo",
                "provider": "github",
                "repository": "goat-si/goat",
                "expectedAccount": "goat-si",
                "visibility": "private",
                "remoteName": "origin",
                "protocol": "ssh",
                "threadId": "thr-1",
                "machine": machine
            })
        ),
        ClientFrame::PublishRepository { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "memory_search",
            json!({
                "reqId": "g13",
                "clientRequestId": "gc13",
                "query": "Rust host",
                "scope": "project",
                "projectKey": "goat2",
                "threadId": "thr-1",
                "limit": 20,
                "machine": machine
            })
        ),
        ClientFrame::MemorySearch { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "memory_effective_prompt",
            json!({
                "reqId": "g14",
                "clientRequestId": "gc14",
                "botId": "ops-bot",
                "machine": machine
            })
        ),
        ClientFrame::MemoryEffectivePrompt { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "memory_external_sources",
            json!({
                "reqId": "g15",
                "clientRequestId": "gc15",
                "machine": machine
            })
        ),
        ClientFrame::MemoryExternalSources { .. }
    ));

    assert!(matches!(
        assert_builds_valid_client_frame(
            "memory_list_history_runs",
            json!({
                "reqId": "g16",
                "clientRequestId": "gc16",
                "limit": 20,
                "kind": "dreaming",
                "machine": machine
            })
        ),
        ClientFrame::MemoryListHistoryRuns { .. }
    ));
}

#[test]
fn closed_schema_builders_reject_unknown_fields_and_invalid_constraints() {
    // Unknown field rejected.
    assert!(
        build_client_frame(
            "goal_control",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "threadId": "thr-1",
                "action": "pause",
                "unexpected": true
            })
            .to_string()
        )
        .is_err()
    );

    // Invalid SHA-256 digest rejected.
    assert!(
        build_client_frame(
            "approve_worktree_script",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "threadId": "thr-1",
                "expectedRunId": "prep-1",
                "expectedDigest": "NOT-A-SHA256"
            })
            .to_string()
        )
        .is_err()
    );

    // Duplicate stop_agents target rejected.
    assert!(
        build_client_frame(
            "stop_agents",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "threadId": "thr-1",
                "targets": [
                    { "kind": "thread", "threadId": "thr-c", "expectedRunId": "run-1" },
                    { "kind": "thread", "threadId": "thr-c", "expectedRunId": "run-2" }
                ]
            })
            .to_string()
        )
        .is_err()
    );

    // Out-of-bounds workspace_search_contents limit rejected.
    assert!(
        build_client_frame(
            "workspace_search_contents",
            &json!({
                "reqId": "r1",
                "clientRequestId": "c1",
                "input": {
                    "cwd": "/work/repo",
                    "query": "fn main",
                    "limit": 501,
                    "caseSensitive": false,
                    "wholeWord": false,
                    "useRegex": false
                }
            })
            .to_string()
        )
        .is_err()
    );

    // Unsupported frame type rejected.
    assert!(matches!(
        build_client_frame("not_a_real_frame", "{}"),
        Err(UsageQueueError::UnsupportedFrameType { .. })
    ));
}
