use serde_json::{Value, json};

use super::coverage::{PageSource, ResumePoint, ThreadCoverage};
use super::inherited::{InheritedPages, join_older_inherited, without_open_requests};
use super::join::{
    JoinOutcome, KeepReason, PageJoin, ReplaceReason, is_saved_page_current, join_newest,
    join_older, join_range,
};
use super::link_quality::{LinkPath, LinkQuality, LinkSample, LinkTier};
use super::open_state::{
    LinkFacts, LinkState, OpenError, OpenFailure, ShownLink, advance_link, classify_open_failure,
};
use super::{SeqRange, ThreadPage};

/// Line `seq` of the log `log`. Two logs give the same number to different lines.
fn line(log: &str, seq: u64) -> Value {
    json!({
        "v": 1, "seq": seq, "at": format!("{log}-{seq}"), "type": "item.completed", "runId": "r",
        "item": {"id": format!("{log}-item-{seq}"), "type": "assistant_message", "text": log},
    })
}

fn page(log: &str, epoch: Option<&str>, seqs: std::ops::RangeInclusive<u64>) -> ThreadPage {
    let has_more = *seqs.start() > 1;
    let lines: Vec<Value> = seqs.map(|seq| line(log, seq)).collect();
    let mut page = json!({"type": "page", "threadId": "t", "lines": lines, "hasMore": has_more});
    if let Some(epoch) = epoch {
        page["epoch"] = epoch.into();
    }
    parse(page)
}

fn parse(page: Value) -> ThreadPage {
    ThreadPage::from_json(page.as_object().cloned().expect("object")).expect("page")
}

/// The numbers in order, and the log each line is from.
fn content(join: &PageJoin) -> Vec<(u64, String)> {
    let text = |line: &Value| line["item"]["text"].as_str().map(str::to_owned);
    join.page
        .lines
        .iter()
        .map(|line| {
            (
                line["seq"].as_u64().expect("seq"),
                text(line).expect("text"),
            )
        })
        .collect()
}

fn from_log(log: &str, seqs: std::ops::RangeInclusive<u64>) -> Vec<(u64, String)> {
    seqs.map(|seq| (seq, log.to_owned())).collect()
}

fn range(from: u64, to: u64) -> SeqRange {
    SeqRange::new(from, to).expect("range")
}

// ---- Joining a newest page ----

#[test]
fn a_rewritten_log_replaces_the_saved_lines() {
    // The new log overlaps the old numbers, continues them, or is shorter. Nothing of the old one may stay.
    for new in [40..=80, 101..=130, 1..=20, 200..=230] {
        let saved = page("old", Some("e1"), 1..=100);
        let joined = join_newest(Some(saved), page("new", Some("e2"), new.clone()));
        assert_eq!(
            joined.outcome,
            JoinOutcome::Replaced(ReplaceReason::EpochChanged)
        );
        assert_eq!(content(&joined), from_log("new", new));
        assert_eq!(joined.page.epoch.as_deref(), Some("e2"));
        assert_eq!(joined.gap, None, "another log has no gap to fill");
    }
}

#[test]
fn a_rewritten_log_replaces_the_saved_lines_when_nobody_names_the_log() {
    for (saved, incoming) in [(None, None), (None, Some("e2")), (Some("e1"), None)] {
        for new in [40..=80, 60..=120, 101..=130, 1..=20] {
            let saved = page("old", saved, 1..=100);
            let joined = join_newest(Some(saved), page("new", incoming, new.clone()));
            assert_eq!(
                joined.outcome,
                JoinOutcome::Replaced(ReplaceReason::Unproven)
            );
            assert_eq!(content(&joined), from_log("new", new));
        }
    }
}

#[test]
fn pages_of_one_log_join_where_they_touch() {
    for new in [80..=130, 100..=130, 101..=130] {
        let mut saved = page("a", Some("e1"), 50..=100);
        saved.has_more = true;
        let joined = join_newest(Some(saved), page("a", Some("e1"), new));
        assert_eq!(joined.outcome, JoinOutcome::Joined);
        assert_eq!(content(&joined), from_log("a", 50..=130));
        assert!(joined.page.has_more, "lines 1 to 49 are still on the host");
    }
    let whole = page("a", Some("e1"), 1..=100);
    let joined = join_newest(Some(whole), page("a", Some("e1"), 90..=130));
    assert!(!joined.page.has_more, "the saved page starts at line 1");
}

