//! goat.jsonl compaction (PRD perf finding 9): history before a checkpoint written after
//! run.finished moves into sealed goat.<first>-<last>.jsonl.zst segments; every read and restart
//! path must see the same thread as an uncompacted log.

mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Faults, Store, StoreError, StoreOptions, testing};
use std::path::Path;

const SMALL: u64 = 8 * 1024;

fn open_with(dir: &Path, compact_bytes: u64, faults: Faults) -> Store {
    Store::open(
        dir,
        StoreOptions {
            compact_bytes,
            faults,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

/// `runs` runs of ~1.4 KB each on thread t.
fn fill(store: &Store, runs: usize) {
    let t = tid("t");
    if store.card(&t).unwrap().is_none() {
        store
            .create_thread(Some(t.clone()), created("big", "/w"))
            .unwrap();
    }
    let start = store.fold(&t).unwrap().unwrap().counters.runs as usize;
    for n in start..start + runs {
        store
            .append(
                &t,
                full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900)),
            )
            .unwrap();
    }
}

fn segments(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("threads/t"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".jsonl.zst") || n.ends_with(".partial"))
        .collect();
    names.sort();
    names
}

fn hot_first_line(dir: &Path) -> LogLine {
    let text = log_text(dir, "t");
    serde_json::from_str(text.lines().nth(1).unwrap()).unwrap()
}

/// Every line by paging back from the head to seq 1, oldest first.
fn page_all(store: &Store) -> Vec<LogLine> {
    let t = tid("t");
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    let mut before = head + 1;
    let mut all: Vec<LogLine> = Vec::new();
    loop {
        let page = store.read_page(&t, before, 7).unwrap();
        assert!(!page.lines.is_empty());
        before = page.lines[0].seq;
        let mut lines = page.lines;
        lines.extend(all);
        all = lines;
        if !page.has_more {
            return all;
        }
    }
}

fn raw_all(store: &Store) -> Vec<String> {
    let t = tid("t");
    let mut out = Vec::new();
    loop {
        let batch = store.read_raw(&t, out.len() as u64, 5).unwrap();
        if batch.is_empty() {
            return out;
        }
        out.extend(batch);
    }
}

fn events(lines: &[LogLine]) -> Vec<(u64, String)> {
    lines
        .iter()
        .map(|l| (l.seq, serde_json::to_string(&l.event).unwrap()))
        .collect()
}

/// The same thread written without compaction, to compare against.
fn reference(runs: usize) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), u64::MAX, Faults::default());
    fill(&store, runs);
    (dir, store)
}

fn same_thread(a: &Store, b: &Store) {
    let t = tid("t");
    let (ca, cb) = (a.card(&t).unwrap().unwrap(), b.card(&t).unwrap().unwrap());
    let strip = |c: &ThreadCard| {
        let mut c = c.clone();
        c.updated_at = String::new();
        c.last_activity_at = None;
        c.latest_run_completed_at = None;
        c.epoch = Epoch::new("e");
        c
    };
    assert!(same_card(&strip(&ca), &strip(&cb)), "{ca:?}\n{cb:?}");
    assert_eq!(a.fold(&t).unwrap(), b.fold(&t).unwrap());
    let (pa, pb) = (page_all(a), page_all(b));
    assert_eq!(pa.len() as u64, ca.applied_seq);
    let strip_cp = |lines: &[LogLine]| -> Vec<(u64, String)> {
        // Checkpoint cards carry the write time; compare their position and kind only.
        events(lines)
            .into_iter()
            .map(|(seq, e)| {
                if e.contains("\"type\":\"checkpoint\"") {
                    (seq, "checkpoint".into())
                } else {
                    (seq, e)
                }
            })
            .collect()
    };
    assert_eq!(strip_cp(&pa), strip_cp(&pb));
    assert_eq!(raw_all(a).len(), raw_all(b).len());
}

