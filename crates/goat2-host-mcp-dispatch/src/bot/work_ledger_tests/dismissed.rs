//! #5893: a bot's worker whose thread was archived, or whose workspace preparation failed for
//! good, leaves the work ledger: no lane held, no row in the bot's Tasks list, and a new
//! `task.create` with the same title starts afresh instead of JOINED_NOTE. A worktree child from a
//! folder inside no Git repository is refused before anything is made.

use super::*;

/// A pure ledger: dismissing a worker frees its lane for the queue and its key starts again.
#[test]
fn a_dismissed_worker_frees_its_lane_and_its_key_starts_afresh() {
    let mut l = WorkLedger::new(WorkConfig {
        max_lanes: 1,
        ..WorkConfig::default()
    });
    started(&mut l, "b", "PR evidence", "t1", T0);
    assert_eq!(
        l.request(req("b", "docs", WorkOrigin::Bot), T0 + 1),
        Admission::Queued { position: 1 }
    );
    assert_eq!(
        l.live_workers(&bot("b"), " pr  EVIDENCE "),
        vec![thread("t1")]
    );
    let p = l
        .dismissed(&thread("t1"), T0 + 2)
        .expect("its lane goes to the queue");
    assert_eq!(p.work_key, "docs");
    assert!(
        l.entry_for_thread(&thread("t1")).is_none(),
        "no entry is left"
    );
    assert!(l.live_workers(&bot("b"), "PR evidence").is_empty());
    assert!(l.bind(&bot("b"), "docs", &thread("t2"), T0 + 3));
    l.set_max_lanes(&bot("b"), 2);
    assert!(
        matches!(
            l.request(req("b", "PR evidence", WorkOrigin::Bot), T0 + 4),
            Admission::Start { .. }
        ),
        "the same title starts afresh"
    );
}

fn failed_preparation(host: &Host, child: &ThreadId, root: &str, can_retry: bool) {
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
        "mode": "worktree", "root": root, "worktreePath": null, "branch": null,
        "baseRef": null, "managed": true, "preparation": "preparing"
    }))
    .unwrap();
    let events = goat2_host_core::worktree::wiring::prepared_events(
        child,
        Some(workspace),
        Err(goat2_host_worktree::prepare::PreparationFailure {
            error: format!("Project \"home\" ({root}) is not a Git repository."),
            can_retry,
            reason: goat2_contracts::PreparationFailureReason::InvalidInput,
            log: None,
            created: None,
            setup_script_approval: None,
        }),
    );
    host.append(child, events).unwrap();
    let card = host.store().card(child).unwrap();
    assert_eq!(
        card.workspace.and_then(|w| w.preparation),
        Some(goat2_contracts::WorktreePreparation::Failed)
    );
}

/// A host whose fake engine finishes every turn, so a worker is idle between runs as a child
/// whose preparation failed is (it never ran).
async fn finishing_host(dir: &std::path::Path) -> Host {
    let (host, fake) = test_host_with_fake(dir).await;
    fake.set_script(crate::engine::fake::FakeScript {
        auto_finish: true,
        turn_ms: 1,
        ..Default::default()
    });
    host
}