#[test]
fn without_an_epoch_a_shared_line_proves_only_what_comes_before_it() {
    let saved = page("a", None, 1..=100);
    let joined = join_newest(Some(saved.clone()), page("a", None, 90..=120));
    assert_eq!(joined.outcome, JoinOutcome::Joined);
    assert_eq!(content(&joined), from_log("a", 1..=120));

    // The same start, another end: lines 70 to 100 of the old log are gone.
    let mut rewritten = page("a", None, 60..=69);
    rewritten.lines.extend(page("b", None, 70..=80).lines);
    let joined = join_newest(Some(saved), rewritten);
    let expected = [from_log("a", 1..=69), from_log("b", 70..=80)].concat();
    assert_eq!(content(&joined), expected);
    assert_eq!(joined.page.epoch, None);
}

#[test]
fn lines_missing_between_two_pages_are_named() {
    let saved = page("a", Some("e1"), 1..=100);
    let joined = join_newest(Some(saved), page("a", Some("e1"), 131..=160));
    assert_eq!(joined.outcome, JoinOutcome::Replaced(ReplaceReason::Gap));
    assert_eq!(content(&joined), from_log("a", 131..=160));
    assert_eq!(joined.gap, Some(range(101, 130)));
    assert!(joined.page.has_more);
}

#[test]
fn an_overtaken_reply_takes_nothing_away() {
    let saved = page("a", Some("e1"), 50..=100);
    let joined = join_newest(Some(saved.clone()), page("a", Some("e1"), 60..=90));
    assert_eq!(content(&joined), from_log("a", 50..=100));
    let joined = join_newest(Some(saved.clone()), page("a", Some("e1"), 1..=30));
    assert_eq!(joined.outcome, JoinOutcome::KeptSaved(KeepReason::Late));
    assert_eq!(joined.page, saved);
}

#[test]
fn an_empty_reply_keeps_what_is_saved_unless_the_log_is_another_one() {
    let empty = |epoch: Option<&str>| {
        parse(json!({"type": "page", "lines": [], "hasMore": false, "epoch": epoch}))
    };
    let saved = page("a", Some("e1"), 1..=5);
    let joined = join_newest(Some(saved.clone()), empty(None));
    assert_eq!(joined.outcome, JoinOutcome::KeptSaved(KeepReason::Empty));
    assert_eq!(joined.page, saved);
    let joined = join_newest(Some(saved), empty(Some("e2")));
    assert_eq!(content(&joined), vec![]);
}

#[test]
fn a_saved_row_without_a_line_counts_as_nothing_saved() {
    let empty = parse(json!({"lines": []}));
    let new = page("a", Some("e1"), 3..=9);
    for saved in [None, Some(empty)] {
        let joined = join_newest(saved, new.clone());
        assert_eq!(joined.outcome, JoinOutcome::First);
        assert_eq!(joined.page, new);
    }
}

#[test]
fn a_page_keeps_its_unknown_fields_and_its_folded_turns() {
    let turn = |run: &str, from: u64, to: u64| json!({"runId": run, "fromSeq": from, "toSeq": to});
    let mut saved = page("a", Some("e1"), 1..=100);
    saved.folded_turns = vec![turn("r1", 10, 20), turn("r2", 60, 70), turn("r3", 92, 95)];
    let mut new = page("a", Some("e1"), 90..=130);
    new.folded_turns = vec![turn("r2", 60, 71)];
    new.rest.insert("machine".into(), json!({"nodeId": "n"}));
    let joined = join_newest(Some(saved), new).page;
    let expected = vec![turn("r1", 10, 20), turn("r2", 60, 71)];
    assert_eq!(joined.folded_turns, expected);
    let json = Value::Object(joined.clone().into_json());
    assert_eq!(json["machine"]["nodeId"], "n");
    assert_eq!(json["epoch"], "e1");
    assert_eq!(parse(json), joined);
}

// ---- Joining older lines ----

