use std::collections::BTreeSet;

use super::bot_visibility::{
    BotLaunchOrigin, BotRosterEntry, BotVisibilityThread, hidden_bot_thread_ids,
    is_bot_dispatched_work, is_channel_worker_thread_id, is_goat_bot_conversation_thread_id,
    is_goat_bot_launch, is_goat_bot_own_work, is_goat_bot_thread_id, is_promoted_bot_thread,
    is_running_bot_coding_thread, known_bot_session_keys, running_bot_coding_threads,
};
use super::bots_fold::{
    BOT_CODING_HOLD_MS, bots_fold_hold_expire, bots_fold_hold_next_expiry, bots_fold_hold_note,
    resolve_dispatching_bot,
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
fn running_bot_coding_threads_respects_side_chats_pinned_visibility_and_hold_order() {
    let mut active_new = make_thread("mbp::c_new", "mbp");
    active_new.bot_work_kind = Some("coding".to_owned());
    active_new.status = PartitionThreadStatus::Working;
    active_new.active_run_started_at_ms = Some(500);

    let mut active_old = make_thread("mbp::c_old", "mbp");
    active_old.bot_work_kind = Some("coding".to_owned());
    active_old.status = PartitionThreadStatus::Ready;
    active_old.is_waiting = true;
    active_old.updated_at_ms = Some(200);

    let mut held_ended = make_thread("mbp::c_held", "mbp");
    held_ended.bot_work_kind = Some("coding".to_owned());
    held_ended.status = PartitionThreadStatus::Ready;
    held_ended.updated_at_ms = Some(900);

    let mut side_chat = make_thread("mbp::c_side", "mbp");
    side_chat.bot_work_kind = Some("coding".to_owned());
    side_chat.status = PartitionThreadStatus::Working;
    side_chat.side_chat_of_thread_id = Some("mbp::c_new".to_owned());

    let mut pinned_bot = make_thread("mbp::c_pin", "mbp");
    pinned_bot.bot_work_kind = Some("coding".to_owned());
    pinned_bot.status = PartitionThreadStatus::Working;
    pinned_bot.is_pinned = true;
    pinned_bot.updated_at_ms = Some(600);

    assert!(is_running_bot_coding_thread(&active_new));
    assert!(is_running_bot_coding_thread(&active_old));
    assert!(!is_running_bot_coding_thread(&side_chat));

    let threads = vec![active_old, active_new, held_ended, side_chat, pinned_bot];
    let held = BTreeSet::from(["mbp::c_held".to_owned()]);

    // When bot threads are hidden, pinned running bot stays in the fold.
    let fold_hidden = running_bot_coding_threads(&threads, Some("mbp"), false, &held);
    assert_eq!(
        fold_hidden,
        vec!["mbp::c_pin", "mbp::c_new", "mbp::c_old", "mbp::c_held"]
    );

    // When bot threads are shown, pinned non-snoozed bot stays in Pinned, not the Bots fold.
    let fold_shown = running_bot_coding_threads(&threads, Some("mbp"), true, &held);
    assert_eq!(fold_shown, vec!["mbp::c_new", "mbp::c_old", "mbp::c_held"]);
}

#[test]
fn resolve_dispatching_bot_checks_direct_bot_id_then_lineage_bfs_then_main_fallback() {
    let bots = vec![
        BotRosterEntry {
            id: "bot-main".to_owned(),
            name: "GOAT".to_owned(),
            machine_id: "mbp".to_owned(),
            active_thread_id: Some("mbp::goat-bot-session:main".to_owned()),
            is_main: true,
        },
        BotRosterEntry {
            id: "bot-ci".to_owned(),
            name: "CI Bot".to_owned(),
            machine_id: "mbp".to_owned(),
            active_thread_id: Some("mbp::channel-bot:ci".to_owned()),
            is_main: false,
        },
    ];

    let mut direct = make_thread("mbp::direct", "mbp");
    direct.bot_id = Some("bot-ci".to_owned());

    let mut session = make_thread("mbp::channel-bot:ci", "mbp");
    session.bot_session = true;

    let mut worker = make_thread("mbp::worker_1", "mbp");
    worker.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "channel-bot:ci".to_owned(),
        environment_id: Some("mbp".to_owned()),
        via: None,
        work_kind: Some("coding".to_owned()),
    });

    let orphan = make_thread("mbp::orphan", "mbp");
    let all = vec![direct, session, worker, orphan];

    let r_direct = resolve_dispatching_bot("mbp::direct", &all, &bots);
    assert_eq!(r_direct.exact_bot_id.as_deref(), Some("bot-ci"));
    assert_eq!(r_direct.bot_name, "CI Bot");

    let r_worker = resolve_dispatching_bot("mbp::worker_1", &all, &bots);
    assert_eq!(r_worker.exact_bot_id.as_deref(), Some("bot-ci"));

    let r_orphan = resolve_dispatching_bot("mbp::orphan", &all, &bots);
    assert_eq!(r_orphan.exact_bot_id, None);
    assert_eq!(r_orphan.resolved_bot_id.as_deref(), Some("bot-main"));
    assert_eq!(r_orphan.bot_name, "GOAT");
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