#[test]
fn history_moves_into_segments_and_every_read_sees_the_whole_thread() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    fill(&store, 30);
    let segs = segments(dir.path());
    assert!(segs.len() >= 2, "{segs:?}");
    assert!(segs[0].starts_with("goat.1-"), "{segs:?}");
    let hot = hot_first_line(dir.path());
    assert_eq!(hot.event.type_tag(), "checkpoint");
    let hot_len = std::fs::metadata(log_path(dir.path(), "t")).unwrap().len();
    assert!(hot_len < 2 * SMALL, "hot file {hot_len} bytes");
    let (_ref_dir, reference) = reference(30);
    same_thread(&store, &reference);
    // Raw lines across segments and the hot file are the full history, seq 1 first.
    let raw = raw_all(&store);
    let first: LogLine = serde_json::from_str(&raw[0]).unwrap();
    assert_eq!(first.seq, 1);
    assert_eq!(first.event.type_tag(), "thread.created");
    // A reader behind the hot file's first line is reset with a snapshot; replay never decompresses.
    let t = tid("t");
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    let epoch = store.card(&t).unwrap().unwrap().epoch;
    let stale = store
        .read(
            &t,
            Some(&ThreadCursor {
                epoch: epoch.clone(),
                seq: hot.seq - 2,
            }),
        )
        .unwrap();
    assert_eq!(stale.reset, Some(ResetReason::TooFarBehind));
    assert!(stale.snapshot.is_some());
    // A reader exactly at the cut replays from the checkpoint on.
    let at_cut = store
        .read(
            &t,
            Some(&ThreadCursor {
                epoch,
                seq: hot.seq - 1,
            }),
        )
        .unwrap();
    if head - hot.seq < 100 {
        assert_eq!(at_cut.reset, None);
        assert_eq!(at_cut.lines.first().map(|l| l.seq), Some(hot.seq));
    }
    // Restart (index) and rebuild from the folders (no index, no card.json) agree.
    drop(store);
    let store = open_with(dir.path(), SMALL, Faults::default());
    same_thread(&store, &reference);
    drop(store);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert_eq!(report.refolded, vec!["t".to_string()]);
    same_thread(&store, &reference);
    // Appending after compaction keeps working, and so does the next compaction.
    drop(store);
    let store = open_with(dir.path(), SMALL, Faults::default());
    fill(&store, 10);
    fill(&reference, 10);
    same_thread(&store, &reference);
}

#[test]
fn a_cache_older_than_the_cut_continues_from_the_hot_files_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), u64::MAX, Faults::default());
    fill(&store, 2);
    drop(store);
    let old_card = std::fs::read(dir.path().join("threads/t/card.json")).unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    fill(&store, 28);
    assert!(!segments(dir.path()).is_empty());
    drop(store);
    // Rebuild with a card.json from before the compaction: it belongs to this log (same epoch,
    // behind the tail), so the store folds on from the checkpoint the log now starts with.
    std::fs::write(dir.path().join("threads/t/card.json"), old_card).unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert!(report.unindexed.is_empty(), "{:?}", report.unindexed);
    let (_ref_dir, reference) = reference(30);
    same_thread(&store, &reference);
}

#[test]
fn a_crash_between_the_segment_and_the_swap_is_finished_at_the_next_open() {
    for rebuild in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = open_with(
            dir.path(),
            SMALL,
            Faults {
                stop_compaction_before_swap: true,
                ..Default::default()
            },
        );
        fill(&store, 12);
        let segs = segments(dir.path());
        assert_eq!(segs.len(), 1, "{segs:?}");
        // The swap did not happen: the hot file still starts at seq 1.
        assert_eq!(hot_first_line(dir.path()).seq, 1);
        testing::crash(store);
        if rebuild {
            std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        }
        let store = open_with(dir.path(), u64::MAX, Faults::default());
        let (_ref_dir, reference) = reference(12);
        same_thread(&store, &reference);
        let hot = hot_first_line(dir.path());
        assert_eq!(hot.event.type_tag(), "checkpoint", "rebuild={rebuild}");
        assert_eq!(segments(dir.path()), segs);
    }
}