#[test]
fn older_lines_go_in_front_of_the_saved_page() {
    let saved = page("a", Some("e1"), 50..=60);
    let joined = join_older(saved, page("a", Some("e1"), 1..=49), 50);
    assert_eq!(joined.outcome, JoinOutcome::Joined);
    assert_eq!(content(&joined), from_log("a", 1..=60));
    assert!(!joined.page.has_more);
}

#[test]
fn older_lines_stay_out_when_they_do_not_belong_in_front() {
    let saved = page("a", Some("e1"), 50..=60);
    for (older, before, reason) in [
        (page("b", Some("e2"), 1..=49), 50, KeepReason::OtherLog),
        // The saved page starts at 50 now. These lines end at 29.
        (page("a", Some("e1"), 1..=29), 30, KeepReason::NotAdjacent),
        (page("a", Some("e1"), 70..=89), 90, KeepReason::NotAdjacent),
        (page("a", Some("e1"), 52..=54), 55, KeepReason::Late),
    ] {
        let joined = join_older(saved.clone(), older, before);
        assert_eq!(joined.outcome, JoinOutcome::KeptSaved(reason));
        assert_eq!(joined.page, saved);
    }
}

#[test]
fn older_lines_that_share_a_line_prove_their_log() {
    let saved = page("a", None, 50..=80);
    // Asked for with `before: 51`, so line 50 comes again.
    let joined = join_older(saved.clone(), page("a", Some("e1"), 20..=50), 51);
    assert_eq!(joined.outcome, JoinOutcome::Joined);
    assert_eq!(content(&joined), from_log("a", 20..=80));
    let kept = join_older(saved.clone(), page("b", None, 20..=50), 51);
    assert_eq!(kept.outcome, JoinOutcome::KeptSaved(KeepReason::OtherLog));
    assert_eq!(kept.page, saved);
}

// ---- Joining lines inside a page ----

#[test]
fn lines_inside_a_page_fill_it_and_unfold_their_turn() {
    let mut held = page("a", Some("e1"), 1..=60);
    held.lines
        .retain(|line| !(11..=19).contains(&line["seq"].as_u64().expect("seq")));
    held.folded_turns = vec![
        json!({"runId": "r1", "fromSeq": 10, "toSeq": 20}),
        json!({"runId": "r2", "fromSeq": 30, "toSeq": 40}),
    ];
    let joined = join_range(held.clone(), page("a", Some("e1"), 10..=20), range(10, 20));
    assert_eq!(joined.outcome, JoinOutcome::Joined);
    assert_eq!(content(&joined), from_log("a", 1..=60));
    assert_eq!(joined.page.folded_turns, held.folded_turns[1..]);
    // A part of the turn leaves it folded, because lines are still missing.
    let part = join_range(held.clone(), page("a", None, 15..=20), range(15, 20));
    assert_eq!(part.page.folded_turns, held.folded_turns);

    for (part, asked, reason) in [
        (
            page("b", Some("e2"), 10..=20),
            range(10, 20),
            KeepReason::OtherLog,
        ),
        (
            page("b", None, 10..=20),
            range(10, 20),
            KeepReason::OtherLog,
        ),
        (
            page("a", Some("e1"), 70..=80),
            range(70, 80),
            KeepReason::NotAdjacent,
        ),
        (
            parse(json!({"lines": []})),
            range(10, 20),
            KeepReason::Empty,
        ),
    ] {
        let kept = join_range(held.clone(), part, asked);
        assert_eq!(kept.outcome, JoinOutcome::KeptSaved(reason));
        assert_eq!(kept.page, held);
    }
}

#[test]
fn a_saved_page_counts_only_for_the_log_the_card_names() {
    let current = |epoch, newest| is_saved_page_current(Some("e1"), Some(100), epoch, newest);
    assert!(current(Some("e1"), Some(100)));
    assert!(current(Some("e1"), Some(180)));
    assert!(current(None, None));
    assert!(!current(Some("e2"), Some(180)));
    assert!(!current(Some("e1"), Some(99)));
    assert!(!is_saved_page_current(
        None,
        Some(100),
        Some("e1"),
        Some(99)
    ));
}

// ---- What a fork took over ----

