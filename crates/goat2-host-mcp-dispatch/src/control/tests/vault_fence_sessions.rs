//! Which sessions the host starts behind the Vault fence, and when it starts them again.

use goat2_engine_api::vault_fence::VaultFenceSupport;
use goat2_host_projects::vault_fence::vault_fence_for_this_thread;

use super::secret_fetch::behind_the_fence::fence_in;
use super::*;

/// The fourth is a home folder with the folder the threads work in.
async fn host() -> (Host, FakeEngine, tempfile::TempDir, tempfile::TempDir) {
    let (host, codex, dir) = make_host(sample_probe(None, vec![])).await;
    codex.set_vault_fence_support(VaultFenceSupport::Supported);
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("work")).unwrap();
    (host, codex, dir, home)
}

async fn until(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(30), "{what}");
        // discipline-allow: test-fixed-sleep pause between two looks, with a deadline
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn fenced(codex: &FakeEngine, thread: &ThreadId) -> Vec<bool> {
    (codex.start_fences().into_iter())
        .filter(|(id, _)| id == thread)
        .map(|(_, is_fenced)| is_fenced)
        .collect()
}

async fn change_mode(host: &Host, thread: &ThreadId, mode: RuntimeMode) {
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: crate::util::new_id("mode"),
        thread_id: thread.clone(),
        model_selection: None,
        runtime_mode: Some(mode.clone()),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    until("the mode", || {
        (host.store().card(thread)).is_some_and(|card| card.engine.runtime_mode == mode)
    })
    .await;
}

async fn next_turn(host: &Host, codex: &FakeEngine, thread: &ThreadId, key: &str) {
    codex.finish_turn(thread, "done");
    until("the end of the turn", || {
        (host.runtime_of(thread)).is_some_and(|now| now.active_run.is_none())
    })
    .await;
    let input = crate::core::actor::NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: key.into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(goat2_contracts::InputModeKnown::Followup.into()),
        client_request_id: key.into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    crate::core::commands::ask(host, thread, |tx| crate::core::actor::Msg::Input(input, tx))
        .await
        .unwrap();
    until("the next turn", || {
        (host.runtime_of(thread)).is_some_and(|now| now.active_run.is_some())
    })
    .await;
}

#[tokio::test]
async fn a_session_starts_again_when_its_fence_no_longer_fits() {
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let (id, _) = start_person_run(&host, &codex, "one", RuntimeMode::FullAccess, &cwd).await;
    assert_eq!(fenced(&codex, &id), [false]);

    let fence = fence_in(home.path(), &host.options().data_dir);
    let seen = vault_fence_for_this_thread(Some(fence));
    next_turn(&host, &codex, &id, "two").await;
    assert_eq!(fenced(&codex, &id), [false, true]);
    next_turn(&host, &codex, &id, "three").await;
    assert_eq!(fenced(&codex, &id), [false, true], "it still fits");

    change_mode(&host, &id, RuntimeMode::Auto).await;
    next_turn(&host, &codex, &id, "four").await;
    assert_eq!(fenced(&codex, &id), [false, true, false]);
    change_mode(&host, &id, RuntimeMode::FullAccess).await;
    next_turn(&host, &codex, &id, "five").await;
    assert_eq!(fenced(&codex, &id), [false, true, false, true]);

    // The setting goes off.
    drop(seen);
    let _none = vault_fence_for_this_thread(None);
    next_turn(&host, &codex, &id, "six").await;
    assert_eq!(fenced(&codex, &id), [false, true, false, true, false]);
}

