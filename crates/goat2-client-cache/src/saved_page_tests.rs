//! Saved thread pages: the size budget, the order pages leave the cache in, and rows older versions wrote.

use serde_json::json;

use crate::{
    CacheConfig, CacheError, CacheWrite, ClientCache, MAX_THREAD_PAGE_BYTES, ReadClass, SavedPage,
    WriteClass,
};

fn open_temp_cache() -> (tempfile::TempDir, ClientCache) {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = ClientCache::open(dir.path().join("conv.sqlite"), 1, CacheConfig::default())
        .expect("open cache");
    (dir, cache)
}

fn save(cache: &ClientCache, scope: &str, seq: u64, payload: Vec<u8>) {
    cache
        .write(
            1,
            WriteClass::Essential,
            CacheWrite::ReplaceBaseline {
                scope: scope.into(),
                seq,
                payload,
            },
        )
        .expect("save");
}

fn load(cache: &ClientCache, scope: &str) -> Option<Vec<u8>> {
    cache
        .load_scope(1, ReadClass::Required, scope)
        .expect("load")
        .value
        .map(|snapshot| snapshot.baseline)
}

fn line(seq: u64, text_bytes: usize) -> serde_json::Value {
    json!({
        "v": 1, "seq": seq, "at": format!("2026-12-23T00:00:{:02}Z", seq % 60), "type": "item.completed",
        "item": {"id": format!("item-{seq}"), "type": "assistant_message", "text": "x".repeat(text_bytes)},
    })
}

fn page(seqs: std::ops::RangeInclusive<u64>, text_bytes: usize) -> Vec<u8> {
    let lines: Vec<_> = seqs.map(|seq| line(seq, text_bytes)).collect();
    serde_json::to_vec(
        &json!({"type": "page", "threadId": "thr", "lines": lines, "hasMore": false}),
    )
    .expect("json")
}

#[test]
fn reading_a_thread_keeps_it_when_the_budget_is_full() {
    let (_dir, cache) = open_temp_cache();
    let blob = vec![7u8; 1024 * 1024];
    for i in 0..8 {
        save(&cache, &format!("env:thr-{i}"), 1, blob.clone());
    }
    assert!(load(&cache, "env:thr-0").is_some(), "8 MiB fit");
    save(&cache, "env:thr-8", 1, blob);
    assert!(
        load(&cache, "env:thr-0").is_some(),
        "the thread that was just read stays"
    );
    assert!(
        load(&cache, "env:thr-1").is_none(),
        "the thread nobody opened for longest goes"
    );
    assert!(cache.verify_consistency(1).expect("verify").is_empty());
}

#[test]
fn small_threads_are_kept_past_the_old_limit_of_24() {
    let (_dir, cache) = open_temp_cache();
    for i in 0..60 {
        save(&cache, &format!("env:thr-{i:02}"), 3, page(1..=3, 10));
    }
    assert!(load(&cache, "env:thr-00").is_some());
}

#[test]
fn one_page_takes_at_most_256_kib_and_keeps_its_newest_lines() {
    let (_dir, cache) = open_temp_cache();
    let big = page(1..=100, 8 * 1024);
    assert!(big.len() > 800 * 1024);
    save(&cache, "env:thr", 100, big);
    let kept = load(&cache, "env:thr").expect("saved");
    assert!(kept.len() <= 256 * 1024, "{} bytes", kept.len());
    let kept: serde_json::Value = serde_json::from_slice(&kept).expect("json");
    let seqs: Vec<u64> = kept["lines"]
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| line["seq"].as_u64().expect("seq"))
        .collect();
    assert_eq!(seqs.last(), Some(&100));
    assert!(seqs.windows(2).all(|w| w[0] + 1 == w[1]), "{seqs:?}");
    assert!(seqs.len() > 20, "{seqs:?}");
    assert_eq!(kept["hasMore"], true, "the dropped lines can be read again");
}

#[test]
fn looking_at_a_thread_without_showing_it_does_not_keep_it() {
    let (_dir, cache) = open_temp_cache();
    let blob = vec![7u8; 1024 * 1024];
    for i in 0..8 {
        save(&cache, &format!("env:thr-{i}"), 1, blob.clone());
    }
    let peeked = cache.peek_scope(1, ReadClass::Required, "env:thr-0");
    assert!(peeked.expect("peek").value.is_some());
    let prefetch = cache.load_scope(1, ReadClass::Speculative, "env:thr-0");
    assert!(prefetch.expect("prefetch").value.is_some());
    save(&cache, "env:thr-8", 1, blob);
    assert!(load(&cache, "env:thr-0").is_none());
}

#[test]
fn a_read_refreshes_nothing_while_the_app_leaves_the_foreground() {
    let (_dir, cache) = open_temp_cache();
    save(&cache, "env:a", 1, page(1..=1, 1));
    save(&cache, "env:b", 1, page(1..=1, 1));
    cache.pause_writes(1);
    assert!(load(&cache, "env:a").is_some());
    let report = cache.quiesce_and_close(1, 1_000);
    assert_eq!(cache.stats().committed_writes, 2);
    assert_eq!((report.drained_writes, report.cancelled_writes), (0, 0));
    assert_eq!(report.open_connections_after, 0);
}

#[test]
fn a_background_drain_waits_for_the_refresh_a_read_queued() {
    let (_dir, cache) = open_temp_cache();
    save(&cache, "env:a", 1, page(1..=1, 1));
    save(&cache, "env:b", 1, page(1..=1, 1));
    assert!(load(&cache, "env:a").is_some());
    let report = cache.quiesce_and_close(1, 5_000);
    assert_eq!(cache.stats().committed_writes, 3);
    assert_eq!((report.drained_writes, report.cancelled_writes), (0, 0));
    assert_eq!(report.open_connections_after, 0);
}