fn segment(thread: &str, through: u64, lines: Vec<Value>) -> Value {
    json!({"threadId": thread, "epoch": "p", "through": through, "contextLines": [], "lines": lines})
}

fn inherited(value: Value) -> InheritedPages {
    InheritedPages::from_json(value).expect("inherited history")
}

#[test]
fn a_fork_keeps_the_older_parts_it_loaded() {
    let cursor = |through: u64| json!({"v": 1, "segment": 0, "through": through});
    let newest = json!({"status": "resolved", "segments": [segment("p", 20, vec![line("p", 20)])], "nextCursor": cursor(19)});
    let mut saved = page("a", Some("e1"), 1..=3);
    saved.inherited = Some(inherited(newest.clone()));

    // An older part goes in front and says where to continue.
    let mut older = parse(json!({"lines": [], "hasMore": true}));
    older.inherited = Some(inherited(
        json!({"status": "resolved", "segments": [segment("p", 19, vec![line("p", 19)])], "nextCursor": cursor(18)}),
    ));
    let joined = join_older(saved, older, 1);
    let held = joined.page.inherited.clone().expect("inherited");
    let through = |pages: &InheritedPages| -> Vec<u64> {
        let of = |segment: &Value| segment["through"].as_u64().expect("through");
        pages.segments.iter().map(of).collect()
    };
    assert_eq!(through(&held), vec![19, 20]);
    assert_eq!(held.next_cursor, Some(cursor(18)));
    assert!(held.has_more());
    assert!(!joined.page.has_more, "the fork's own lines are all here");

    // Opening the fork again sends the newest part once more, or none while its own lines come first.
    for again in [newest, json!({"status": "pending", "segments": []})] {
        let mut new = page("a", Some("e1"), 2..=5);
        new.inherited = Some(inherited(again));
        let reopened = join_newest(Some(joined.page.clone()), new).page;
        assert_eq!(reopened.inherited, Some(held.clone()));
    }

    // Another line of ancestors replaces what was held.
    let other = json!({"status": "resolved", "segments": [segment("q", 7, vec![line("q", 7)])]});
    let mut new = page("a", Some("e1"), 2..=5);
    new.inherited = Some(inherited(other.clone()));
    let reopened = join_newest(Some(joined.page), new).page;
    assert_eq!(reopened.inherited, Some(inherited(other)));
}

#[test]
fn a_part_of_a_fork_that_is_read_again_decides_where_to_continue() {
    let part =
        |from: u64, to: u64| segment("p", to, (from..=to).map(|seq| line("p", seq)).collect());
    let pages = |segments: Vec<Value>, next: u64| {
        inherited(
            json!({"status": "resolved", "segments": segments, "nextCursor": {"through": next}}),
        )
    };
    let held = pages(vec![part(10, 14), part(15, 20)], 9);
    // The host sent more lines at once this time, and its cursor continues before them.
    let again = pages(vec![part(12, 20)], 11);
    let joined = join_older_inherited(Some(held.clone()), Some(again.clone()));
    assert_eq!(joined, Some(again));
    // The same part again takes nothing away.
    let same = join_older_inherited(Some(held.clone()), Some(pages(vec![part(15, 20)], 14)));
    assert_eq!(same.expect("pages").segments, held.segments);
}

#[test]
fn inherited_history_of_an_unexpected_shape_is_left_alone() {
    let odd = inherited(json!({"segments": [1, "x", null, {"lines": 5}]}));
    assert_eq!(without_open_requests(odd.clone()), odd);
}

