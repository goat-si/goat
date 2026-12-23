use serde_json::json;

use super::*;
use crate::cache::default_conversation_cache_config;

const NOW: u64 = 1_766_450_000_000;

fn page(log: &str, epoch: Option<&str>, seqs: std::ops::RangeInclusive<u64>) -> String {
    let has_more = *seqs.start() > 1;
    let line = |seq: u64| {
        json!({
            "v": 1, "seq": seq, "at": format!("{log}-{seq}"), "type": "item.completed", "runId": "r",
            "item": {"id": format!("{log}-{seq}"), "type": "assistant_message", "text": log},
        })
    };
    let lines: Vec<_> = seqs.map(line).collect();
    let mut page = json!({"type": "page", "threadId": "t", "lines": lines, "hasMore": has_more});
    if let Some(epoch) = epoch {
        page["epoch"] = epoch.into();
    }
    page.to_string()
}

fn logs_in(page_json: &str) -> Vec<String> {
    let page: Value = serde_json::from_str(page_json).expect("json");
    let lines = page["lines"].as_array().expect("lines");
    let text = |line: &Value| line["item"]["text"].as_str().expect("text").to_owned();
    let mut logs: Vec<String> = lines.iter().map(text).collect();
    logs.dedup();
    logs
}

struct Phone {
    _dir: tempfile::TempDir,
    cache: Arc<ConversationCache>,
}

impl Phone {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("conv.sqlite").display().to_string();
        let cache = ConversationCache::new(path, default_conversation_cache_config());
        Phone {
            cache: cache.expect("cache"),
            _dir: dir,
        }
    }

    fn save(&self, page_json: String, at: u64) -> FfiThreadPageJoin {
        let kind = CacheWriteClass::Essential;
        let (env, thread) = ("env".to_owned(), "t".to_owned());
        self.cache
            .save_newest_thread_page(1, kind, env, thread, page_json, at)
            .expect("save")
    }

    fn save_older(&self, page_json: String, before: u64) -> Option<FfiThreadPageJoin> {
        let kind = CacheWriteClass::Essential;
        let (env, thread) = ("env".to_owned(), "t".to_owned());
        self.cache
            .save_older_thread_page(1, kind, env, thread, page_json, before)
            .expect("save")
    }

    fn write_row(&self, payload: String) {
        let kind = CacheWriteClass::Essential;
        let (env, thread) = ("env".to_owned(), "t".to_owned());
        self.cache
            .save_thread_baseline(1, kind, env, thread, 1, payload.into_bytes())
            .expect("write");
    }

    fn load(&self) -> Option<FfiSavedThreadPage> {
        let kind = CacheReadClass::Required;
        self.cache
            .load_thread_page(1, kind, "env".into(), "t".into())
            .expect("load")
    }

    fn row(&self) -> String {
        let kind = CacheReadClass::Required;
        let row = self
            .cache
            .load_thread_baseline(1, kind, "env".into(), "t".into());
        String::from_utf8(row.expect("load").expect("row").baseline).expect("utf-8")
    }
}

#[test]
fn a_rewritten_log_replaces_the_saved_lines() {
    let phone = Phone::new();
    assert_eq!(
        phone.save(page("old", Some("e1"), 1..=60), NOW).outcome,
        FfiThreadPageOutcome::First
    );
    let joined = phone.save(page("new", Some("e2"), 30..=59), NOW + 5);
    assert_eq!(joined.outcome, FfiThreadPageOutcome::Replaced);
    assert_eq!(joined.reason, Some(FfiThreadPageReason::EpochChanged));
    let saved = phone.load().expect("saved");
    assert_eq!(logs_in(&saved.page_json), ["new"]);
    let expected = FfiThreadPageMeta {
        epoch: Some("e2".into()),
        min_seq: Some(30),
        max_seq: Some(59),
        saved_at_ms: Some(NOW + 5),
        line_count: 30,
        has_more: true,
    };
    assert_eq!(saved.meta, expected);
    assert_eq!(joined.meta, expected);
}

