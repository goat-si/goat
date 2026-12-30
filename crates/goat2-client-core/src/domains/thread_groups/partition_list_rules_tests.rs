// discipline-allow: test-no-duplicate-sibling-file partition_tests.rs is near the 1,000 line cap and cannot take these cases
// discipline-allow: test-bloat-ratio takes over the cases of the deleted iOS and Android partitioner tests
//! The list rules that the iOS and Android test suites used to check on their own copies of the partitioner.

use super::bot_visibility::{
    BotLaunchOrigin, BotRosterEntry, BotVisibilityThread, is_bot_dispatched_work,
    is_goat_bot_thread_id,
};
use super::bots_fold::{BotsFoldHoldEntry, bots_fold_hold_expire, resolve_dispatching_bot};
use super::partition::partition_thread_list_v2;
use super::partition_launch_counts::resolve_launcher_child_counts;
use super::partition_models::{
    PartitionInput, PartitionLayout, PartitionListItem, PartitionRowModel, PartitionRowVariant,
    PartitionShelfKind, PartitionThreadInput, PartitionThreadStatus,
};
use super::thread_order::ThreadOrder;

const NOW: i64 = 1_800_000_000_000;

fn thread(id: &str) -> PartitionThreadInput {
    PartitionThreadInput {
        id: id.to_owned(),
        machine_id: "m".to_owned(),
        title: format!("Thread {id}"),
        supports_snooze: true,
        supports_settlement: true,
        can_operate: true,
        ..PartitionThreadInput::default()
    }
}

fn kept(id: &str) -> PartitionThreadInput {
    PartitionThreadInput {
        is_kept_active: true,
        ..thread(id)
    }
}

fn settled(id: &str) -> PartitionThreadInput {
    PartitionThreadInput {
        settled: true,
        ..thread(id)
    }
}

fn pinned(id: &str, key: Option<&str>, created: i64) -> PartitionThreadInput {
    PartitionThreadInput {
        is_pinned: true,
        pin_order_key: key.map(str::to_owned),
        created_at_ms: Some(created),
        ..thread(id)
    }
}

fn with_status(id: &str, status: PartitionThreadStatus) -> PartitionThreadInput {
    PartitionThreadInput {
        status,
        ..thread(id)
    }
}

fn input(threads: Vec<PartitionThreadInput>) -> PartitionInput {
    PartitionInput {
        threads,
        now_ms: NOW,
        ..PartitionInput::default()
    }
}

fn open_shelves(threads: Vec<PartitionThreadInput>) -> PartitionInput {
    let mut input = input(threads);
    input.preferences.working_shelf_expanded = true;
    input.preferences.snoozed_shelf_expanded = true;
    input.preferences.settled_shelf_expanded = true;
    input
}

fn rows(layout: &PartitionLayout) -> Vec<&PartitionRowModel> {
    layout
        .items
        .iter()
        .filter_map(|item| match item {
            PartitionListItem::Row(row) => Some(row),
            _ => None,
        })
        .collect()
}

fn row_ids(layout: &PartitionLayout) -> Vec<&str> {
    rows(layout)
        .iter()
        .map(|row| row.thread_id.as_str())
        .collect()
}