/// Waits (bounded) until the worker's first run has ended.
async fn idle(host: &Host, child: &ThreadId) {
    for _ in 0..1000 {
        if host
            .store()
            .card(child)
            .is_some_and(|c| c.active_run_id.is_none() && c.latest_run_completed_at.is_some())
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("worker {child} never went idle");
}

/// Waits (bounded) until nothing runs on the host (the bot's thread woken by its workers'
/// reports included), then makes the bot's call current again.
async fn settled_caller(host: &Host, bot_thread: &ThreadId) -> crate::api::Caller {
    for _ in 0..1000 {
        let quiet = host.busy_threads() == 0
            && host.store().fold(bot_thread).is_some_and(|f| {
                f.active_run_id.is_none()
                    && f.queued_inputs.is_empty()
                    && f.starting_input_ids.is_empty()
            });
        if quiet {
            return bot_caller(host, bot_thread);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the host never went quiet");
}

fn rows_of(host: &Host, b: &BotId) -> Vec<Option<ThreadId>> {
    watchdog::work_rows(host, b)
        .into_iter()
        .map(|r| r.thread_id)
        .collect()
}

#[tokio::test]
async fn a_worker_whose_preparation_failed_for_good_does_not_hold_its_title() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = finishing_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let b = main.bot_id.clone();
    let caller = bot_caller(&host, &main.session_thread_id);
    let cwd = dir.path().display().to_string();
    let args = |title: &str, key: &str| -> crate::api::TaskCreateArgs {
        serde_json::from_value(serde_json::json!({
            "task": format!("do {title}"), "title": title, "cwd": cwd, "clientRequestId": key
        }))
        .unwrap()
    };
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());

    let first = ok_value(
        host.mcp()
            .task_create(&caller, args("PR evidence", "k1"))
            .await,
    );
    let dead = ThreadId::new(first["taskId"].as_str().expect("started"));
    let retryable = ThreadId::new(
        ok_value(
            host.mcp()
                .task_create(&caller, args("Retry me", "r1"))
                .await,
        )["taskId"]
            .as_str()
            .expect("started"),
    );
    idle(&host, &dead).await;
    idle(&host, &retryable).await;
    let caller = settled_caller(&host, &main.session_thread_id).await;
    failed_preparation(&host, &dead, &cwd, false);
    failed_preparation(&host, &retryable, &cwd, true);

    // A failure that offers Retry keeps its work: the same title still joins it.
    let joined = ok_value(
        host.mcp()
            .task_create(&caller, args("Retry me", "r2"))
            .await,
    );
    assert_eq!(joined["admission"], "JOINED_NOTE", "{joined}");
    assert_eq!(joined["existingThreadId"], retryable.as_str());

    // One that cannot be retried does not: the same title starts a new worker.
    let again = ok_value(
        host.mcp()
            .task_create(&caller, args("PR evidence", "k2"))
            .await,
    );
    let fresh = again["taskId"]
        .as_str()
        .expect("a new worker, not JOINED_NOTE");
    assert_ne!(fresh, dead.as_str(), "{again}");
    work_ledger::with(&host, |l| {
        assert!(
            l.entry_for_thread(&dead).is_none(),
            "the dead worker left the ledger"
        );
        assert_eq!(l.running(&b), 2, "the new worker and the retryable one");
    });
    assert!(!rows_of(&host, &b).contains(&Some(dead.clone())));
    host.shutdown().await;
}

/// A worker the ledger holds before it ever ran (its preparation failed, or its task waits) and
/// that is then archived, by the bot (thread.organize archive, as in the issue) or the person.
fn held_worker(host: &Host, title: &str) -> (BotId, ThreadId, ThreadId) {
    let (b, bot_thread, card) = worker(host, title);
    work_ledger::with(host, |l| {
        let mut request = req(b.as_str(), title, WorkOrigin::Bot);
        request.target_machine = None;
        assert!(matches!(
            l.request(request, watchdog::now_ms()),
            Admission::Start { .. }
        ));
        assert!(l.bind(&b, title, &card.id, watchdog::now_ms()));
    });
    (b, bot_thread, card.id)
}

async fn organize(host: &Host, caller: &crate::api::Caller, action: &str, thread: &ThreadId) {
    use crate::api::McpHost;
    let input: goat2_contracts::ThreadOrganizeInput =
        serde_json::from_value(serde_json::json!({ "action": action, "threadId": thread }))
            .unwrap();
    ok_value(host.mcp().thread_organize(caller, input).await);
}

#[tokio::test]
async fn an_archived_worker_leaves_the_tasks_rows_and_its_title_starts_again() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let (b, bot_thread, child) = held_worker(&host, "PR evidence");
    let caller = bot_caller(&host, &bot_thread);
    // Idle and never run, it keeps its lane and its row.
    watchdog::observe(
        &host,
        &host.store().card(&child).unwrap(),
        watchdog::now_ms(),
    );
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&child).is_some()));
    assert!(rows_of(&host, &b).contains(&Some(child.clone())));

    organize(&host, &caller, "archive", &child).await;
    let card = host.store().card(&child).unwrap();
    assert!(card.archived_at.is_some());
    watchdog::observe(&host, &card, watchdog::now_ms());
    work_ledger::with(&host, |l| {
        assert!(l.entry_for_thread(&child).is_none());
        assert_eq!(l.running(&b), 0, "its lane is free");
    });
    assert!(
        !rows_of(&host, &b).contains(&Some(child.clone())),
        "no Tasks row for the archived worker"
    );

    // Unarchived, its card lists it again and the ledger stays as it is.
    organize(&host, &caller, "unarchive", &child).await;
    let card = host.store().card(&child).unwrap();
    assert!(card.archived_at.is_none());
    watchdog::observe(&host, &card, watchdog::now_ms());
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&child).is_none()));
    host.shutdown().await;
}

