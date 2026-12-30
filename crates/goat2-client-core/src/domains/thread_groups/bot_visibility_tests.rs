use std::collections::BTreeSet;

use super::bot_visibility::{
    BotLaunchOrigin, BotRosterEntry, BotVisibilityThread, hidden_bot_thread_ids,
    is_bot_dispatched_work, is_channel_worker_thread_id, is_goat_bot_conversation_thread_id,
    is_goat_bot_launch, is_goat_bot_own_work, is_goat_bot_thread_id, is_promoted_bot_thread,
    known_bot_session_keys,
};
use super::bots_fold::{
    BOT_CODING_HOLD_MS, bots_fold_hold_expire, bots_fold_hold_next_expiry, bots_fold_hold_note,
};
use super::partition_models::PartitionThreadStatus;
use super::thread_ref::{format_host_scoped_id, parse_thread_ref, raw_thread_id};

fn make_thread(id: &str, machine: &str) -> BotVisibilityThread {
    BotVisibilityThread {
        id: id.to_owned(),
        machine_id: machine.to_owned(),
        ..BotVisibilityThread::default()
    }
}

#[test]
fn thread_ref_handles_raw_scoped_length_prefixed_and_remote() {
    assert_eq!(raw_thread_id("thr_1"), "thr_1");
    assert_eq!(raw_thread_id("mbp::thr_1"), "thr_1");
    assert_eq!(raw_thread_id("goat2-remote:mac-1:thr_1"), "thr_1");

    let env_with_colons = "env::with:colon:";
    let formatted = format_host_scoped_id(env_with_colons, "thr_9");
    assert!(formatted.starts_with("::$"));
    let parsed = parse_thread_ref(&formatted, "fallback");
    assert_eq!(parsed.environment_id, env_with_colons);
    assert_eq!(parsed.raw_thread_id, "thr_9");
}

#[test]
fn prefixes_cover_conversations_and_both_local_and_remote_workers() {
    assert!(is_goat_bot_conversation_thread_id("goat-bot-session:1"));
    assert!(is_goat_bot_conversation_thread_id("mbp::channel-bot:abc"));
    assert!(is_goat_bot_conversation_thread_id("channel-member-bot:xyz"));
    assert!(!is_goat_bot_conversation_thread_id("channel-worker:1"));

    assert!(is_channel_worker_thread_id("channel-worker:1"));
    assert!(is_channel_worker_thread_id("mbp::remote-channel-worker:2"));
    assert!(is_goat_bot_thread_id("remote-channel-worker:2"));
    assert!(!is_goat_bot_thread_id("thr_user_1"));
}

#[test]
fn remote_channel_worker_launch_is_recognized_as_bot_launch() {
    let origin = BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "remote-channel-worker:w1".to_owned(),
        environment_id: Some("linux-1".to_owned()),
        via: None,
        work_kind: None,
    };
    assert!(is_goat_bot_launch(
        Some(&origin),
        None,
        Some("mbp"),
        &BTreeSet::new()
    ));

    // Delegated task is NOT a bot launch.
    let delegated = BotLaunchOrigin {
        via: Some("delegate_task".to_owned()),
        ..origin
    };
    assert!(!is_goat_bot_launch(
        Some(&delegated),
        None,
        Some("mbp"),
        &BTreeSet::new()
    ));
}

#[test]
fn known_bot_session_keys_match_both_raw_and_scoped_ids() {
    let bots = vec![BotRosterEntry {
        id: "bot-ops".to_owned(),
        name: "Ops Bot".to_owned(),
        machine_id: "mbp".to_owned(),
        active_thread_id: Some("mbp::thr_uuid_bot".to_owned()),
        is_main: false,
    }];
    let known = known_bot_session_keys(&bots);
    assert!(known.contains("thr_uuid_bot"));
    assert!(known.contains("mbp::thr_uuid_bot"));

    let mut t_unscoped = make_thread("thr_uuid_bot", "mbp");
    t_unscoped.launch_origin = None;
    let hidden = hidden_bot_thread_ids(&[t_unscoped], &known, true, &BTreeSet::new());
    assert!(hidden.contains("thr_uuid_bot"));
}

