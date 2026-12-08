use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_contracts::limits::{TOOL_OUTPUT_BLOB_MAX_BYTES, TOOL_OUTPUT_EARLIER_MARKER};
use goat2_contracts::{ItemCompleted, ItemId, TurnItemBody};

fn test_host(dir: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

/// A cards subscriber away for any number of read marks gets every one when it resumes: the
/// record keeps one entry per thread and drops none (review: a capped log lost the oldest).
#[test]
fn read_marks_for_resuming_subscribers_are_never_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let head = host.store().card_head();
    for n in 0..1100 {
        host.note_read_refreshed(&ThreadId::new(format!("t{n}")));
    }
    // Marking a thread again keeps one entry for it.
    host.note_read_refreshed(&ThreadId::from("t0"));
    let since = host.read_refreshed_since(head);
    assert_eq!(since.len(), 1100);
    assert!(since.contains(&ThreadId::from("t0")));
    assert!(since.contains(&ThreadId::from("t1099")));
    assert!(host.read_refreshed_since(head + 1).is_empty());
}

fn completed(thread: &ThreadId, id: &str, body: TurnItemBody) -> LogEvent {
    let mut item = crate::engine::fake::assistant_item(thread, &ItemId::new(id), "turn", "x");
    item.body = body;
    LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: "r".into(),
        item,
        engine_locator: None,
        blob: None,
    }))
}

/// Lane E fix-forward (P2-B cc-02 review P2): the host moves a tool's output out of the item
/// and never clones it. The original of an output the seal changed (here: cut) is kept for the
/// reseal as the very allocation the engine handed over; an unchanged output keeps none.
#[test]
fn the_original_is_moved_and_kept_only_for_a_changed_output() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::new("t");
    let command = "make: line\n".repeat(60_000);
    let dynamic = "tool text ".repeat(60_000);
    let (command_at, dynamic_at) = (command.as_ptr(), dynamic.as_ptr());
    let mut events = vec![
        completed(
            &thread,
            "cmd",
            TurnItemBody::CommandExecution {
                input: "make".into(),
                command_actions: None,
                output: Some(command),
                output_omitted: None,
                output_indicates_failure: None,
                exit_code: None,
            },
        ),
        completed(
            &thread,
            "small",
            TurnItemBody::CommandExecution {
                input: "true".into(),
                command_actions: None,
                output: Some("ok\n".into()),
                output_omitted: None,
                output_indicates_failure: None,
                exit_code: None,
            },
        ),
        completed(
            &thread,
            "dyn",
            TurnItemBody::DynamicTool {
                tool_name: Some("t".into()),
                input: serde_json::Value::Null,
                output: Some(serde_json::Value::String(dynamic)),
                output_omitted: None,
                tool_summary: None,
                output_meta: None,
            },
        ),
    ];
    let sealed = host.seal_tool_outputs(&mut events);
    let kept: Vec<(usize, *const u8)> = sealed
        .originals
        .iter()
        .map(|(at, original)| match original {
            ToolOutput::Command(text) | ToolOutput::FileChangePatch(text) => (*at, text.as_ptr()),
            ToolOutput::Dynamic(serde_json::Value::String(text)) => (*at, text.as_ptr()),
            ToolOutput::Dynamic(other) => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kept, vec![(0, command_at), (2, dynamic_at)]);
    for event in &events {
        let LogEvent::ItemCompleted(done) = event else {
            unreachable!()
        };
        match &done.item.body {
            TurnItemBody::CommandExecution {
                output: Some(o), ..
            } => assert!(o.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES),
            TurnItemBody::DynamicTool {
                output: Some(v), ..
            } => assert!(v.to_string().len() <= TOOL_OUTPUT_BLOB_MAX_BYTES),
            other => panic!("{other:?}"),
        }
    }
}

