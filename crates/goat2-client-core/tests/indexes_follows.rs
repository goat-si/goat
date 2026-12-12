//! followedByBot and followersByThread: which threads each bot follows and which bots follow each thread, told
//! apart from child lists.

use goat2_client_core::{
    CardIndexes, ChildCard, FollowedThread, FollowedThreadKey, IndexNotifications,
};

fn row(env: &str, thread: &str, task: &str, status: Option<&str>) -> FollowedThread {
    FollowedThread {
        environment_id: env.to_owned(),
        thread_id: thread.to_owned(),
        task_id: task.to_owned(),
        done_means: None,
        status: status.map(str::to_owned),
        pull_request: None,
    }
}

fn thread(env: &str, thread: &str) -> FollowedThreadKey {
    FollowedThreadKey {
        environment_id: env.to_owned(),
        thread_id: thread.to_owned(),
    }
}

fn told(bots: &[&str], threads: &[FollowedThreadKey]) -> IndexNotifications {
    IndexNotifications {
        child_lists: Vec::new(),
        bots: bots.iter().map(|b| (*b).to_owned()).collect(),
        followed_threads: threads.to_vec(),
    }
}

#[test]
fn followed_lists_and_followers_change_together_and_tell_only_what_changed() {
    let mut indexes = CardIndexes::new(None);
    let a = row("env-1", "t1", "task-1", Some("running"));
    let b = row("env-1", "t2", "task-2", None);
    assert_eq!(
        indexes.replace_followed_threads("bot-x", vec![a.clone(), b.clone()]),
        told(&["bot-x"], &[thread("env-1", "t1"), thread("env-1", "t2")])
    );
    assert_eq!(
        indexes.followed_threads("bot-x"),
        vec![a.clone(), b.clone()]
    );
    assert_eq!(indexes.thread_followers("env-1", "t1"), vec!["bot-x"]);

    // The same list again: silent.
    assert_eq!(
        indexes.replace_followed_threads("bot-x", vec![a.clone(), b.clone()]),
        IndexNotifications::default()
    );
    // A row's status changes: the bot and the thread are told; the thread keeps its followers.
    let a_done = row("env-1", "t1", "task-1", Some("done"));
    assert_eq!(
        indexes.follow_thread("bot-x", a_done.clone()),
        told(&["bot-x"], &[thread("env-1", "t1")])
    );
    assert_eq!(indexes.thread_followers("env-1", "t1"), vec!["bot-x"]);
    // Reordering the bot's rows tells the bot only.
    assert_eq!(
        indexes.replace_followed_threads("bot-x", vec![b.clone(), a_done.clone()]),
        told(&["bot-x"], &[])
    );
    assert_eq!(
        indexes.replace_followed_threads("bot-x", vec![a_done.clone(), b.clone()]),
        told(&["bot-x"], &[])
    );
    assert_eq!(
        indexes.followed_threads("bot-x"),
        vec![a_done.clone(), b.clone()]
    );

    // A second bot and a second task of the same thread.
    assert_eq!(
        indexes.follow_thread("bot-y", row("env-1", "t1", "task-9", None)),
        told(&["bot-y"], &[thread("env-1", "t1")])
    );
    assert_eq!(
        indexes.thread_followers("env-1", "t1"),
        vec!["bot-x", "bot-y"]
    );
    let a_second = row("env-1", "t1", "task-3", None);
    assert_eq!(
        indexes.follow_thread("bot-x", a_second.clone()),
        told(&["bot-x"], &[thread("env-1", "t1")])
    );
    assert_eq!(
        indexes.followed_threads("bot-x"),
        vec![a_done, b.clone(), a_second]
    );
    // The same thread id in another environment is another thread.
    assert_eq!(
        indexes.follow_thread("bot-x", row("env-2", "t1", "task-4", None)),
        told(&["bot-x"], &[thread("env-2", "t1")])
    );

    // Stop following drops every task of that thread.
    assert_eq!(
        indexes.unfollow_thread("bot-x", "env-1", "t1"),
        told(&["bot-x"], &[thread("env-1", "t1")])
    );
    assert_eq!(indexes.thread_followers("env-1", "t1"), vec!["bot-y"]);
    assert_eq!(
        indexes.unfollow_thread("bot-x", "env-1", "t1"),
        IndexNotifications::default()
    );
    assert_eq!(
        indexes.unfollow_thread("bot-none", "env-1", "t1"),
        IndexNotifications::default()
    );

    // A removed bot follows nothing.
    assert_eq!(
        indexes.forget_bot("bot-x"),
        told(&["bot-x"], &[thread("env-1", "t2"), thread("env-2", "t1")])
    );
    assert!(indexes.followed_threads("bot-x").is_empty());
    let sizes = indexes.inspect();
    assert_eq!(
        (
            sizes.following_bots,
            sizes.followed_rows,
            sizes.followed_threads,
            sizes.followers
        ),
        (1, 1, 1, 1)
    );

    assert_eq!(
        indexes.clear_follows(),
        told(&["bot-y"], &[thread("env-1", "t1")])
    );
    let sizes = indexes.inspect();
    assert_eq!(
        (
            sizes.following_bots,
            sizes.followed_rows,
            sizes.followed_threads,
            sizes.followers
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn a_follow_updates_every_held_row_of_that_thread_and_task() {
    let mut indexes = CardIndexes::new(None);
    let first = row("env-1", "t1", "task-1", None);
    let other = row("env-1", "t2", "task-2", None);
    indexes.replace_followed_threads("bot-x", vec![first.clone(), other.clone(), first]);
    let done = row("env-1", "t1", "task-1", Some("done"));
    indexes.follow_thread("bot-x", done.clone());
    assert_eq!(
        indexes.followed_threads("bot-x"),
        vec![done.clone(), other, done]
    );
}

#[test]
fn follows_and_child_lists_never_tell_each_other() {
    let mut indexes = CardIndexes::new(None);
    // A bot id with the same text as a parent thread id.
    let parent = "same-text";
    indexes.follow_thread(parent, row("env-1", parent, "task-1", None));
    indexes.drain_notifications();
    let kid = ChildCard {
        id: "kid".to_owned(),
        node_id: None,
        parent_thread_id: Some(parent.to_owned()),
        launched_by: None,
        title: "kid".to_owned(),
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
    };
    let card_told = indexes.record_cards(vec![kid]);
    assert_eq!(card_told.child_lists, vec![parent.to_owned()]);
    assert!(card_told.bots.is_empty() && card_told.followed_threads.is_empty());
    let follow_told = indexes.unfollow_thread(parent, "env-1", parent);
    assert!(follow_told.child_lists.is_empty());
    // One frame drains both kinds, each in its own field.
    let drained = indexes.drain_notifications();
    assert_eq!(drained.child_lists, vec![parent.to_owned()]);
    assert_eq!(drained.bots, vec![parent.to_owned()]);
    assert_eq!(drained.followed_threads, vec![thread("env-1", parent)]);
    assert!(!indexes.has_pending_notifications());

    // Clearing cards leaves follows alone.
    indexes.follow_thread(parent, row("env-1", parent, "task-1", None));
    let clear_told = indexes.clear_cards();
    assert_eq!(clear_told.child_lists, vec![parent.to_owned()]);
    assert!(clear_told.bots.is_empty() && clear_told.followed_threads.is_empty());
    assert_eq!(indexes.followed_threads(parent).len(), 1);
}