#[test]
fn a_fork_never_offers_a_request_another_thread_left_open() {
    let opened = |id: &str, item: &str| json!({"seq": 1, "type": "request.opened", "requestId": id, "runId": "r", "itemId": item});
    let item = |id: &str, kind: &str| json!({"seq": 2, "type": "item.completed", "runId": "r", "item": {"id": id, "type": kind}});
    let resolved = |id: &str| json!({"seq": 3, "type": "request.resolved", "requestId": id, "outcome": "accept"});
    let kept = |pages: InheritedPages| -> Vec<Value> {
        let lines = |segment: &Value| segment["lines"].as_array().cloned().expect("lines");
        without_open_requests(pages)
            .segments
            .iter()
            .flat_map(lines)
            .collect()
    };
    let older = vec![
        opened("answered", "i1"),
        item("i1", "approval_request"),
        opened("open", "i2"),
        item("i2", "user_input_request"),
        item("i3", "approval_request"),
        item("i4", "assistant_message"),
    ];
    // The answer lies in the newer part.
    let pages = json!({"status": "resolved", "segments": [
        segment("p", 9, older.clone()),
        segment("p", 20, vec![resolved("answered")]),
    ]});
    let expected = vec![
        older[0].clone(),
        older[1].clone(),
        older[5].clone(),
        resolved("answered"),
    ];
    assert_eq!(kept(inherited(pages)), expected);

    // An answer in another thread is about another request.
    let pages = json!({"status": "resolved", "segments": [
        segment("p", 9, vec![opened("answered", "i1")]),
        segment("q", 20, vec![resolved("answered")]),
    ]});
    assert_eq!(kept(inherited(pages)), vec![resolved("answered")]);
}

// ---- Coverage ----

#[test]
fn a_replay_that_skips_lines_opens_a_gap() {
    let mut thread = ThreadCoverage::default();
    thread.page(Some("e1"), Some(range(1, 100)), PageSource::FirstFromHost);
    thread.subscribed(false);
    let received = thread.received(range(131, 160));
    assert_eq!(received.known_before, 100);
    assert_eq!(received.gap, Some(range(101, 130)));
    assert!(!received.joins_page);
    // A subscription started now must ask for the missing lines, not only for what follows line 160.
    let resume = |seq| {
        let epoch = "e1".to_owned();
        Some(ResumePoint { epoch, seq })
    };
    assert_eq!(thread.resume_point(), resume(100));
    // Live lines do not close it. Parts come newest first.
    assert_eq!(thread.received(range(161, 161)).gap, None);
    assert_eq!(thread.filled(range(121, 130)), Some(range(101, 120)));
    assert_eq!(
        thread.filled(range(101, 110)),
        Some(range(101, 120)),
        "not at the end"
    );
    assert_eq!(thread.filled(range(90, 125)), None);
    assert_eq!(thread.resume_point(), resume(161));
}

#[test]
fn a_replay_that_touches_the_page_joins_it() {
    for from in [60, 101] {
        let mut thread = ThreadCoverage::default();
        thread.page(None, Some(range(1, 100)), PageSource::FirstFromHost);
        thread.subscribed(false);
        let received = thread.received(range(from, 120));
        assert!(received.joins_page && received.gap.is_none());
        assert_eq!(thread.newest(), 120);
        assert!(
            !thread.received(range(121, 121)).joins_page,
            "only the first lines"
        );
    }
    // With a position the host names the gap itself.
    let mut thread = ThreadCoverage::default();
    thread.page(Some("e1"), Some(range(1, 100)), PageSource::Saved);
    thread.subscribed(true);
    assert_eq!(thread.received(range(151, 160)).gap, None);
    thread.caught_up("e1", 160, Some(range(101, 150)));
    assert_eq!(thread.gap(), Some(range(101, 150)));
    // The connection dropped before the gap was filled, and more lines are missing now.
    thread.caught_up("e1", 260, Some(range(161, 250)));
    assert_eq!(thread.gap(), Some(range(101, 250)));
    // A newest page closes only what it reaches back over.
    let later = PageSource::LaterFromHost;
    thread.page(Some("e1"), Some(range(255, 262)), later);
    assert_eq!(
        (thread.gap(), thread.newest()),
        (Some(range(101, 250)), 262)
    );
    thread.page(Some("e1"), Some(range(201, 262)), later);
    assert_eq!(thread.gap(), Some(range(101, 200)));
    thread.page(Some("e1"), None, later);
    assert_eq!(thread.gap(), Some(range(101, 200)));
    thread.page(Some("e1"), Some(range(90, 262)), later);
    assert_eq!((thread.gap(), thread.newest()), (None, 262));
}