/// Review r1 P1 (fix-forward): an output the seal changed without cutting it (an earlier value
/// or a ruleset token redacted inside it) can split a value registered after the before-lock
/// pass; the guarded exact-match pass cannot see a split value, so the reseal starts from the
/// original. Commands, dynamic strings and keys.
#[test]
fn a_late_value_split_by_an_earlier_redaction_is_resealed() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::new("t");
    let _middle = host.register_approval_value("middle-value-0042").unwrap();
    let command = |text: &str| TurnItemBody::CommandExecution {
        input: "cat".into(),
        command_actions: None,
        output: Some(text.into()),
        output_omitted: None,
        output_indicates_failure: None,
        exit_code: None,
    };
    let dynamic = |value: serde_json::Value| TurnItemBody::DynamicTool {
        tool_name: Some("t".into()),
        input: serde_json::Value::Null,
        output: Some(value),
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    };
    let mut events = vec![
        completed(
            &thread,
            "a",
            command("out PREFIX-middle-value-0042-SUFFIX end"),
        ),
        completed(
            &thread,
            "b",
            command("out LATEPART-Bearer abcdefgh12345678-TAIL end"),
        ),
        completed(
            &thread,
            "c",
            dynamic(
                serde_json::json!({"PREFIX-middle-value-0042-SUFFIX": "v", "s": "x PREFIX-middle-value-0042-SUFFIX"}),
            ),
        ),
    ];
    let sealed = host.seal_tool_outputs(&mut events);
    let _late = host
        .register_approval_value("PREFIX-middle-value-0042-SUFFIX")
        .unwrap();
    let _late_token = host
        .register_approval_value("LATEPART-Bearer abcdefgh12345678-TAIL")
        .unwrap();
    let _publication = host.inner.secrets.approval_values().publication();
    host.reseal_tool_outputs(&mut events, sealed);
    host.redact_approval_events(&mut events);
    for event in &events {
        let LogEvent::ItemCompleted(done) = event else {
            unreachable!()
        };
        let kept = match &done.item.body {
            TurnItemBody::CommandExecution {
                output: Some(o), ..
            } => o.clone(),
            TurnItemBody::DynamicTool {
                output: Some(v), ..
            } => v.to_string(),
            other => panic!("{other:?}"),
        };
        for piece in ["PREFIX", "SUFFIX", "LATEPART", "TAIL"] {
            assert!(!kept.contains(piece), "{piece} kept in {kept}");
        }
    }
}

const SECRET: &str = "late-registered-mcp-secret-0123456789abcdef";

/// Review P0: a value registered after the before-lock pass, lying across the 256 KiB cut,
/// leaves only a piece of itself in the kept part; the guarded pass reseals from the original.
#[test]
fn a_value_registered_between_the_passes_never_leaves_a_piece() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let thread = ThreadId::new("t");
    // A command keeps its end: the secret ends 20 bytes into the kept tail.
    let kept = TOOL_OUTPUT_BLOB_MAX_BYTES - TOOL_OUTPUT_EARLIER_MARKER.len();
    let output = format!("{}{SECRET}{}", "x".repeat(1000), "y".repeat(kept - 20));
    let mut item = crate::engine::fake::assistant_item(&thread, &ItemId::new("cmd"), "turn", "x");
    item.body = TurnItemBody::CommandExecution {
        input: "cat".into(),
        command_actions: None,
        output: Some(output),
        output_omitted: None,
        output_indicates_failure: None,
        exit_code: None,
    };
    let mut events = vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: "r".into(),
        item,
        engine_locator: None,
        blob: None,
    }))];
    let sealed = host.seal_tool_outputs(&mut events);
    let _live = host.register_approval_value(SECRET).unwrap();
    let _publication = host.inner.secrets.approval_values().publication();
    host.reseal_tool_outputs(&mut events, sealed);
    host.redact_approval_events(&mut events);
    let LogEvent::ItemCompleted(done) = &events[0] else {
        unreachable!()
    };
    let TurnItemBody::CommandExecution {
        output: Some(output),
        ..
    } = &done.item.body
    else {
        panic!("output")
    };
    assert!(output.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES);
    assert!(output.starts_with(TOOL_OUTPUT_EARLIER_MARKER));
    assert!(
        !output.contains(&SECRET[SECRET.len() - 12..]),
        "the secret's tail was kept"
    );
    assert!(output.ends_with("yyy"));
}