#[test]
fn leftover_partials_are_removed_and_broken_tiling_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    fill(&store, 30);
    drop(store);
    let thread = dir.path().join("threads/t");
    std::fs::write(thread.join("goat.jsonl.partial"), b"junk").unwrap();
    std::fs::write(thread.join("goat.1-3.jsonl.zst.partial"), b"junk").unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    assert!(store.card(&tid("t")).unwrap().is_some());
    assert!(
        segments(dir.path())
            .iter()
            .all(|n| !n.ends_with(".partial"))
    );
    drop(store);
    // A segment renamed to a range that leaves a gap: the thread is corrupt, nothing is deleted.
    let segs = segments(dir.path());
    let first = thread.join(&segs[0]);
    let gap = thread.join(segs[0].replacen("goat.1-", "goat.2-", 1));
    std::fs::rename(&first, &gap).unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert_eq!(report.unindexed.len(), 1, "{:?}", report.unindexed);
    assert!(gap.exists());
    drop(store);
    // The same through the index path (first touch of a clean row).
    std::fs::rename(&gap, &first).unwrap();
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    drop(Store::open(dir.path(), StoreOptions::default()).unwrap());
    std::fs::rename(&first, &gap).unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    let out = store.read(&tid("t"), None);
    assert!(matches!(out, Err(StoreError::CorruptLog { .. })), "{out:?}");
    assert!(gap.exists());
}

#[test]
fn a_thread_under_the_threshold_is_never_compacted() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), 1024 * 1024, Faults::default());
    fill(&store, 30);
    assert!(segments(dir.path()).is_empty());
    assert_eq!(hot_first_line(dir.path()).seq, 1);
}

#[test]
fn paging_back_into_segments_keeps_the_one_mebibyte_page_budget() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), 256 * 1024, Faults::default());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("big", "/w"))
        .unwrap();
    for n in 0..30 {
        store
            .append(
                &t,
                full_run(&format!("r{n}"), &format!("i{n}"), &"y".repeat(60_000)),
            )
            .unwrap();
    }
    assert!(!segments(dir.path()).is_empty());
    let hot = hot_first_line(dir.path());
    // A page that starts at the hot file's first line comes entirely from segments.
    let page = store.read_page(&t, hot.seq, 500).unwrap();
    let bytes: usize = page
        .lines
        .iter()
        .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
        .sum();
    assert!(bytes <= 1024 * 1024, "page of {bytes} bytes");
    assert!(page.has_more);
    let seqs: Vec<u64> = page.lines.iter().map(|l| l.seq).collect();
    let expected: Vec<u64> = (seqs[0]..hot.seq).collect();
    assert_eq!(
        seqs, expected,
        "contiguous and ending right before the hot file"
    );
    // Paging on reaches seq 1 with every line once.
    let all = page_all(&store);
    let seqs: Vec<u64> = all.iter().map(|l| l.seq).collect();
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    assert_eq!(seqs, (1..=head).collect::<Vec<_>>());
}

#[test]
fn a_folder_without_goat_jsonl_never_stops_the_store_from_opening() {
    // Review 23 HIGH: segment recovery ran before tail verification and turned a missing log into
    // an I/O error that failed Store::open.
    // (a) Rebuild with a create that stopped after its folder was made.
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert!(
            testing::create_thread_stopping_after(&store, tid("t"), created("c", "/w"), 2).is_err()
        );
        testing::crash(store);
    }
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (_, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert_eq!(report.unindexed.len(), 1, "{:?}", report.unindexed);
    assert!(
        report.unindexed[0].detail.contains("missing"),
        "{:?}",
        report.unindexed
    );
    // (b) A dirty row (active run) whose log is gone.
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open_with(dir.path(), SMALL, Faults::default());
        let t = tid("t");
        store
            .create_thread(Some(t.clone()), created("run", "/w"))
            .unwrap();
        store
            .append(&t, vec![input("i1", "x"), started("r1", &["i1"])])
            .unwrap();
        testing::crash(store);
    }
    std::fs::remove_file(log_path(dir.path(), "t")).unwrap();
    let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
    assert_eq!(report.corrupt.len(), 1, "{:?}", report.corrupt);
    // (c) First touch of a clean row whose log is gone reports corruption, not an I/O error.
    drop(store);
    let dir = tempfile::tempdir().unwrap();
    {
        let store = open_with(dir.path(), SMALL, Faults::default());
        store
            .create_thread(Some(tid("t")), created("clean", "/w"))
            .unwrap();
    }
    std::fs::remove_file(log_path(dir.path(), "t")).unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    let out = store.read(&tid("t"), None);
    assert!(matches!(out, Err(StoreError::CorruptLog { .. })), "{out:?}");
}