#[test]
fn a_replay_over_a_saved_page_has_to_prove_its_log() {
    for epoch in [None, Some("e1")] {
        let mut thread = ThreadCoverage::default();
        thread.page(epoch, Some(range(1, 100)), PageSource::Saved);
        thread.subscribed(false);
        let received = thread.received(range(60, 120));
        assert!(received.joins_as_page && !received.joins_page);
        assert!(!thread.received(range(121, 121)).joins_as_page);
        // From the first page of the host on, its log is known.
        thread.page(epoch, Some(range(90, 121)), PageSource::FirstFromHost);
        thread.subscribed(false);
        let received = thread.received(range(110, 130));
        assert!(received.joins_page && !received.joins_as_page);
    }
}

#[test]
fn the_first_page_of_the_host_closes_only_the_gap_it_reaches() {
    let mut thread = ThreadCoverage::default();
    thread.page(None, Some(range(1, 100)), PageSource::Saved);
    thread.subscribed(false);
    assert_eq!(thread.received(range(351, 400)).gap, Some(range(101, 350)));
    thread.caught_up("e1", 400, None);
    thread.page(None, Some(range(371, 400)), PageSource::FirstFromHost);
    assert_eq!(thread.gap(), Some(range(101, 350)));
    thread.dropped_older_lines();
    assert_eq!(thread.gap(), None);
}

#[test]
fn a_second_replay_keeps_the_first_gap_open() {
    let mut thread = ThreadCoverage::default();
    thread.page(None, Some(range(1, 10)), PageSource::Saved);
    for (first, last, gap) in [(20, 30, range(11, 19)), (40, 50, range(11, 39))] {
        thread.subscribed(false);
        assert_eq!(thread.received(range(first, last)).gap, Some(gap));
        assert_eq!(thread.gap(), Some(gap));
    }
    // The end of the number range is no reason to stop working.
    thread.page(None, Some(range(1, u64::MAX)), PageSource::Saved);
    thread.subscribed(false);
    assert_eq!(thread.received(range(5, 6)).gap, None);
}

#[test]
fn numbers_of_an_old_log_do_not_count_in_a_new_one() {
    let mut thread = ThreadCoverage::default();
    thread.page(Some("e1"), Some(range(1, 500)), PageSource::Saved);
    thread.caught_up("e2", 40, None);
    assert_eq!(thread.newest(), 40);
    thread.page(Some("e3"), Some(range(1, 12)), PageSource::LaterFromHost);
    assert_eq!(thread.newest(), 12);
    // Nobody named the log, so the first page of the host decides.
    let mut thread = ThreadCoverage::default();
    thread.page(None, Some(range(1, 500)), PageSource::Saved);
    thread.page(None, Some(range(1, 30)), PageSource::FirstFromHost);
    assert_eq!(thread.newest(), 30);
    // An overtaken page of the same log does not take the thread back.
    thread.page(None, Some(range(1, 25)), PageSource::LaterFromHost);
    assert_eq!(thread.newest(), 30);
}

#[test]
fn a_page_of_an_unknown_log_is_no_place_to_resume() {
    let mut thread = ThreadCoverage::default();
    thread.page(None, Some(range(1, 100)), PageSource::Saved);
    assert_eq!(thread.resume_point(), None);
    // The end of a replay names the log of the replay, not the one the saved page came from.
    thread.caught_up("e1", 180, None);
    assert_eq!(thread.resume_point(), None);
    thread.page(None, Some(range(1, 181)), PageSource::FirstFromHost);
    let epoch = "e1".to_owned();
    assert_eq!(thread.resume_point(), Some(ResumePoint { epoch, seq: 181 }));
}

// ---- Open state ----

#[test]
fn a_thread_the_store_calls_missing_is_deleted() {
    let refused =
        |code, message| classify_open_failure(&OpenError::Refused { code, message }, "thr-1");
    assert_eq!(
        refused("store_error", "thread thr-1 does not exist"),
        OpenFailure::Deleted
    );
    // Everything else the store says leaves the messages on screen.
    for message in [
        "disk I/O error",
        "thread thr-10 does not exist",
        "thread thr-parent does not exist",
        "file thr-1 does not exist",
        "thread thr-1 is locked",
    ] {
        assert_eq!(
            refused("store_error", message),
            OpenFailure::HostError,
            "{message}"
        );
    }
    assert_eq!(
        refused("internal", "thread thr-1 does not exist"),
        OpenFailure::HostError
    );
    for code in ["thread_missing", "thread_not_found", "thread_deleted"] {
        assert_eq!(refused(code, ""), OpenFailure::Deleted, "{code}");
    }
}