#[test]
fn file_change_patch_late_registered_value_never_leaks() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::new("t");
    // Value spans a ruleset-matched bearer token so pass 1 splits it; pass 2 must reseal from
    // the untouched original. Also test a multi-line live value spanning two `+` diff lines.
    let split_secret = "PREFIX Bearer abcdefgh12345678 SUFFIX";
    let multiline_secret = "LIVE_LINE_ONE_98765\nLIVE_LINE_TWO_54321";
    let patch = format!(
        "diff --git a/950_doc.md b/950_doc.md\n\
             new file mode 100644\n\
             --- /dev/null\n\
             +++ b/950_doc.md\n\
             @@ -0,0 +1,4 @@\n\
             +ok line\n\
             +{split_secret}\n\
             +LIVE_LINE_ONE_98765\n\
             +LIVE_LINE_TWO_54321\n"
    );
    let mut item = crate::engine::fake::assistant_item(&thread, &ItemId::new("fc"), "turn", "x");
    item.body = TurnItemBody::FileChange {
        file_name: "950_doc.md".into(),
        additions: Some(4),
        deletions: Some(0),
        diff_str: None,
        patch: Some(patch),
        patch_omitted: None,
        changes: None,
    };
    let mut events = vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
        run_id: "r".into(),
        item,
        engine_locator: None,
        blob: None,
    }))];
    let sealed = host.seal_tool_outputs(&mut events);
    let _live_split = host.register_approval_value(split_secret).unwrap();
    let _live_multi = host.register_approval_value(multiline_secret).unwrap();
    let _publication = host.inner.secrets.approval_values().publication();
    host.reseal_tool_outputs(&mut events, sealed);
    host.redact_approval_events(&mut events);
    let LogEvent::ItemCompleted(done) = &events[0] else {
        unreachable!()
    };
    let TurnItemBody::FileChange {
        patch: Some(kept), ..
    } = &done.item.body
    else {
        panic!("expected sealed FileChange.patch: {:?}", done.item.body);
    };
    assert!(kept.contains("+ok line\n"), "{kept}");
    for leak in [
        "PREFIX",
        "SUFFIX",
        "abcdefgh12345678",
        "LIVE_LINE_ONE_98765",
        "LIVE_LINE_TWO_54321",
    ] {
        assert!(!kept.contains(leak), "{leak} leaked in {kept}");
    }
}