/// The whole list as short words: headers, shelves and the ids of rows.
fn drawn(input: &PartitionInput) -> Vec<String> {
    partition_thread_list_v2(input)
        .items
        .iter()
        .map(|item| match item {
            PartitionListItem::PinnedHeader { .. } => "[pinned]".to_owned(),
            PartitionListItem::PriorityHeader { .. } => "[priority]".to_owned(),
            PartitionListItem::ThreadsDivider => "[threads]".to_owned(),
            PartitionListItem::ShelfHeader { shelf, count, .. } => match shelf {
                PartitionShelfKind::Working => format!("[working {count}]"),
                PartitionShelfKind::Settled => format!("[settled {count}]"),
                PartitionShelfKind::Snoozed => format!("[snoozed {count}]"),
            },
            PartitionListItem::Row(row) => row.thread_id.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn sections_stand_in_one_order_and_shelves_draw_slim_rows() {
    let snoozed = |id: &str, minutes: i64| PartitionThreadInput {
        snoozed_until_ms: Some(NOW + minutes * 60_000),
        ..thread(id)
    };
    let list = open_shelves(vec![
        settled("done"),
        with_status("asks", PartitionThreadStatus::Approval),
        kept("active"),
        snoozed("late", 120),
        pinned("pin", None, 1),
        with_status("runs", PartitionThreadStatus::Working),
        snoozed("soon", 10),
        PartitionThreadInput {
            unread_count: 2,
            ..thread("news")
        },
        PartitionThreadInput {
            is_working: true,
            ..thread("job")
        },
    ]);
    assert_eq!(
        drawn(&list),
        [
            "[pinned]",
            "pin",
            "[priority]",
            "asks",
            "runs",
            "news",
            "[threads]",
            "active",
            "[working 1]",
            "job",
            "[settled 1]",
            "done",
            "[snoozed 2]",
            "soon",
            "late",
        ]
    );
    let layout = partition_thread_list_v2(&list);
    let slim: Vec<&str> = rows(&layout)
        .iter()
        .filter(|row| row.variant == PartitionRowVariant::Slim)
        .map(|row| row.thread_id.as_str())
        .collect();
    assert_eq!(slim, ["done", "soon", "late"]);
}

#[test]
fn a_machine_that_can_neither_settle_nor_snooze_lists_everything() {
    let plain = |t: PartitionThreadInput| PartitionThreadInput {
        supports_settlement: false,
        supports_snooze: false,
        ..t
    };
    let snoozed = PartitionThreadInput {
        snoozed_until_ms: Some(NOW + 60_000),
        ..thread("b")
    };
    let list = input(vec![plain(settled("a")), plain(snoozed)]);
    assert_eq!(drawn(&list), ["a", "b"]);
}

#[test]
fn a_snooze_ends_at_its_time_or_when_a_hand_is_raised() {
    let until = |ms: i64, raised: bool, status: PartitionThreadStatus| PartitionThreadInput {
        snoozed_until_ms: Some(NOW + ms),
        raised_hand_while_snoozed: raised,
        status,
        ..kept("z")
    };
    let ready = PartitionThreadStatus::Ready;
    assert_eq!(drawn(&open_shelves(vec![until(-1, false, ready)])), ["z"]);
    assert_eq!(
        drawn(&open_shelves(vec![until(60_000, true, ready)])),
        ["z"]
    );
    let asks = until(60_000, false, PartitionThreadStatus::Approval);
    assert_eq!(drawn(&open_shelves(vec![asks])), ["[snoozed 1]", "z"]);
}

#[test]
fn without_the_working_shelf_its_threads_stay_in_the_list() {
    let mut list = input(vec![PartitionThreadInput {
        is_working: true,
        ..thread("w")
    }]);
    assert_eq!(drawn(&list), ["[working 1]"]);
    list.preferences.working_shelf_enabled = false;
    assert_eq!(drawn(&list), ["w"]);
}

#[test]
fn a_queued_send_keeps_a_settled_thread_above_the_shelf() {
    let queued = PartitionThreadInput {
        has_queued_send: true,
        ..settled("q")
    };
    assert_eq!(drawn(&input(vec![queued])), ["q"]);
}

#[test]
fn a_hold_ends_when_the_settled_state_changes() {
    let held = |t: PartitionThreadInput| {
        let mut list = input(vec![t]);
        list.priority_holds.insert("read".to_owned(), false);
        drawn(&list)
    };
    assert_eq!(held(thread("read")), ["[priority]", "read"]);
    assert_eq!(held(settled("read")), ["[settled 1]"]);
}

#[test]
fn a_settled_launcher_stays_settled_and_its_unread_child_has_its_own_row() {
    let child = PartitionThreadInput {
        unread_count: 1,
        launched_by: Some("launcher".to_owned()),
        ..thread("child")
    };
    let failed = PartitionThreadInput {
        status: PartitionThreadStatus::Failed,
        ..settled("failed")
    };
    let layout = partition_thread_list_v2(&input(vec![settled("launcher"), child, failed]));
    assert_eq!(layout.priority_thread_ids, ["child"]);
    assert_eq!(layout.settled_count, 2);
}

#[test]
fn attention_stands_before_work_and_a_wake_counts_as_news() {
    let list = input(vec![
        with_status("runs", PartitionThreadStatus::Working),
        PartitionThreadInput {
            needs_input: true,
            ..thread("input")
        },
        PartitionThreadInput {
            has_child_attention: true,
            ..thread("child")
        },
        PartitionThreadInput {
            is_waiting: true,
            ..thread("waits")
        },
        PartitionThreadInput {
            is_woke: true,
            ..thread("woke")
        },
    ]);
    assert_eq!(
        drawn(&list),
        ["[priority]", "child", "input", "runs", "waits", "woke"]
    );
}

#[test]
fn pins_follow_their_keys_then_the_newest_and_say_where_they_can_move() {
    let snoozed = PartitionThreadInput {
        snoozed_until_ms: Some(NOW + 60_000),
        ..pinned("z", Some("a"), 0)
    };
    let done = PartitionThreadInput {
        settled: true,
        ..pinned("c", Some("c"), 0)
    };
    let layout = partition_thread_list_v2(&input(vec![
        pinned("old", None, 1),
        with_status("b", PartitionThreadStatus::Approval).pin("b"),
        done,
        pinned("new", None, 9),
        snoozed,
    ]));
    assert_eq!(row_ids(&layout), ["b", "c", "new", "old"]);
    let moves: Vec<(bool, bool)> = rows(&layout)
        .iter()
        .map(|row| (row.can_move_up, row.can_move_down))
        .collect();
    assert_eq!(
        moves,
        [(false, true), (true, true), (true, true), (true, false)]
    );
}

impl PartitionThreadInput {
    fn pin(self, key: &str) -> Self {
        Self {
            is_pinned: true,
            pin_order_key: Some(key.to_owned()),
            ..self
        }
    }
}

#[test]
fn the_shelf_opens_with_ten_rows_and_shows_twenty_more_each_time() {
    let threads: Vec<_> = (0..36)
        .map(|n| PartitionThreadInput {
            updated_at_ms: Some(1_000 - n),
            ..settled(&format!("s{n:02}"))
        })
        .collect();
    let page = |limit: u32| {
        let mut list = open_shelves(threads.clone());
        list.page_limit = limit;
        let layout = partition_thread_list_v2(&list);
        (rows(&layout).len(), layout.hidden_settled_count)
    };
    assert_eq!([page(10), page(30), page(50)], [(10, 26), (30, 6), (36, 0)]);
}

#[test]
fn the_shelf_follows_the_chosen_sort() {
    let at = |id: &str, created: i64, updated: i64| PartitionThreadInput {
        created_at_ms: Some(created),
        updated_at_ms: Some(updated),
        ..thread(id)
    };
    let mut list = open_shelves(vec![at("old", 1, 9), at("new", 5, 6)]);
    assert_eq!(row_ids(&partition_thread_list_v2(&list)), ["old", "new"]);
    list.preferences.sort = ThreadOrder::Created;
    assert_eq!(row_ids(&partition_thread_list_v2(&list)), ["new", "old"]);
}

#[test]
fn a_list_without_a_shelf_shows_ten_ordinary_rows_and_the_open_thread() {
    let threads: Vec<_> = (0..15)
        .map(|n| PartitionThreadInput {
            supports_settlement: false,
            last_prompt_at_ms: Some(1_000 - n),
            ..thread(&format!("t{n:02}"))
        })
        .collect();
    let mut list = input(threads);
    let first = partition_thread_list_v2(&list);
    assert_eq!((rows(&first).len(), first.hidden_idle_count), (10, 5));
    list.selected_thread_id = Some("t12".to_owned());
    assert!(row_ids(&partition_thread_list_v2(&list)).contains(&"t12"));
}

#[test]
fn a_search_reads_any_script_and_parts_of_words() {
    let titled = |id: &str, title: &str| PartitionThreadInput {
        title: title.to_owned(),
        ..thread(id)
    };
    let first = |query: &str, title: &str| {
        let mut list = input(vec![titled("other", "Notes"), titled("hit", title)]);
        list.search_query = query.to_owned();
        row_ids(&partition_thread_list_v2(&list))[0].to_owned()
    };
    for (query, title) in [
        ("🚀", "🚀 Launch checklist"),
        ("搜索", "实现全文搜索"),
        ("検索", "新しい検索機能"),
        ("검색", "전체 검색 기능"),
        ("ci", "Decision log"),
        ("AUTH", "Fix oauth redirect"),
        (".ts", "Rename index.ts"),
    ] {
        assert_eq!(first(query, title), "hit", "{query}");
    }
    // A word that stands nowhere keeps the order of the host's page.
    assert_eq!(first("railwya", "Railway hosting"), "other");
}

#[test]
fn an_idle_hit_that_nobody_settled_is_a_card() {
    let mut list = input(vec![thread("idle"), settled("done")]);
    list.search_query = "thread".to_owned();
    let layout = partition_thread_list_v2(&list);
    let card = |id: &str| {
        rows(&layout)
            .iter()
            .any(|row| row.thread_id == id && row.variant == PartitionRowVariant::Card)
    };
    assert_eq!((card("idle"), card("done")), (true, false));
}

#[test]
fn archived_threads_are_no_threads() {
    let layout = partition_thread_list_v2(&input(vec![PartitionThreadInput {
        is_archived: true,
        ..thread("gone")
    }]));
    assert!(layout.items.is_empty() && !layout.has_any_threads);
}

#[test]
fn a_group_counts_news_of_children_that_woke_or_need_the_person() {
    let child = |t: PartitionThreadInput| PartitionThreadInput {
        launch_origin: Some(BotLaunchOrigin {
            kind: "launch".to_owned(),
            thread_id: "lead".to_owned(),
            environment_id: None,
            via: None,
            work_kind: None,
        }),
        ..t
    };
    let counts = |t: PartitionThreadInput| {
        let layout = partition_thread_list_v2(&input(vec![kept("lead"), child(t)]));
        let group = layout.launch_groups[0].counts;
        (group.total, group.needs_you, group.unread)
    };
    let woke = PartitionThreadInput {
        is_woke: true,
        ..thread("kid")
    };
    assert_eq!(counts(woke), (1, 0, 1));
    let asks = PartitionThreadInput {
        unread_count: 1,
        ..with_status("kid", PartitionThreadStatus::Approval)
    };
    assert_eq!(counts(asks), (1, 1, 1));
}

#[test]
fn child_counts_never_count_a_thread_twice() {
    let resolved = |c: super::partition_models::ResolvedLauncherChildCounts| {
        (c.local_total, c.host_unsent, c.total_count)
    };
    let new_host = resolve_launcher_child_counts(5, 12, 40, Some(50), true, 2, 3);
    assert_eq!(resolved(new_host), (12, 36, 48));
    let old_host = resolve_launcher_child_counts(15, 15, 10, Some(13), false, 0, 3);
    assert_eq!(resolved(old_host), (15, 10, 25));
    let no_total = resolve_launcher_child_counts(4, 6, 19, None, false, 0, 4);
    assert_eq!(resolved(no_total), (6, 19, 25));
}

fn bot(id: &str, name: &str, machine: &str, session: &str) -> BotRosterEntry {
    BotRosterEntry {
        id: id.to_owned(),
        name: name.to_owned(),
        machine_id: machine.to_owned(),
        active_thread_id: Some(session.to_owned()),
        is_main: false,
    }
}

fn bot_thread(id: &str, machine: &str, bot_id: Option<&str>) -> BotVisibilityThread {
    BotVisibilityThread {
        id: id.to_owned(),
        machine_id: machine.to_owned(),
        bot_id: bot_id.map(str::to_owned),
        ..BotVisibilityThread::default()
    }
}

#[test]
fn a_bot_id_that_two_machines_have_names_the_one_of_the_thread() {
    let bots = [
        bot("bot-main", "Alpha", "a", "session-a"),
        bot("bot-main", "Beta", "b", "session-b"),
    ];
    let mut work = bot_thread("b::work", "b", None);
    work.launch_origin = Some(BotLaunchOrigin {
        kind: "launch".to_owned(),
        thread_id: "session-b".to_owned(),
        environment_id: None,
        via: None,
        work_kind: None,
    });
    let session = bot_thread("b::session-b", "b", Some("bot-main"));
    let found = resolve_dispatching_bot("b::work", &[work.clone(), session], &bots);
    assert_eq!(found.bot_name, "Beta");
    assert_eq!(found.resolved_bot_machine_id.as_deref(), Some("b"));

    // On a third machine the id says nothing, and where the thread came from decides.
    let mut away = work;
    away.id = "c::work".to_owned();
    away.machine_id = "c".to_owned();
    away.bot_id = Some("bot-main".to_owned());
    if let Some(origin) = away.launch_origin.as_mut() {
        origin.environment_id = Some("b".to_owned());
    }
    let found = resolve_dispatching_bot("c::work", &[away], &bots);
    assert_eq!(found.bot_name, "Beta");

    // An id that only one machine has is enough.
    let lone = bot_thread("c::lone", "c", Some("bot-ci"));
    let ci = [bot("bot-ci", "CI", "a", "session-ci")];
    let found = resolve_dispatching_bot("c::lone", &[lone], &ci);
    assert_eq!(found.exact_bot_id.as_deref(), Some("bot-ci"));
}

#[test]
fn a_held_bot_leaves_when_the_clock_was_set_back() {
    let held = [BotsFoldHoldEntry {
        thread_id: "bot".to_owned(),
        hold_until_ms: Some(3_602_500),
    }];
    assert!(bots_fold_hold_expire(&held, 0).is_empty());
    assert_eq!(bots_fold_hold_expire(&held, 3_600_000).len(), 1);
}

#[test]
fn bot_threads_are_known_with_and_without_their_machine() {
    for id in [
        "mac-studio::channel-bot:main",
        "env-1::goat-bot-session:abc",
    ] {
        assert!(is_goat_bot_thread_id(id), "{id}");
    }
    assert!(!is_goat_bot_thread_id("mac-studio::thr-person"));

    let mut work = bot_thread("mbp-1::thr_work", "mbp-1", None);
    work.launched_by = Some("thr_live_scoped_bot".to_owned());
    let known = std::iter::once("mbp-1::thr_live_scoped_bot".to_owned()).collect();
    assert!(is_bot_dispatched_work(&work, &known));
}