#[test]
fn paging_back_works_when_the_cut_seq_is_a_cached_offset() {
    // Review 24 HIGH: when the cut checkpoint's seq is a multiple of 64, a read that scanned it
    // cached its offset (the hot file's start); a later page before it scanned nothing and skipped
    // the segments.
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), 1, Faults::default());
    // Each run is 7 lines (6 + checkpoint) after thread.created: run 9's checkpoint is seq 64, and
    // with a 1-byte threshold every run's checkpoint is a cut.
    fill(&store, 9);
    let t = tid("t");
    assert_eq!(hot_first_line(dir.path()).seq, 64);
    assert_eq!(store.read_page(&t, 65, 1).unwrap().lines[0].seq, 64);
    let page = store.read_page(&t, 64, 7).unwrap();
    let seqs: Vec<u64> = page.lines.iter().map(|l| l.seq).collect();
    assert_eq!(seqs, (57..64).collect::<Vec<_>>());
    assert!(page.has_more);
    assert_eq!(page_all(&store).len(), 64);
}

#[test]
fn deletes_wait_for_compactions_of_different_threads() {
    // Review 24 MAJOR: one store-wide Condvar waited on by different slot mutexes panics on macOS.
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open_with(dir.path(), 1, Faults::default()));
    for name in ["x", "y"] {
        let t = tid(name);
        store
            .create_thread(Some(t.clone()), created(name, "/w"))
            .unwrap();
        let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
        let appender = {
            let (store, t) = (store.clone(), t.clone());
            std::thread::spawn(move || store.append(&t, full_run("r1", "i1", "go")).map(|_| ()))
        };
        reached.wait();
        testing::pause_compactions(&store, None);
        let deleter = {
            let (store, t) = (store.clone(), t.clone());
            std::thread::spawn(move || store.delete_thread(&t))
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !deleter.is_finished(),
            "the delete waits for the compaction"
        );
        release.wait();
        appender.join().unwrap().unwrap();
        deleter.join().unwrap().unwrap();
        assert!(!dir.path().join("threads").join(name).exists());
    }
}

#[test]
fn a_damaged_segment_reads_as_corrupt_not_as_an_io_error() {
    // Review 25: a checksum mismatch or broken frame is CorruptLog, so callers do not retry it.
    // Review 26: so is a segment cut short (a frame that ends early) or emptied.
    type Damage = fn(&mut Vec<u8>);
    let damages: [(&str, Damage); 3] = [
        ("flipped byte", |b| {
            let middle = b.len() / 2;
            b[middle] ^= 0xff;
        }),
        ("cut in half", |b| b.truncate(b.len() / 2)),
        ("emptied", |b| b.clear()),
    ];
    for (what, damage) in damages {
        let dir = tempfile::tempdir().unwrap();
        let store = open_with(dir.path(), SMALL, Faults::default());
        fill(&store, 30);
        let segs = segments(dir.path());
        let path = dir.path().join("threads/t").join(&segs[0]);
        let mut bytes = std::fs::read(&path).unwrap();
        damage(&mut bytes);
        std::fs::write(&path, bytes).unwrap();
        let t = tid("t");
        let raw = store.read_raw(&t, 0, 5);
        assert!(
            matches!(raw, Err(StoreError::CorruptLog { .. })),
            "{what}: {raw:?}"
        );
        let mut before = store.card(&t).unwrap().unwrap().applied_seq + 1;
        let out = loop {
            match store.read_page(&t, before, 50) {
                Ok(page) if page.has_more => before = page.lines[0].seq,
                other => break other,
            }
        };
        assert!(
            matches!(out, Err(StoreError::CorruptLog { .. })),
            "{what}: {out:?}"
        );
    }
}