#[tokio::test]
async fn revert_checkpoint_restores_worktree_and_leaves_main_checkout_and_untracked_files_untouched()
 {
    use crate::api::WsHost;
    use goat2_contracts::{FollowUpMode, ThreadCard, ThreadCreated};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let worktree = dir.path().join("wt");
    let missing_worktree = dir.path().join("wt-cleaned-up");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-q", "-m", "init"][..],
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "goat2/wt",
            worktree.to_str().unwrap(),
        ][..],
    ] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }

    let fake = FakeEngine::new(FakeScript::default());
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let make_created = |title: &str, workspace: Option<goat2_contracts::ThreadWorkspace>| {
        let mut card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        // Managed worktree thread keeps engine.cwd as the main checkout while
        // workspace.worktreePath points to the worktree.
        card.engine.cwd = repo.to_string_lossy().into_owned();
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: title.into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace,
            client_request_id: None,
            request_hash: None,
            engine: card.engine,
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        }
    };
    let wt_workspace: goat2_contracts::ThreadWorkspace =
        serde_json::from_value(serde_json::json!({
            "mode": "worktree",
            "root": repo.to_string_lossy(),
            "worktreePath": worktree.to_string_lossy(),
            "branch": "goat2/wt",
            "baseRef": "main",
            "managed": true,
            "preparation": null
        }))
        .unwrap();
    let missing_wt_workspace: goat2_contracts::ThreadWorkspace =
        serde_json::from_value(serde_json::json!({
            "mode": "worktree",
            "root": repo.to_string_lossy(),
            "worktreePath": missing_worktree.to_string_lossy(),
            "branch": "goat2/wt-gone",
            "baseRef": "main",
            "managed": true,
            "preparation": null
        }))
        .unwrap();
    let t_wt = ThreadId::new("thr-wt-revert-ok");
    let t_wt_missing = ThreadId::new("thr-wt-missing");
    let t_main = ThreadId::new("thr-main-ok");
    store
        .create(&t_wt, make_created("wt", Some(wt_workspace)))
        .unwrap();
    store
        .create(
            &t_wt_missing,
            make_created("wt-missing", Some(missing_wt_workspace)),
        )
        .unwrap();
    store.create(&t_main, make_created("main", None)).unwrap();

    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store.clone(), Arc::new(fake.clone()), stall).unwrap();
    host.start(&[]).await.unwrap();

    // Capture turn-1 checkpoint for the worktree thread IN ITS WORKTREE, and for the main
    // thread in the main checkout.
    let wt_cwd = worktree.to_string_lossy().into_owned();
    let main_cwd = repo.to_string_lossy().into_owned();

    let wt_run = RunId::new("run-wt-1");
    host.inner
        .forge
        .checkpoints()
        .before_run_with(
            &t_wt,
            &wt_cwd,
            &wt_run,
            crate::checkpoint::PreviousRun::None,
        )
        .await;
    std::fs::write(worktree.join("a.txt"), "wt-v1\n").unwrap();
    host.inner
        .forge
        .checkpoints()
        .after_run(&t_wt, &wt_cwd, &wt_run);
    for _ in 0..200 {
        if host
            .inner
            .forge
            .checkpoints()
            .has_checkpoint(&t_wt, &wt_cwd, 1)
            .await
        {
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        host.inner
            .forge
            .checkpoints()
            .has_checkpoint(&t_wt, &wt_cwd, 1)
            .await
    );

    let main_run = RunId::new("run-main-1");
    host.inner
        .forge
        .checkpoints()
        .before_run_with(
            &t_main,
            &main_cwd,
            &main_run,
            crate::checkpoint::PreviousRun::None,
        )
        .await;
    std::fs::write(repo.join("a.txt"), "main-v1\n").unwrap();
    host.inner
        .forge
        .checkpoints()
        .after_run(&t_main, &main_cwd, &main_run);
    for _ in 0..200 {
        if host
            .inner
            .forge
            .checkpoints()
            .has_checkpoint(&t_main, &main_cwd, 1)
            .await
        {
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        host.inner
            .forge
            .checkpoints()
            .has_checkpoint(&t_main, &main_cwd, 1)
            .await
    );

    // Dirty BOTH checkouts, including an UNTRACKED owner file in the main checkout (the deleter
    // half) and an untracked file in the worktree.
    std::fs::write(worktree.join("a.txt"), "wt-v2-dirty\n").unwrap();
    std::fs::write(worktree.join("wt-untracked.txt"), "clean me\n").unwrap();
    std::fs::write(repo.join("a.txt"), "v2-owner-edit\n").unwrap();
    std::fs::write(repo.join("owner-untracked.txt"), "keep me in main\n").unwrap();
    let main_tracked_before = std::fs::read(repo.join("a.txt")).unwrap();
    let main_untracked_before = std::fs::read(repo.join("owner-untracked.txt")).unwrap();

    let revert = |tid: &ThreadId, key: &str| -> goat2_contracts::ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "revert_checkpoint",
            "reqId": format!("r-{key}"),
            "clientRequestId": key,
            "threadId": tid,
            "turn": 1,
            "restoreFiles": true
        }))
        .unwrap()
    };

    // Worktree thread revert restores files inside the worktree and leaves the main checkout
    // (both tracked and untracked files) byte-identical.
    let wt_ok = host
        .command(revert(&t_wt, "rev-wt"))
        .await
        .expect("worktree thread revert must succeed in its worktree");
    assert!(wt_ok.checkpoint_revert.unwrap().restored_files);
    assert_eq!(
        std::fs::read_to_string(worktree.join("a.txt")).unwrap(),
        "wt-v1\n",
        "worktree tracked file must be restored"
    );
    assert!(
        !worktree.join("wt-untracked.txt").exists(),
        "worktree post-turn untracked file must be cleaned"
    );
    assert_eq!(
        std::fs::read(repo.join("a.txt")).unwrap(),
        main_tracked_before,
        "main checkout tracked file must be byte-identical after worktree revert"
    );
    assert_eq!(
        std::fs::read(repo.join("owner-untracked.txt")).unwrap(),
        main_untracked_before,
        "main checkout untracked file must survive worktree revert"
    );

    // Cleaned-up / missing worktree refuses file restore and tells the user conversation
    // rewind still works, leaving the main checkout untouched.
    let missing_err = host
        .command(revert(&t_wt_missing, "rev-wt-missing"))
        .await
        .expect_err("removed worktree file restore must be refused");
    let missing_text = format!("{missing_err:?}");
    assert!(
        missing_text.contains("Rewinding the conversation still works"),
        "{missing_text}"
    );
    assert_eq!(
        std::fs::read(repo.join("a.txt")).unwrap(),
        main_tracked_before,
    );
    assert_eq!(
        std::fs::read(repo.join("owner-untracked.txt")).unwrap(),
        main_untracked_before,
    );

    // Project-folder thread still reverts the main checkout.
    let ok = host
        .command(revert(&t_main, "rev-main"))
        .await
        .expect("project-folder thread still reverts");
    assert!(ok.checkpoint_revert.unwrap().restored_files);
    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).unwrap(),
        "main-v1\n"
    );
}