#[test]
fn a_page_replaces_only_the_row_it_was_joined_with() {
    let (_dir, cache) = open_temp_cache();
    let replace = |expected: Option<(u64, Vec<u8>)>, seq, payload: Vec<u8>| {
        let scope = "env:thr".to_owned();
        let op = CacheWrite::ReplaceThreadPage {
            scope,
            expected,
            seq,
            payload,
        };
        cache.write(1, WriteClass::Essential, op)
    };
    let (first, second, third) = (page(1..=3, 1), page(1..=5, 1), page(1..=9, 1));
    replace(None, 3, first.clone()).expect("nothing is saved yet");
    assert!(matches!(
        replace(None, 5, second.clone()),
        Err(CacheError::CursorMismatch { .. })
    ));
    replace(Some((3, first.clone())), 5, second.clone()).expect("joined with the saved page");
    assert!(matches!(
        replace(Some((3, first)), 9, third),
        Err(CacheError::CursorMismatch { .. })
    ));
    assert_eq!(load(&cache, "env:thr"), Some(second));
}

#[test]
fn rows_older_versions_saved_still_read_as_pages() {
    // iOS wrote the page alone, Android put the time in front of the host's reply.
    let ios = page(4..=6, 5);
    let read = SavedPage::decode(&ios).expect("iOS row");
    assert_eq!((read.meta.min_seq, read.meta.max_seq), (Some(4), Some(6)));
    assert_eq!((read.meta.epoch, read.meta.saved_at_ms), (None, None));
    let android = [b"{\"savedAtMs\":1766450000000,", &ios[1..]].concat();
    let read = SavedPage::decode(&android).expect("Android row");
    assert_eq!(read.meta.saved_at_ms, Some(1_766_450_000_000));
    assert_eq!(read.meta.max_seq, Some(6));
    // Rows of other shapes are not pages.
    for other in [
        json!({"cursor": {"epoch": "e", "seq": 4}, "state": {}}),
        json!({"itemId": "i", "offset": 0, "text": "partial", "isFinal": false, "replace": false}),
        json!({"type": "history_backfill", "lines": []}),
        json!(["page"]),
    ] {
        assert_eq!(SavedPage::decode(other.to_string().as_bytes()), None);
    }
    assert_eq!(SavedPage::decode(b"{\"lines\":["), None);
}

#[test]
fn the_metadata_is_part_of_the_page_an_older_version_reads() {
    let mut saved = SavedPage::decode(&page(4..=6, 5)).expect("page");
    saved.meta.epoch = Some("ep-\"1\"".into());
    saved.meta.saved_at_ms = Some(1_766_450_000_000);
    let row = String::from_utf8(saved.encode()).expect("utf-8");
    // Released Android versions find the time only at the very start.
    assert!(row.starts_with("{\"savedAtMs\":1766450000000,"), "{row}");
    let json: serde_json::Value = serde_json::from_str(&row).expect("json");
    assert_eq!(json["epoch"], "ep-\"1\"");
    assert_eq!((&json["minSeq"], &json["maxSeq"]), (&json!(4), &json!(6)));
    assert_eq!(json["type"], "page");
    assert_eq!(json["lines"].as_array().map(Vec::len), Some(3));
    assert_eq!(SavedPage::decode(row.as_bytes()), Some(saved));
}

#[test]
fn the_range_comes_from_the_lines_when_an_older_version_added_some() {
    let mut row: serde_json::Value = serde_json::from_slice(&page(1..=6, 5)).expect("json");
    row["epoch"] = "ep-1".into();
    row["minSeq"] = 4.into();
    row["maxSeq"] = 6.into();
    let read = SavedPage::decode(row.to_string().as_bytes()).expect("page");
    assert_eq!((read.meta.min_seq, read.meta.max_seq), (Some(1), Some(6)));
}

#[test]
fn a_page_over_the_limit_loses_what_a_fork_took_over_first() {
    let mut row: serde_json::Value = serde_json::from_slice(&page(1..=20, 4 * 1024)).expect("json");
    let segment = |through: u64| json!({"threadId": "parent", "epoch": "p", "through": through, "contextLines": [], "lines": [line(through, 100 * 1024)]});
    row["inheritedHistory"] = json!({
        "status": "resolved", "segments": [segment(10), segment(20)], "nextCursor": {"through": 9},
    });
    row["foldedTurns"] = json!([{"runId": "r1", "fromSeq": 1, "toSeq": 2}]);
    let mut saved = SavedPage::decode(row.to_string().as_bytes()).expect("page");
    saved.trim_to(MAX_THREAD_PAGE_BYTES);
    let inherited = &saved.page["inheritedHistory"];
    assert_eq!(inherited["segments"].as_array().map(Vec::len), Some(1));
    assert_eq!(inherited["segments"][0]["through"], 20);
    assert_eq!(inherited["status"], "pending");
    assert_eq!(inherited.get("nextCursor"), None);
    assert_eq!(saved.meta.min_seq, Some(1), "its own lines all stay");
    assert_eq!(saved.page["hasMore"], false);

    saved.trim_to(40 * 1024);
    assert!(saved.encode().len() <= 40 * 1024);
    assert_eq!(saved.page["inheritedHistory"]["segments"], json!([]));
    assert_eq!(saved.page["hasMore"], true);
    assert_eq!(saved.meta.max_seq, Some(20));
    assert!(saved.meta.min_seq > Some(2));
    assert_eq!(saved.page["foldedTurns"], json!([]));

    saved.trim_to(1);
    let newest = (saved.meta.min_seq, saved.meta.max_seq);
    assert_eq!(newest, (Some(20), Some(20)), "the newest line always stays");
}