#[tokio::test]
async fn a_thread_that_a_fenced_agent_made_runs_behind_the_fence_or_not_at_all() {
    use crate::core::commands::{NewThread, create_thread};
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let (parent, _) = start_person_run(&host, &codex, "one", RuntimeMode::FullAccess, &cwd).await;
    let mut children = Vec::new();
    for mode in [RuntimeMode::FullAccess, RuntimeMode::Auto] {
        let mut engine = host.store().card(&parent).unwrap().engine;
        engine.runtime_mode = mode;
        let child = NewThread {
            kind: goat2_contracts::ThreadKind::User,
            title: "child".into(),
            bot_id: None,
            parent: Some(goat2_contracts::ParentRef::new(
                parent.clone(),
                goat2_contracts::ItemId::new("item"),
            )),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine,
            project_id: None,
        };
        children.push(create_thread(&host, None, child).unwrap().id);
    }
    // A side chat names its thread in another place.
    let mut engine = host.store().card(&parent).unwrap().engine;
    engine.runtime_mode = RuntimeMode::Auto;
    let side = NewThread {
        kind: goat2_contracts::ThreadKind::User,
        title: "side".into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: Some(parent.clone()),
        engine,
        project_id: None,
    };
    children.push(create_thread(&host, None, side).unwrap().id);
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence));
    for (child, key) in children.iter().zip(["full", "auto", "side"]) {
        let _ = host
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: key.into(),
                thread_id: child.clone(),
                text: key.into(),
                mode: goat2_contracts::InputModeKnown::Followup.into(),
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await;
    }
    until("the first child", || fenced(&codex, &children[0]) == [true]).await;
    for child in &children[1..] {
        refused(&host, child).await;
        assert!(fenced(&codex, child).is_empty());
    }
}

async fn send(host: &Host, thread: &ThreadId, key: &str) {
    let sent = host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: key.into(),
        mode: goat2_contracts::InputModeKnown::Followup.into(),
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    });
    sent.await.unwrap();
}

/// The turn takes the access mode that is saved when it begins, and the start was decided for another one.
#[tokio::test]
async fn full_access_that_is_chosen_during_a_start_gets_no_turn_without_the_fence() {
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let (id, _) = start_person_run(&host, &codex, "one", RuntimeMode::Auto, &cwd).await;
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence));
    codex.finish_turn(&id, "done");
    until("the end of the turn", || {
        (host.runtime_of(&id)).is_some_and(|now| now.active_run.is_none())
    })
    .await;
    codex.hold_starts(true);
    send(&host, &id, "two").await;
    until("the start", || codex.starts_in_flight() == 1).await;
    change_mode(&host, &id, RuntimeMode::FullAccess).await;
    codex.hold_starts(false);
    until("another start", || {
        fenced(&codex, &id) == [false, false, true]
    })
    .await;
    until("the turn", || {
        (host.runtime_of(&id)).is_some_and(|now| now.active_run.is_some())
    })
    .await;
    assert!(goat2_engine_api::vault_fence::is_fenced(id.as_str()));
}

/// An update waits for every session, so nothing of one may be left when it has ended.
#[tokio::test]
async fn an_update_ends_the_sessions_and_nothing_starts_until_it_is_done() {
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence.clone()));
    let (id, _) = start_person_run(&host, &codex, "one", RuntimeMode::FullAccess, &cwd).await;
    assert_eq!(fenced(&codex, &id), [true]);
    assert!(goat2_engine_api::vault_fence::is_fenced(id.as_str()));
    assert!(host.end_fenced_sessions().await, "a session is left");
    assert!(!goat2_engine_api::vault_fence::is_fenced(id.as_str()));
    crate::core::session_fence::switch_is_done();
}

/// The thread says why it does not start.
async fn refused(host: &Host, thread: &ThreadId) {
    until("the refusal", || {
        let log = host.store().read_after(thread, 0).unwrap();
        serde_json::to_string(&log.iter().map(|line| &line.event).collect::<Vec<_>>())
            .unwrap()
            .contains("an agent behind it started this thread")
    })
    .await;
}

/// What its maker is when the thread starts does not matter.
#[tokio::test]
async fn a_thread_stays_known_as_made_behind_the_fence_when_its_maker_changes() {
    use crate::core::commands::{NewThread, create_thread};
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence));
    let (parent, _) = start_person_run(&host, &codex, "one", RuntimeMode::FullAccess, &cwd).await;
    let mut engine = host.store().card(&parent).unwrap().engine;
    engine.runtime_mode = RuntimeMode::Auto;
    let child = NewThread {
        kind: goat2_contracts::ThreadKind::User,
        title: "child".into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: Some(parent.clone()),
        engine,
        project_id: None,
    };
    let child = create_thread(&host, None, child).unwrap().id;
    change_mode(&host, &parent, RuntimeMode::Auto).await;
    next_turn(&host, &codex, &parent, "two").await;
    assert_eq!(fenced(&codex, &parent), [true, false]);
    send(&host, &child, "late").await;
    refused(&host, &child).await;
    assert!(fenced(&codex, &child).is_empty());
}