#[test]
fn a_slow_or_unreachable_computer_is_not_a_host_error() {
    for (code, message, failure) in [
        ("remote_unreachable", "no route", OpenFailure::Unreachable),
        ("timeout", "", OpenFailure::Slow),
        ("pending_limit_exceeded", "", OpenFailure::Slow),
        ("remote_error", "request Timed Out", OpenFailure::Slow),
        ("revoked", "", OpenFailure::SignInRequired),
        ("remote_error", "boom", OpenFailure::HostError),
    ] {
        let error = OpenError::Refused { code, message };
        assert_eq!(classify_open_failure(&error, "t"), failure, "{code}");
    }
    let own = |error| classify_open_failure(&error, "t");
    assert_eq!(own(OpenError::TimedOut), OpenFailure::Slow);
    assert_eq!(own(OpenError::ConnectionLost), OpenFailure::Offline);
    assert_eq!(own(OpenError::SessionEnded), OpenFailure::SignInRequired);
}

#[test]
fn connection_labels_wait_and_then_stay_a_moment() {
    let facts = LinkFacts {
        waiting_since_ms: Some(1_000),
        syncing_since_ms: Some(1_000),
        ..LinkFacts::default()
    };
    let mut shown = ShownLink::default();
    let mut seen = Vec::new();
    let mut now = 1_000;
    loop {
        let step = advance_link(shown, &facts, now);
        shown = step.shown;
        seen.push((now, shown.state));
        let Some(next) = step.next_check_ms else {
            break;
        };
        now = next;
    }
    assert_eq!(
        seen,
        [
            (1_000, LinkState::Quiet),
            (1_800, LinkState::Syncing),
            (5_000, LinkState::Slow),
        ]
    );
    // The page arrives right after the label changed.
    let step = advance_link(shown, &LinkFacts::default(), 5_100);
    assert_eq!((step.shown, step.next_check_ms), (shown, Some(5_600)));
    let step = advance_link(shown, &LinkFacts::default(), 5_600);
    assert_eq!(step.shown.state, LinkState::Quiet);
}

#[test]
fn a_dropped_socket_is_offline_only_after_a_while() {
    let state = |facts: &LinkFacts, now| advance_link(ShownLink::default(), facts, now).shown.state;
    let dropped = LinkFacts {
        socket_down_since_ms: Some(10_000),
        failure: Some(OpenFailure::Offline),
        ..LinkFacts::default()
    };
    assert_eq!(state(&dropped, 14_999), LinkState::Quiet);
    assert_eq!(state(&dropped, 15_000), LinkState::Offline);
    let failed = |failure| LinkFacts {
        failure: Some(failure),
        ..LinkFacts::default()
    };
    // A timeout never reads as offline.
    assert_eq!(state(&failed(OpenFailure::Slow), 0), LinkState::Stale);
    assert_eq!(
        state(&failed(OpenFailure::Unreachable), 0),
        LinkState::Offline
    );
    let sign_in = failed(OpenFailure::SignInRequired);
    assert_eq!(state(&sign_in, 0), LinkState::SignInRequired);
    let again = LinkFacts {
        is_reconnecting: true,
        ..dropped
    };
    assert_eq!(state(&again, 60_000), LinkState::Reconnecting);
}

// ---- Link quality ----

const DIRECT: LinkPath = LinkPath {
    is_relayed: false,
    is_metered: false,
    is_constrained: false,
};

/// An answer of 64 KiB at `kib_per_s`, 100 ms away.
fn answer(kib_per_s: u64) -> LinkSample {
    LinkSample {
        bytes: 64 * 1024,
        elapsed_ms: 64_000 / kib_per_s + 100,
        round_trip_ms: Some(100),
    }
}

#[test]
fn tiers_ask_for_the_agreed_sizes() {
    assert_eq!(LinkQuality::new(DIRECT).tier(), LinkTier::Normal);
    let sizes = [
        LinkTier::Fast,
        LinkTier::Normal,
        LinkTier::Slow,
        LinkTier::Minimal,
    ]
    .map(|tier| tier.page_bytes() / 1024);
    assert_eq!(sizes, [256, 64, 32, 16]);
}