#[test]
fn promotion_stops_bot_own_work_dispatched_and_visibility_closures() {
    assert!(is_promoted_bot_thread(Some("promotion"), None));
    assert!(is_promoted_bot_thread(None, Some("promotion")));

    let mut promoted_worker = make_thread("mbp::channel-worker:w1", "mbp");
    promoted_worker.launch_origin = Some(BotLaunchOrigin {
        kind: "promotion".to_owned(),
        thread_id: "goat-bot-session:1".to_owned(),
        environment_id: Some("mbp".to_owned()),
        via: None,
        work_kind: None,
    });
    assert!(!is_goat_bot_own_work(&promoted_worker, &BTreeSet::new()));
    assert!(!is_bot_dispatched_work(&promoted_worker, &BTreeSet::new()));

    let mut child_of_promoted = make_thread("mbp::child_1", "mbp");
    child_of_promoted.parent_thread_id = Some("mbp::channel-worker:w1".to_owned());

    // Even if a folded bot has a promoted subagent child, promotion stops folded closure too.
    let mut folded_bot = make_thread("mbp::bot_coding_1", "mbp");
    folded_bot.bot_work_kind = Some("coding".to_owned());
    folded_bot.status = PartitionThreadStatus::Working;

    let mut promoted_sub = make_thread("mbp::promoted_sub", "mbp");
    promoted_sub.parent_thread_id = Some("mbp::bot_coding_1".to_owned());
    promoted_sub.launched_by = Some("promotion".to_owned());

    let mut normal_sub = make_thread("mbp::normal_sub", "mbp");
    normal_sub.parent_thread_id = Some("mbp::bot_coding_1".to_owned());

    let folded_set = BTreeSet::from(["mbp::bot_coding_1".to_owned()]);
    let hidden_when_shown = hidden_bot_thread_ids(
        &[
            promoted_worker.clone(),
            child_of_promoted.clone(),
            folded_bot.clone(),
            promoted_sub.clone(),
            normal_sub.clone(),
        ],
        &BTreeSet::new(),
        false,
        &folded_set,
    );
    assert!(hidden_when_shown.contains("mbp::bot_coding_1"));
    assert!(hidden_when_shown.contains("mbp::normal_sub"));
    assert!(!hidden_when_shown.contains("mbp::promoted_sub"));
    assert!(!hidden_when_shown.contains("mbp::channel-worker:w1"));

    let hidden_obs = hidden_bot_thread_ids(
        &[promoted_worker, child_of_promoted],
        &BTreeSet::new(),
        true,
        &BTreeSet::new(),
    );
    assert!(hidden_obs.is_empty());
}

#[test]
fn observation_closure_hides_descendants_of_unloaded_bot_parent_and_intersects_loaded() {
    let mut child = make_thread("mbp::child_a", "mbp");
    child.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "goat-bot-session:unloaded".to_owned(),
        environment_id: Some("mbp".to_owned()),
        via: None,
        work_kind: None,
    });
    let mut grand = make_thread("mbp::grand_a", "mbp");
    grand.parent_thread_id = Some("mbp::child_a".to_owned());

    let hidden = hidden_bot_thread_ids(&[child, grand], &BTreeSet::new(), true, &BTreeSet::new());
    assert_eq!(
        hidden,
        BTreeSet::from(["mbp::child_a".to_owned(), "mbp::grand_a".to_owned()])
    );
}

#[test]
fn bots_fold_hold_keeps_ended_threads_until_expiry_and_clears_at_boundary() {
    let h1 = bots_fold_hold_note(
        &[],
        &["t1".to_owned(), "t2".to_owned()],
        10_000,
        BOT_CODING_HOLD_MS,
    );
    assert_eq!(h1.len(), 2);
    assert_eq!(bots_fold_hold_next_expiry(&h1), None);

    // t2 stops at t=11_000 -> held until 13_500.
    let h2 = bots_fold_hold_note(&h1, &["t1".to_owned()], 11_000, BOT_CODING_HOLD_MS);
    assert_eq!(h2.len(), 2);
    assert_eq!(h2[0].thread_id, "t1");
    assert_eq!(h2[0].hold_until_ms, None);
    assert_eq!(h2[1].thread_id, "t2");
    assert_eq!(h2[1].hold_until_ms, Some(13_500));
    assert_eq!(bots_fold_hold_next_expiry(&h2), Some(13_500));

    // At 13_499, still held. At 13_500, expired.
    assert_eq!(bots_fold_hold_expire(&h2, 13_499).len(), 2);
    let h3 = bots_fold_hold_expire(&h2, 13_500);
    assert_eq!(h3.len(), 1);
    assert_eq!(h3[0].thread_id, "t1");
}