#[tokio::test]
async fn removed_worktree_refuses_revert_file_write_terminal_child_launch_and_worktree_list() {
    use crate::api::{Caller, McpHost, WorktreeListArgs, WsHost, thread_start_input};
    use goat2_contracts::{FollowUpMode, ProjectId, ThreadCard, ThreadCreated};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let worktree = dir.path().join("wt-removed");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(repo.join("a.txt"), "main-tracked\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-q", "-m", "init"][..]] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(repo.join("owner-untracked.txt"), "keep-me\n").unwrap();
    let main_tracked_before = std::fs::read(repo.join("a.txt")).unwrap();
    let main_untracked_before = std::fs::read(repo.join("owner-untracked.txt")).unwrap();

    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(
        opts,
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Register a project pointing at the main checkout so worktree_list has a project_id.
    let project_res = host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "create_project",
                "reqId": "r-proj",
                "clientRequestId": "k-proj",
                "title": "Main Repo",
                "workspaceRoot": repo.to_string_lossy(),
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let project_id: ProjectId = project_res.project_created.unwrap().project.id;

    // Create a worktree thread whose worktree directory does not exist (removed/cleaned up).
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = repo.to_string_lossy().into_owned();
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
        "mode": "worktree",
        "root": repo.to_string_lossy(),
        "worktreePath": worktree.to_string_lossy(),
        "branch": "goat2/removed",
        "baseRef": "main",
        "managed": true,
        "preparation": null
    }))
    .unwrap();
    let tid = ThreadId::new("thr-removed-wt");
    store
        .create(
            &tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "removed-wt".into(),
                project_id: Some(project_id),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(workspace),
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
            },
        )
        .unwrap();

    // 1. Revert is refused with readable worktree-missing + conversation-rewind guidance.
    let rev_err = host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "revert_checkpoint",
                "reqId": "r-rev",
                "clientRequestId": "k-rev",
                "threadId": tid,
                "turn": 1,
                "restoreFiles": true
            }))
            .unwrap(),
        )
        .await
        .expect_err("revert on removed worktree must fail");
    let rev_text = format!("{rev_err:?}");
    assert!(rev_text.contains("no longer exists"), "{rev_text}");
    assert!(
        rev_text.contains("Rewinding the conversation still works"),
        "{rev_text}"
    );

    // 2. Host file write is refused for both the main checkout and the removed worktree.
    for (key, target) in [
        ("k-write-main", repo.to_string_lossy().into_owned()),
        ("k-write-wt", worktree.to_string_lossy().into_owned()),
    ] {
        let write_err = host
            .command(
                serde_json::from_value(serde_json::json!({
                    "type": "workspace_write_file",
                    "reqId": format!("r-{key}"),
                    "clientRequestId": key,
                    "cwd": target,
                    "threadId": tid,
                    "relativePath": "a.txt",
                    "contents": "overwritten\n"
                }))
                .unwrap(),
            )
            .await
            .expect_err("workspace_write_file must refuse when worktree is removed");
        assert_eq!(write_err.reason, "not_available");
    }

    // 3. Terminal start is refused.
    let term_err = crate::terminal::ws::open(
        &host,
        host.inner.files.terminals(),
        "k-term",
        &tid,
        None,
        None,
        80,
        24,
    )
    .await
    .expect_err("terminal start must refuse when worktree is removed");
    assert!(
        term_err.message.contains("no longer exists"),
        "{term_err:?}"
    );

    // 4. Child launch inheriting parent cwd is refused with worktree_missing.
    let active_run = RunId::new("run-1");
    host.inner.runtime.lock().unwrap().insert(
        tid.clone(),
        super::Runtime {
            active_run: Some(active_run.clone()),
            session_alive: true,
            process_generation: 1,
            ..super::Runtime::default()
        },
    );
    let caller = Caller {
        thread_id: tid.clone(),
        run_id: active_run,
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let child_res = host
        .thread_start(&caller, thread_start_input("do child task"))
        .await;
    assert_eq!(
        child_res.error().map(|e| e.reason.as_str()),
        Some("worktree_missing"),
        "{child_res:?}"
    );

    // 5. worktree_list (mcp_ops.rs:2447) returns worktree_missing instead of main checkout refs.
    let refs_res = host
        .worktree_list(
            &caller,
            WorktreeListArgs {
                thread_id: Some(tid.clone()),
                query: None,
                cursor: None,
                limit: None,
                ref_kind: None,
                include_matching_remote_refs: None,
            },
        )
        .await;
    assert_eq!(
        refs_res.error().map(|e| e.reason.as_str()),
        Some("worktree_missing"),
        "{refs_res:?}"
    );

    // 6. vcs_diff (D31 item 1) returns Unavailable with the readable missing-worktree message
    //    and never leaks main-checkout sentinel files.
    let diff = crate::checkpoint::serve_diff(
        host.store().as_ref(),
        host.inner.forge.checkpoints(),
        &tid,
        &goat2_contracts::DiffScope::Uncommitted,
        None,
        false,
        None,
    )
    .await
    .expect("serve_diff returns a DiffList for an existing thread");
    assert_eq!(diff.state, goat2_contracts::DiffListState::Unavailable);
    assert!(
        diff.message
            .as_deref()
            .is_some_and(|m| m.contains("no longer exists")),
        "{diff:?}"
    );
    assert!(
        diff.files.is_empty(),
        "missing worktree must never leak main checkout files: {:?}",
        diff.files
    );

    // 7. Main checkout tracked AND untracked files are byte-identical.
    assert_eq!(
        std::fs::read(repo.join("a.txt")).unwrap(),
        main_tracked_before
    );
    assert_eq!(
        std::fs::read(repo.join("owner-untracked.txt")).unwrap(),
        main_untracked_before
    );
}