/// Number of zstd frames the segment's index lists (0: no index).
fn indexed_frames(path: &Path) -> u32 {
    let bytes = std::fs::read(path).unwrap();
    let tail = &bytes[bytes.len() - 8..];
    if &tail[4..] != b"G2SX" {
        return 0;
    }
    u32::from_le_bytes(tail[..4].try_into().unwrap())
}

/// E2's finding 2: segments are written as several frames with an index, and paging and raw reads
/// that start inside a segment decode from the frame they need; every read still sees the same
/// thread as an uncompacted log, whatever the frame size.
#[test]
fn multi_frame_segments_read_like_the_uncompacted_log() {
    for frame in [1usize, 700, 5_000, 1 << 20] {
        let dir = tempfile::tempdir().unwrap();
        let store = open_with(
            dir.path(),
            SMALL,
            Faults {
                segment_frame_bytes: frame,
                ..Default::default()
            },
        );
        fill(&store, 40);
        let segs = segments(dir.path());
        assert!(!segs.is_empty(), "frame {frame}");
        let frames = indexed_frames(&dir.path().join("threads/t").join(&segs[0]));
        if frame < 5_000 {
            assert!(frames > 2, "frame {frame}: {frames} frames");
        }
        assert!(frames >= 1, "frame {frame}: no index");
        let (_r, reference) = reference(40);
        same_thread(&store, &reference);
        // Raw reads from every offset agree with the reference.
        let (a, b) = (raw_all(&store), raw_all(&reference));
        for after in [0u64, 1, 3, 17, 30, (a.len() / 2) as u64] {
            let x = store.read_raw(&tid("t"), after, 9).unwrap();
            let y = reference.read_raw(&tid("t"), after, 9).unwrap();
            let seqs = |v: &[String]| -> Vec<u64> {
                v.iter()
                    .map(|l| {
                        serde_json::from_str::<serde_json::Value>(l).unwrap()["seq"]
                            .as_u64()
                            .unwrap()
                    })
                    .collect()
            };
            assert_eq!(seqs(&x), seqs(&y), "frame {frame}, after {after}");
        }
        assert_eq!(a.len(), b.len());
        // A restart reads the same segments.
        drop(store);
        let store = open_with(dir.path(), SMALL, Faults::default());
        same_thread(&store, &reference);
    }
}

/// A page that needs lines from several frames of one segment still keeps the 1 MiB budget and
/// returns the newest lines that fit, contiguous up to the hot file.
#[test]
fn a_page_across_frames_keeps_the_budget_and_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(
        dir.path(),
        256 * 1024,
        Faults {
            segment_frame_bytes: 100_000,
            ..Default::default()
        },
    );
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("big", "/w"))
        .unwrap();
    for n in 0..30 {
        store
            .append(
                &t,
                full_run(&format!("r{n}"), &format!("i{n}"), &"y".repeat(60_000)),
            )
            .unwrap();
    }
    let segs = segments(dir.path());
    assert!(indexed_frames(&dir.path().join("threads/t").join(&segs[0])) > 1);
    let hot = hot_first_line(dir.path());
    let page = store.read_page(&t, hot.seq, 500).unwrap();
    let bytes: usize = page
        .lines
        .iter()
        .map(|l| serde_json::to_vec(l).unwrap().len() + 1)
        .sum();
    assert!(bytes <= 1024 * 1024, "page of {bytes} bytes");
    assert!(page.lines.len() > 10, "{} lines", page.lines.len());
    let seqs: Vec<u64> = page.lines.iter().map(|l| l.seq).collect();
    assert_eq!(seqs, (seqs[0]..hot.seq).collect::<Vec<_>>());
    let all = page_all(&store);
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    assert_eq!(
        all.iter().map(|l| l.seq).collect::<Vec<_>>(),
        (1..=head).collect::<Vec<_>>()
    );
}