/// The admission settles an archived worker the supervisor has not seen yet: the same title
/// starts instead of JOINED_NOTE.
#[tokio::test]
async fn an_archived_worker_does_not_hold_its_title_before_the_supervisor_sees_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let (_, bot_thread, child) = held_worker(&host, "PR evidence");
    let caller = bot_caller(&host, &bot_thread);
    let joined =
        work_ledger::admit_child_start(&host, &bot_thread, "PR evidence", "again", Some("k1"));
    assert!(joined.is_err(), "a live worker still joins");
    organize(&host, &caller, "archive", &child).await;
    let hold =
        work_ledger::admit_child_start(&host, &bot_thread, "PR evidence", "again", Some("k2"))
            .unwrap_or_else(|answer| panic!("expected a start: {answer:?}"));
    assert!(hold.is_some(), "a lane for the new worker");
    work_ledger::with(&host, |l| assert!(l.entry_for_thread(&child).is_none()));
    host.shutdown().await;
}

#[tokio::test]
async fn a_worktree_child_from_a_folder_outside_git_is_refused_before_anything_is_made() {
    use crate::api::McpHost;
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path()).await;
    let main = host.bots_snapshot()[0].clone();
    let bot_thread = main.session_thread_id.clone();
    let caller = bot_caller(&host, &bot_thread);
    work_ledger::ADMISSION_ON
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf());
    let plain = dir.path().join("home");
    std::fs::create_dir(&plain).unwrap();
    let children = |host: &Host| {
        host.store()
            .cards()
            .iter()
            .filter(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == bot_thread))
            .count()
    };
    let before = children(&host);
    let out = host
        .mcp()
        .task_create(
            &caller,
            serde_json::from_value(serde_json::json!({
                "task": "collect evidence", "title": "PR evidence", "cwd": plain,
                "isolation": "worktree", "clientRequestId": "k1"
            }))
            .unwrap(),
        )
        .await;
    let crate::api::SurfaceResult::Error { error } = out else {
        panic!("expected a refusal: {out:?}");
    };
    assert_eq!(error.reason, "not_a_git_repository");
    assert!(!error.retryable);
    assert!(error.message.contains("not one"), "{}", error.message);
    assert_eq!(children(&host), before, "no thread was made");
    work_ledger::with(&host, |l| assert!(l.entries.is_empty(), "no lane taken"));

    // A folder GOAT cannot read is named as such, retryable.
    let missing = dir.path().join("Volumes/SSD");
    let out = host
        .mcp()
        .task_create(
            &caller,
            serde_json::from_value(serde_json::json!({
                "task": "collect evidence", "title": "PR evidence", "cwd": missing,
                "isolation": "worktree", "clientRequestId": "k2"
            }))
            .unwrap(),
        )
        .await;
    assert_eq!(error_reason(out), "folder_missing");
    assert_eq!(children(&host), before);

    // A cwd written with `~` is read on this host, as thread creation reads it: inside a
    // repository it passes (#5893 review: the check ran on the raw text).
    if let Some(home) = goat2_host_worktree::home_path::host_home() {
        let cache = home.join(".cache");
        std::fs::create_dir_all(&cache).unwrap();
        let repo = tempfile::Builder::new()
            .prefix("goat2-test-5893-")
            .tempdir_in(&cache)
            .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .arg(repo.path())
                .status()
                .unwrap()
                .success()
        );
        let relative = repo
            .path()
            .strip_prefix(&home)
            .unwrap()
            .display()
            .to_string();
        let out = host
            .mcp()
            .task_create(
                &caller,
                serde_json::from_value(serde_json::json!({
                    "task": "collect evidence", "title": "PR evidence", "cwd": format!("~/{relative}"),
                    "isolation": "worktree", "clientRequestId": "k3"
                }))
                .unwrap(),
            )
            .await;
        assert!(
            ok_value(out)["taskId"].is_string(),
            "a ~ cwd inside a repository starts"
        );
    }
    host.shutdown().await;
}