#[test]
fn a_bad_answer_steps_down_at_once() {
    for (sample, tier) in [
        (answer(200), LinkTier::Normal),
        (answer(50), LinkTier::Slow),
        (answer(10), LinkTier::Minimal),
        (
            LinkSample {
                round_trip_ms: Some(700),
                ..answer(1_000)
            },
            LinkTier::Slow,
        ),
        (
            LinkSample {
                bytes: 100,
                elapsed_ms: 2_000,
                round_trip_ms: Some(1_600),
            },
            LinkTier::Minimal,
        ),
    ] {
        assert_eq!(
            LinkQuality::new(DIRECT).answered(sample, 0),
            tier,
            "{sample:?}"
        );
    }
    let mut link = LinkQuality::new(DIRECT);
    assert_eq!(link.timed_out(0), LinkTier::Slow);
    assert_eq!(link.timed_out(1), LinkTier::Minimal);
    // An answer in between starts the count again.
    let mut link = LinkQuality::new(DIRECT);
    link.timed_out(0);
    link.answered(answer(50), 1);
    assert_eq!(link.timed_out(2), LinkTier::Slow);
}

#[test]
fn a_step_up_takes_three_good_answers_and_30_seconds() {
    let mut link = LinkQuality::new(DIRECT);
    assert_eq!(link.timed_out(0), LinkTier::Slow);
    // Three good answers, too early.
    for now in [1_000, 2_000, 3_000, 29_999] {
        assert_eq!(link.answered(answer(900), now), LinkTier::Slow, "{now}");
    }
    assert_eq!(link.answered(answer(900), 30_000), LinkTier::Normal);
    // One tier at a time, and each one is held again.
    for now in [31_000, 32_000, 59_999] {
        assert_eq!(link.answered(answer(900), now), LinkTier::Normal, "{now}");
    }
    assert_eq!(link.answered(answer(900), 60_000), LinkTier::Fast);

    // Late enough, too few good answers in a row.
    let mut link = LinkQuality::new(DIRECT);
    link.timed_out(0);
    for (rate, now) in [
        (900, 40_000),
        (900, 41_000),
        (50, 42_000),
        (900, 43_000),
        (900, 44_000),
    ] {
        assert_eq!(link.answered(answer(rate), now), LinkTier::Slow, "{now}");
    }
    assert_eq!(link.answered(answer(900), 45_000), LinkTier::Normal);
}

#[test]
fn a_small_answer_never_proves_a_fast_link() {
    let small = LinkSample {
        bytes: 2_000,
        elapsed_ms: 60,
        round_trip_ms: Some(50),
    };
    let mut link = LinkQuality::new(DIRECT);
    link.timed_out(0);
    for now in [30_000, 31_000, 32_000] {
        link.answered(small, now);
    }
    // Slow requests are small themselves, so the way back to Normal has to stay open.
    assert_eq!(link.tier(), LinkTier::Normal);
    for now in (62_000..200_000).step_by(1_000) {
        assert_eq!(link.answered(small, now), LinkTier::Normal);
    }
}

#[test]
fn relayed_and_metered_links_stop_at_normal() {
    let relayed = LinkPath {
        is_relayed: true,
        ..DIRECT
    };
    let metered = LinkPath {
        is_metered: true,
        ..DIRECT
    };
    let constrained = LinkPath {
        is_constrained: true,
        ..DIRECT
    };
    for (path, best) in [
        (relayed, LinkTier::Normal),
        (metered, LinkTier::Normal),
        (constrained, LinkTier::Slow),
        (DIRECT, LinkTier::Fast),
    ] {
        let mut link = LinkQuality::new(path);
        for now in (0..200_000).step_by(1_000) {
            link.answered(answer(5_000), now);
        }
        assert_eq!(link.tier(), best, "{path:?}");
        assert_eq!(
            link.path_changed(relayed, 200_000),
            best.min(LinkTier::Normal)
        );
    }
    // A new network starts over.
    let mut link = LinkQuality::new(relayed);
    link.timed_out(0);
    assert_eq!(link.network_changed(DIRECT), LinkTier::Normal);
}