/// Timing (run by hand: cargo test --release -p goat2-thread-store --test compaction -- --ignored
/// --nocapture): paging a compacted thread from the head to seq 1 at limit 50, with one zstd frame
/// per segment (the old layout) and with the default frames.
#[test]
#[ignore]
fn paging_cost_with_and_without_frames() {
    for (name, frame) in [("one frame", usize::MAX), ("indexed frames", 0)] {
        let dir = tempfile::tempdir().unwrap();
        let store = open_with(
            dir.path(),
            8 * 1024 * 1024,
            Faults {
                segment_frame_bytes: frame,
                ..Default::default()
            },
        );
        let t = tid("t");
        store
            .create_thread(Some(t.clone()), created("big", "/w"))
            .unwrap();
        for n in 0..1_200 {
            let text: String = (0..4_000)
                .map(|i| char::from(b'a' + ((i * 7 + n) % 26) as u8))
                .collect();
            store
                .append(&t, full_run(&format!("r{n}"), &format!("i{n}"), &text))
                .unwrap();
        }
        assert!(!segments(dir.path()).is_empty());
        let head = store.card(&t).unwrap().unwrap().applied_seq;
        let mut times = Vec::new();
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let mut before = head + 1;
            let mut pages = 0;
            loop {
                let page = store.read_page(&t, before, 50).unwrap();
                pages += 1;
                before = page.lines[0].seq;
                if !page.has_more {
                    break;
                }
            }
            times.push((start.elapsed().as_millis(), pages));
        }
        times.sort();
        eprintln!(
            "{name}: segments {:?}, median {} ms for {} pages",
            segments(dir.path()),
            times[1].0,
            times[1].1
        );
    }
}

/// Review cc-02 P1: even an index whose checksum was made to match a wrong entry (a frame said to
/// start one line later than it does) never makes a read hand out the wrong line: raw reads check
/// the seq they start at and pages check every seq, so each read is either right or CorruptLog.
#[test]
fn a_wrong_frame_entry_never_returns_a_wrong_line() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(
        dir.path(),
        SMALL,
        Faults {
            segment_frame_bytes: 700,
            ..Default::default()
        },
    );
    fill(&store, 40);
    let (_r, reference) = reference(40);
    drop(store);
    let seg = dir.path().join("threads/t").join(&segments(dir.path())[0]);
    let mut bytes = std::fs::read(&seg).unwrap();
    let n = bytes.len();
    let count = u32::from_le_bytes(bytes[n - 8..n - 4].try_into().unwrap()) as usize;
    assert!(count > 3);
    let entries = n - 16 - count * 16;
    // Frame 2 claims to start one line later; the checksum is recomputed to match.
    let at = entries + 2 * 16;
    let line = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    bytes[at..at + 8].copy_from_slice(&(line + 1).to_le_bytes());
    let sum = bytes[entries..entries + count * 16]
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    bytes[entries + count * 16..entries + count * 16 + 8].copy_from_slice(&sum.to_le_bytes());
    std::fs::write(&seg, &bytes).unwrap();
    let store = open_with(dir.path(), SMALL, Faults::default());
    let t = tid("t");
    let mut refused = 0;
    for after in 0..(line + 6) {
        let seqs = |v: Vec<String>| -> Vec<u64> {
            v.iter()
                .map(|l| {
                    serde_json::from_str::<serde_json::Value>(l).unwrap()["seq"]
                        .as_u64()
                        .unwrap()
                })
                .collect()
        };
        let expected = seqs(reference.read_raw(&t, after, 3).unwrap());
        match store.read_raw(&t, after, 3) {
            Ok(got) => assert_eq!(seqs(got), expected, "after {after}"),
            Err(StoreError::CorruptLog { .. }) => refused += 1,
            Err(e) => panic!("after {after}: {e:?}"),
        }
    }
    assert!(refused > 0, "the wrong entry was never used");
}