#[tokio::test]
async fn revert_checkpoint_blocks_same_and_sibling_thread_engine_starts_past_baseline_budget() {
    use crate::api::WsHost;
    use goat2_contracts::{FollowUpMode, ThreadCard, ThreadCreated};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        let status = goat2_host_testkit::git()
            .current_dir(&repo)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-q", "-m", "init"][..]] {
        let status = goat2_host_testkit::git()
            .current_dir(&repo)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }

    let fake = FakeEngine::new(FakeScript::default());
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let make_created = |title: &str| {
        let mut card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.engine.cwd = repo.to_string_lossy().into_owned();
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: title.into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: None,
            request_hash: None,
            engine: card.engine,
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
        }
    };
    let t1 = ThreadId::new("thr-restore-1");
    let t2 = ThreadId::new("thr-restore-2");
    store.create(&t1, make_created("t1")).unwrap();
    store.create(&t2, make_created("t2")).unwrap();

    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store.clone(), Arc::new(fake.clone()), stall).unwrap();
    host.start(&[]).await.unwrap();

    // Capture turn 0 (v0) and turn 1 (v1), then dirty workspace to v2.
    let r1 = RunId::new("run-ckpt-1");
    host.inner
        .forge
        .checkpoints()
        .before_run_with(
            &t1,
            &repo.to_string_lossy(),
            &r1,
            crate::checkpoint::PreviousRun::None,
        )
        .await;
    std::fs::write(repo.join("a.txt"), "v1\n").unwrap();
    host.inner
        .forge
        .checkpoints()
        .after_run(&t1, &repo.to_string_lossy(), &r1);
    for _ in 0..100 {
        if host
            .inner
            .forge
            .checkpoints()
            .has_checkpoint(&t1, &repo.to_string_lossy(), 1)
            .await
        {
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::write(repo.join("a.txt"), "v2\n").unwrap();

    // Shorten baseline budget to 50 ms so any budgeted lock wait would time out rapidly.
    host.inner
        .forge
        .checkpoints()
        .set_baseline_budget_for_test(Duration::from_millis(50));
    let (entered_rx, release_tx) = host.inner.forge.checkpoints().arm_restore_pause();
    let (_, card_updates) = store.subscribe_cards(None);

    // Start revert_checkpoint on t1 and pause it mid-restore after RestoringGuard is active.
    let revert_host = host.clone();
    let revert_t1 = t1.clone();
    let revert_task = tokio::spawn(async move {
        let frame: goat2_contracts::ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "revert_checkpoint",
            "reqId": "r-rev",
            "clientRequestId": "rev-hold",
            "threadId": revert_t1,
            "turn": 1,
            "restoreFiles": true
        }))
        .unwrap();
        revert_host.command(frame).await
    });
    entered_rx.await.expect("restore entered paused gate");

    // Attempt to start turns on BOTH t1 (same thread) and t2 (sibling thread in same folder).
    for (idx, tid) in [(&t1, "send-t1"), (&t2, "send-t2")].into_iter().enumerate() {
        let send: goat2_contracts::ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "send_input",
            "reqId": format!("r-s-{idx}"),
            "clientRequestId": tid.1,
            "threadId": tid.0,
            "text": format!("hello {idx}"),
            "mode": "followup"
        }))
        .unwrap();
        host.command(send).await.expect("send_input queued");
    }

    // Wait 5x longer than the 50 ms baseline budget: NEITHER engine may start during restore!
    // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        fake.turn_attempts().is_empty(),
        "engine started concurrently with in-flight checkpoint restore: {:?}",
        fake.turn_attempts()
    );

    // Release restore -> revert finishes restoring a.txt to v1, THEN both turns run.
    release_tx.send(()).unwrap();
    let revert_val = revert_task
        .await
        .unwrap()
        .expect("revert_checkpoint succeeded");
    assert!(revert_val.checkpoint_revert.unwrap().restored_files);
    assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "v1\n");

    let expected = [t1.clone(), t2.clone()];
    tokio::task::spawn_blocking(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut completed = std::collections::HashSet::new();
        while completed.len() < expected.len() {
            let update = card_updates
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .expect("both waiting turns should complete after restore");
            if let crate::store::StoreCardUpdate::Changed(card) = update
                && expected.contains(&card.id)
                && card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed)
            {
                completed.insert(card.id.clone());
            }
        }
    })
    .await
    .expect("wait for completed turns");
    assert_eq!(
        fake.turn_attempts().len(),
        2,
        "both waiting turns should start after restore completes"
    );
    for thread in [&t1, &t2] {
        assert!(fake.turn_attempts().iter().any(|(id, _)| id == thread));
    }

    // Even with the tiny 50 ms baseline budget, t1's new turn invalidated the stale undo ref.
    for _ in 0..100 {
        if !host
            .inner
            .forge
            .checkpoints()
            .has_undo(&t1, &repo.to_string_lossy())
            .await
        {
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !host
            .inner
            .forge
            .checkpoints()
            .has_undo(&t1, &repo.to_string_lossy())
            .await,
        "undo ref must be deleted unconditionally when t1's new turn starts"
    );
}