/// Nobody chose the account, so the thread must not lose its fence there.
#[tokio::test]
async fn a_thread_moves_by_itself_only_to_an_account_behind_the_fence() {
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let (id, _) = start_person_run(&host, &codex, "one", RuntimeMode::FullAccess, &cwd).await;
    let account = host.store().card(&id).unwrap().engine.provider_instance_id;
    let account = account.as_str();
    codex.finish_turn(&id, "done");
    until("the end of the turn", || {
        (host.runtime_of(&id)).is_some_and(|now| now.active_run.is_none())
    })
    .await;
    assert!(
        host.may_move_alone(&id, "missing").await,
        "without a fence nothing changes"
    );
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence));
    assert!(host.may_move_alone(&id, account).await);
    assert!(!host.may_move_alone(&id, "missing").await);
}

/// Something can change the fence during every start.
#[tokio::test]
async fn a_session_whose_fence_never_fits_is_not_started_forever() {
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let (id, _) = start_person_run(&host, &codex, "one", RuntimeMode::Auto, &cwd).await;
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence));
    codex.finish_turn(&id, "done");
    until("the end of the turn", || {
        (host.runtime_of(&id)).is_some_and(|now| now.active_run.is_none())
    })
    .await;
    codex.hold_starts(true);
    send(&host, &id, "two").await;
    for mode in [
        RuntimeMode::FullAccess,
        RuntimeMode::Auto,
        RuntimeMode::FullAccess,
        RuntimeMode::Auto,
    ] {
        until("a start", || codex.starts_in_flight() == 1).await;
        change_mode(&host, &id, mode).await;
        codex.hold_starts(false);
        until("its end", || codex.starts_in_flight() == 0).await;
        codex.hold_starts(true);
    }
    until("the reason", || {
        let log = host.store().read_after(&id, 0).unwrap();
        serde_json::to_string(&log.iter().map(|line| &line.event).collect::<Vec<_>>())
            .unwrap()
            .contains("its Vault fence did not hold each time")
    })
    .await;
    codex.hold_starts(false);
    assert_eq!(fenced(&codex, &id).len(), 5);
}

/// An account that is gone or turned off does not say how its thread ran.
#[tokio::test]
async fn a_side_chat_of_a_thread_whose_account_is_gone_counts_as_made_behind_the_fence() {
    use crate::core::commands::{NewThread, create_thread};
    let (host, codex, _dir, home) = host().await;
    let work = home.path().canonicalize().unwrap().join("work");
    let cwd = work.display().to_string();
    let (first, _) = start_person_run(&host, &codex, "one", RuntimeMode::Auto, &cwd).await;
    let fence = fence_in(home.path(), &host.options().data_dir);
    let _seen = vault_fence_for_this_thread(Some(fence));
    let make = |account: &str, mode: RuntimeMode, side_chat_of: Option<ThreadId>| {
        let mut engine = host.store().card(&first).unwrap().engine;
        engine.provider_instance_id = account.into();
        engine.model_selection.instance_id = account.into();
        engine.runtime_mode = mode;
        let new = NewThread {
            kind: goat2_contracts::ThreadKind::User,
            title: "thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of,
            engine,
            project_id: None,
        };
        create_thread(&host, None, new).unwrap().id
    };
    let is_marked = |thread: &ThreadId| {
        let threads = host.options().data_dir.join("threads");
        (threads
            .join(thread.as_str())
            .join("made-behind-vault-fence"))
        .exists()
    };
    for (mode, expected) in [(RuntimeMode::FullAccess, true), (RuntimeMode::Auto, false)] {
        let main = make("gone", mode, None);
        assert!(!is_marked(&main));
        let side = make("codex", RuntimeMode::Auto, Some(main));
        assert_eq!(is_marked(&side), expected);
    }
}