#[test]
fn pages_of_one_log_grow_at_both_ends_across_a_restart() {
    let phone = Phone::new();
    assert_eq!(phone.save_older(page("a", Some("e1"), 1..=9), 10), None);
    phone.save(page("a", Some("e1"), 31..=60), NOW);
    let older = phone.save_older(page("a", Some("e1"), 1..=30), 31);
    let older = older.expect("a page is saved");
    assert_eq!((older.meta.min_seq, older.meta.has_more), (Some(1), false));
    assert_eq!(
        older.meta.saved_at_ms,
        Some(NOW),
        "older lines confirm nothing"
    );
    phone.save(page("a", Some("e1"), 55..=80), NOW + 9);
    let path = phone.cache.path();
    phone.cache.shutdown();
    let reopened = ConversationCache::new(path, default_conversation_cache_config());
    let kind = CacheReadClass::Required;
    let saved = reopened
        .expect("cache")
        .load_thread_page(1, kind, "env".into(), "t".into());
    let meta = saved.expect("load").expect("saved").meta;
    assert_eq!((meta.min_seq, meta.max_seq), (Some(1), Some(80)));
    assert_eq!((meta.line_count, meta.saved_at_ms), (80, Some(NOW + 9)));

    // An older part of another log changes nothing.
    let phone = Phone::new();
    phone.save(page("a", Some("e1"), 31..=60), NOW);
    let before = phone.row();
    let kept = phone.save_older(page("b", Some("e2"), 1..=30), 31);
    let kept = kept.expect("a page is saved");
    assert_eq!(kept.reason, Some(FfiThreadPageReason::OtherLog));
    assert_eq!(phone.row(), before);
}

#[test]
fn rows_of_older_versions_load_and_what_is_saved_now_loads_there() {
    let phone = Phone::new();
    let plain = page("a", None, 1..=30);
    for (row, at) in [
        (plain.clone(), None),
        (format!("{{\"savedAtMs\":{NOW},{}", &plain[1..]), Some(NOW)),
    ] {
        phone.write_row(row);
        let saved = phone.load().expect("page");
        assert_eq!((saved.meta.epoch, saved.meta.saved_at_ms), (None, at));
        assert_eq!((saved.meta.max_seq, saved.meta.line_count), (Some(30), 30));
        // A shared line proves the log, so the old row still counts.
        let joined = phone.save(page("a", Some("e1"), 25..=40), NOW + 1);
        assert_eq!(joined.outcome, FfiThreadPageOutcome::Joined);
        assert_eq!(joined.meta.min_seq, Some(1));
    }
    // An older version reads the row with the projection it always used.
    let row = phone.row();
    let project = |page: String| {
        crate::wire_project_thread_page_json(page, None).expect("an older version reads the page")
    };
    assert_eq!(project(row), project(page("a", None, 1..=40)));

    for other in [
        json!({"cursor": {"epoch": "e", "seq": 4}, "state": {}}),
        json!({"itemId": "i", "offset": 0, "text": "partial"}),
        json!({"type": "page", "lines": [], "hasMore": false}),
    ] {
        phone.write_row(other.to_string());
        assert_eq!(phone.load(), None, "{other}");
        let joined = phone.save(page("a", Some("e1"), 1..=3), NOW);
        assert_eq!(joined.outcome, FfiThreadPageOutcome::First);
    }
}

#[test]
fn a_reply_without_lines_leaves_the_row_and_its_age_alone() {
    let phone = Phone::new();
    phone.save(page("a", Some("e1"), 1..=3), NOW);
    let before = phone.row();
    let empty = json!({"type": "page", "lines": [], "hasMore": false});
    let kept = phone.save(empty.to_string(), NOW + 60_000);
    assert_eq!(kept.reason, Some(FfiThreadPageReason::EmptyReply));
    assert_eq!(kept.meta.saved_at_ms, Some(NOW));
    assert_eq!(phone.row(), before);
}

