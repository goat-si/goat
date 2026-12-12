//! `CardIndexes` through the FFI object: the same answers as the core's indexes, shared across threads, and the
//! canonical child-list key.

use goat2_client_core::{CardIndexes as CoreCardIndexes, ChildCard, FollowedThread, LaunchedBy};
use goat2_client_ffi::{CardIndexes, child_list_key};
use std::sync::Arc;

fn card(id: &str) -> ChildCard {
    ChildCard {
        id: id.to_owned(),
        node_id: None,
        parent_thread_id: None,
        launched_by: None,
        title: id.to_owned(),
        status: "idle".to_owned(),
        active_run_id: None,
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: String::new(),
        archived_at: None,
        fenced: false,
        needs_you_kind: None,
        open_asks: 0,
        provider_instance_id: "codex".to_owned(),
        model: "model".to_owned(),
    }
}

fn child_of(parent: &str, id: &str) -> ChildCard {
    ChildCard {
        parent_thread_id: Some(parent.to_owned()),
        ..card(id)
    }
}

fn delegated(launcher: &str, env: &str, id: &str) -> ChildCard {
    ChildCard {
        launched_by: Some(LaunchedBy {
            thread_id: launcher.to_owned(),
            environment_id: Some(env.to_owned()),
            via: Some("delegate_task".to_owned()),
            kind: Some("launch".to_owned()),
        }),
        ..card(id)
    }
}

fn follow(env: &str, thread: &str, task: &str) -> FollowedThread {
    FollowedThread {
        environment_id: env.to_owned(),
        thread_id: thread.to_owned(),
        task_id: task.to_owned(),
        done_means: None,
        status: Some("running".to_owned()),
        pull_request: None,
    }
}

#[test]
fn the_ffi_object_answers_as_the_core_does() {
    let ffi = CardIndexes::new(Some("host-node".to_owned()));
    let mut core = CoreCardIndexes::new(Some("host-node"));
    let remote = |mut c: ChildCard| {
        c.node_id = Some("node-b".to_owned());
        c
    };
    let steps: Vec<Vec<ChildCard>> = vec![
        vec![card("p"), child_of("p", "c1"), child_of("p", "c2")],
        vec![remote(child_of("rp", "rc")), delegated("p", "env-1", "d1")],
        vec![ChildCard {
            latest_answer_excerpt: "tick".to_owned(),
            active_run_id: Some("run".to_owned()),
            ..child_of("p", "c1")
        }],
    ];
    assert_eq!(
        ffi.set_environment_id(Some(" env-1 ".to_owned())).unwrap(),
        core.set_environment_id(Some(" env-1 "))
    );
    for cards in steps {
        assert_eq!(
            ffi.record_cards(cards.clone()).unwrap(),
            core.record_cards(cards)
        );
        assert_eq!(
            ffi.drain_notifications().unwrap(),
            core.drain_notifications()
        );
    }
    for parent in ["p", "goat2-remote:node-b:rp", "nobody"] {
        assert_eq!(
            ffi.child_cards(parent.to_owned()).unwrap(),
            core.child_cards(parent),
            "{parent}"
        );
    }
    assert_eq!(
        ffi.environment_id().unwrap().as_deref(),
        core.environment_id()
    );
    assert_eq!(
        ffi.card("c1".to_owned(), None).unwrap(),
        core.card("c1", None)
    );
    assert_eq!(ffi.held_cards().unwrap(), core.held_cards());
    assert_eq!(ffi.card_count().unwrap(), core.card_count());
    assert_eq!(
        ffi.card_count().unwrap(),
        5,
        "p, c1 (replaced once), c2, rc, d1"
    );
    assert_eq!(
        ffi.remove_card("c2".to_owned(), None).unwrap(),
        core.remove_card("c2", None)
    );
    assert_eq!(
        ffi.has_pending_notifications().unwrap(),
        core.has_pending_notifications()
    );
    assert_eq!(
        ffi.drain_notifications().unwrap(),
        core.drain_notifications()
    );
    assert_eq!(ffi.inspect().unwrap(), core.inspect());
    assert_eq!(ffi.placements().unwrap(), core.placements());
    assert_eq!(ffi.clear_cards().unwrap(), core.clear_cards());
    assert_eq!(ffi.card_count().unwrap(), 0);
}

#[test]
fn follows_go_through_the_ffi_object() {
    let ffi = CardIndexes::new(None);
    let mut core = CoreCardIndexes::new(None);
    let rows = vec![
        follow("env-1", "t1", "task-1"),
        follow("env-1", "t2", "task-2"),
    ];
    assert_eq!(
        ffi.replace_followed_threads("bot".to_owned(), rows.clone())
            .unwrap(),
        core.replace_followed_threads("bot", rows)
    );
    let extra = follow("env-2", "t3", "task-3");
    assert_eq!(
        ffi.follow_thread("bot-2".to_owned(), extra.clone())
            .unwrap(),
        core.follow_thread("bot-2", extra)
    );
    assert_eq!(
        ffi.followed_threads("bot".to_owned()).unwrap(),
        core.followed_threads("bot")
    );
    assert_eq!(
        ffi.thread_followers("env-1".to_owned(), "t1".to_owned())
            .unwrap(),
        vec!["bot".to_owned()]
    );
    assert_eq!(
        ffi.unfollow_thread("bot".to_owned(), "env-1".to_owned(), "t1".to_owned())
            .unwrap(),
        core.unfollow_thread("bot", "env-1", "t1")
    );
    assert_eq!(
        ffi.forget_bot("bot-2".to_owned()).unwrap(),
        core.forget_bot("bot-2")
    );
    assert_eq!(ffi.clear_follows().unwrap(), core.clear_follows());
    assert_eq!(
        ffi.drain_notifications().unwrap(),
        core.drain_notifications()
    );
    assert_eq!(ffi.inspect().unwrap(), core.inspect());
}

#[test]
fn the_object_is_shared_across_threads() {
    let ffi = CardIndexes::new(None);
    let workers: Vec<_> = (0..4)
        .map(|worker| {
            let ffi = Arc::clone(&ffi);
            std::thread::spawn(move || {
                for i in 0..250 {
                    ffi.record_cards(vec![child_of("p", &format!("w{worker}-{i}"))])
                        .unwrap();
                    if i % 50 == 0 {
                        ffi.drain_notifications().unwrap();
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(ffi.card_count().unwrap(), 1000);
    assert_eq!(ffi.child_cards("p".to_owned()).unwrap().len(), 1000);
}

#[test]
fn child_list_keys_are_canonical() {
    for parent in ["t1", "goat2-remote:node-b:t1", "goat2-remote:uuid%2Dx:t"] {
        assert_eq!(
            child_list_key(parent.to_owned()),
            goat2_client_core::indexes::child_list_key(parent)
        );
    }
    assert_eq!(
        child_list_key("goat2-remote:uuid%2Dx:t".to_owned()),
        child_list_key("goat2-remote:uuid-x:t".to_owned())
    );
}