#[test]
fn saves_that_overlap_in_time_lose_no_line() {
    let phone = Phone::new();
    phone.save(page("a", Some("e1"), 100..=110), NOW);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for first in (1..=9).rev() {
                let from = first * 10;
                phone.save_older(page("a", Some("e1"), from..=from + 9), from + 10);
            }
        });
        scope.spawn(|| {
            for last in 111..=140 {
                phone.save(page("a", Some("e1"), last - 5..=last), NOW);
            }
        });
    });
    let meta = phone.load().expect("saved").meta;
    assert_eq!((meta.min_seq, meta.max_seq), (Some(10), Some(140)));
    assert_eq!(meta.line_count, 131);
}

#[test]
fn a_reply_that_is_no_page_is_refused() {
    let phone = Phone::new();
    for reply in ["", "[]", "{}", "{\"type\":\"error\",\"lines\":[]}"] {
        let joined = thread_page_join_newest(None, reply.into());
        assert!(matches!(
            joined,
            Err(FfiThreadWindowError::InvalidPage { .. })
        ));
        let kind = CacheWriteClass::Essential;
        let saved = phone.cache.save_newest_thread_page(
            1,
            kind,
            "env".into(),
            "t".into(),
            reply.into(),
            NOW,
        );
        assert!(matches!(
            saved,
            Err(ConversationCacheError::InvalidInput { .. })
        ));
    }
}

#[test]
fn the_tracker_names_missing_lines_per_thread() {
    let tracker = ThreadCoverageTracker::new();
    let page = |json: String| thread_page_meta(json).expect("page");
    let range = |from_seq, to_seq| FfiSeqRange { from_seq, to_seq };
    let first = FfiThreadPageSource::FirstFromHost;
    tracker.page_shown("a".into(), page(page_json(1, 40)), first);
    tracker.page_shown("b".into(), page(page_json(1, 40)), first);
    tracker.subscribed("a".into(), false);
    let received = tracker.lines_received("a".into(), range(61, 90));
    assert_eq!(received.and_then(|lines| lines.gap), Some(range(41, 60)));
    let left = tracker.gap_filled("a".into(), range(51, 60));
    assert_eq!(left, Some(range(41, 50)));
    assert_eq!(tracker.resume_point("a".into()).map(|at| at.seq), Some(40));
    assert_eq!(tracker.gap("b".into()), None);
    assert_eq!(tracker.lines_received("b".into(), range(0, 0)), None);
    tracker.forget("a".into());
    assert_eq!(tracker.newest_seq("a".into()), 0);
    assert_eq!(tracker.newest_seq("b".into()), 40);
}

fn page_json(from: u64, to: u64) -> String {
    page("a", Some("e1"), from..=to)
}

#[test]
fn the_exported_rules_answer_like_the_core() {
    let refused = |message: &str| FfiThreadOpenError::Refused {
        code: "store_error".into(),
        message: message.into(),
    };
    let classify = |message| classify_thread_open_failure(refused(message), "thr-1".into());
    assert_eq!(
        classify("thread thr-1 does not exist"),
        FfiThreadOpenFailure::Deleted
    );
    assert_eq!(classify("disk I/O error"), FfiThreadOpenFailure::HostError);

    let facts = FfiThreadLinkFacts {
        waiting_since_ms: Some(0),
        syncing_since_ms: None,
        socket_down_since_ms: None,
        is_reconnecting: false,
        failure: None,
    };
    let step = advance_thread_link(FfiThreadLinkState::Quiet, 0, facts, 4_000);
    assert_eq!(step.state, FfiThreadLinkState::Slow);

    let path = |is_relayed| FfiThreadLinkPath {
        is_relayed,
        is_metered: false,
        is_constrained: false,
    };
    let link = ThreadLinkQuality::new(path(false));
    assert_eq!(link.page_bytes(), 64 * 1024);
    for now in [0, 15_000, 30_000] {
        link.answered(100_000, 200, Some(40), now);
    }
    assert_eq!(link.tier(), FfiThreadLinkTier::Fast);
    assert_eq!(link.page_bytes(), 256 * 1024);
    let relayed = link.path_changed(path(true), 30_001);
    assert_eq!(relayed, FfiThreadLinkTier::Normal);
    assert_eq!(link.timed_out(30_002), FfiThreadLinkTier::Slow);
}
