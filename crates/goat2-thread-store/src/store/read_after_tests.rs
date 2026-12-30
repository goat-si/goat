//! [Store::read_after] and [Store::read_after_bounded_sized]: one pass over the log, with the
//! lines, the limits and the errors of paging back through it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use super::read_after::AFTER_SNAPSHOT;
use super::*;
use crate::segment::OPENS;
use crate::test_common::{append_raw, created, full_run, log_path, notified, tid};

/// Small enough that a few hundred runs seal several segments of more than one page each.
const COMPACT_BYTES: u64 = 256 * 1024;

fn open(dir: &Path, compact_bytes: u64) -> Store {
    Store::open(
        dir,
        StoreOptions {
            fsync: false,
            compact_bytes,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

fn add_runs(store: &Store, from: usize, to: usize) {
    for n in from..to {
        store
            .append(
                &tid("t"),
                full_run(&format!("r{n}"), &format!("i{n}"), "hi"),
            )
            .unwrap();
    }
}

/// Lines of a newer build, which this one skips.
fn skip_lines(dir: &Path, from: u64, count: u64) {
    let mut raw = String::new();
    for seq in from..from + count {
        raw.push_str(&format!(
            "{{\"v\":1,\"seq\":{seq},\"at\":\"2026-12-22T00:00:00Z\",\"type\":\"future.event\",\"n\":{seq}}}\n"
        ));
    }
    append_raw(dir, "t", raw.as_bytes());
}

/// Thread `t`: several sealed segments and a hot file, with more than a page of skipped lines
/// inside a segment and a few in the hot file.
fn compacted(dir: &Path) -> Store {
    let store = open(dir, COMPACT_BYTES);
    store
        .create_thread(Some(tid("t")), created("long", "/w"))
        .unwrap();
    add_runs(&store, 0, 300);
    let head = head(&store);
    drop(store);
    skip_lines(dir, head + 1, 600);
    let store = open(dir, COMPACT_BYTES);
    add_runs(&store, 300, 700);
    let head = self::head(&store);
    drop(store);
    skip_lines(dir, head + 1, 3);
    let store = open(dir, COMPACT_BYTES);
    store.append(&tid("t"), vec![notified("last")]).unwrap();
    let sealed = sealed(&store);
    assert!(sealed.len() >= 3, "{sealed:?}");
    assert!(
        sealed
            .iter()
            .any(|s| s.last - s.first > 2 * u64::from(PAGE_MAX)),
        "{sealed:?}"
    );
    store
}

fn head(store: &Store) -> u64 {
    store.card(&tid("t")).unwrap().unwrap().applied_seq
}

fn sealed(store: &Store) -> Vec<segment::Segment> {
    segment::list(&store.slot(&tid("t")).unwrap().lock().unwrap().dir, false).unwrap()
}

/// The lines after `after` with their sizes, by paging back from the head.
fn paged(store: &Store, after: u64) -> Result<Vec<(LogLine, usize)>> {
    let mut pages = Vec::new();
    let mut before = head(store) + 1;
    while before > after + 1 {
        let page = store.read_page_sized(&tid("t"), before, PAGE_MAX)?;
        let first = page.first_seq.unwrap();
        pages.push(
            page.lines
                .into_iter()
                .zip(page.line_bytes)
                .filter(|(line, _)| line.seq > after)
                .collect::<Vec<_>>(),
        );
        if !page.has_more {
            break;
        }
        before = first;
    }
    Ok(pages.into_iter().rev().flatten().collect())
}

fn opens<R>(read: impl FnOnce() -> R) -> (usize, R) {
    let before = OPENS.get();
    let out = read();
    (OPENS.get() - before, out)
}

fn only_lines(sized: Vec<(LogLine, usize)>) -> Vec<LogLine> {
    sized.into_iter().map(|(line, _)| line).collect()
}

#[test]
fn a_whole_read_opens_each_segment_once_and_equals_the_paged_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let segments = sealed(&store).len();
    let (paged_opens, by_page) = opens(|| paged(&store, 0).unwrap());
    let (whole_opens, whole) = opens(|| store.read_after(&tid("t"), 0).unwrap());
    println!(
        "{} lines in {segments} segments: {paged_opens} segment opens by page, {whole_opens} in one read",
        whole.len()
    );
    assert_eq!(whole, only_lines(by_page));
    assert!(
        (whole.len() as u64) < head(&store),
        "skipped lines are left out"
    );
    assert_eq!(whole_opens, segments);
}

#[test]
fn a_read_from_any_cursor_equals_the_paged_read_and_opens_only_the_segments_it_needs() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let segments = sealed(&store);
    let head = head(&store);
    let mut cursors = vec![1, 2, head - 1, head, head + 1, head - 5, u64::MAX];
    for seg in &segments {
        cursors.extend([seg.first, seg.last - 1, seg.last, seg.last + 1]);
        cursors.push(seg.first + (seg.last - seg.first) / 2);
    }
    for after in cursors {
        let expected = if after >= head {
            Vec::new()
        } else {
            only_lines(paged(&store, after).unwrap())
        };
        let (opened, lines) = opens(|| store.read_after(&tid("t"), after).unwrap());
        assert_eq!(lines, expected, "after {after}");
        assert_eq!(
            opened,
            segments.iter().filter(|s| s.last > after).count(),
            "after {after}"
        );
    }
}

/// The answer of the paged read: its lines, or None past a limit.
fn within(
    lines: Vec<(LogLine, usize)>,
    max_events: usize,
    max_bytes: usize,
) -> Option<Vec<(LogLine, usize)>> {
    let bytes: usize = lines.iter().map(|(_, size)| size).sum();
    (lines.len() <= max_events && bytes <= max_bytes).then_some(lines)
}

#[test]
fn a_bounded_read_equals_the_paged_read_within_the_same_limits() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let (segments, head) = (sealed(&store), head(&store));
    for after in [
        0,
        segments[0].last,
        segments[1].last - 7,
        head - 700,
        head - 9,
    ] {
        let lines = paged(&store, after).unwrap();
        let bytes: usize = lines.iter().map(|(_, size)| size).sum();
        for (events, bytes) in [
            (usize::MAX, usize::MAX),
            (lines.len(), bytes),
            (lines.len() - 1, bytes),
            (lines.len(), bytes - 1),
            (0, usize::MAX),
        ] {
            let read = store
                .read_after_bounded_sized(&tid("t"), after, events, bytes)
                .unwrap();
            assert!(
                read == within(lines.clone(), events, bytes),
                "after {after}, {events} events, {bytes} bytes"
            );
        }
        let (opened, _) =
            opens(|| store.read_after_bounded_sized(&tid("t"), after, usize::MAX, usize::MAX));
        assert_eq!(opened, segments.iter().filter(|s| s.last > after).count());
    }
    let (opened, read) = opens(|| store.read_after_bounded_sized(&tid("t"), 0, 128, 1 << 20));
    assert!(read.unwrap().is_none());
    assert!(opened <= 1, "a small limit ends the read early");
}

/// A damaged line older than the limits reach does not turn "too far behind" into an error.
#[test]
fn a_bounded_read_past_its_limit_does_not_report_older_damage() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let seg = sealed(&store).pop().unwrap();
    let mut lines = raw_lines(&seg);
    lines[3] = b"{damaged".to_vec();
    reseal(&seg, &lines);
    let read = |events| store.read_after_bounded_sized(&tid("t"), 0, events, usize::MAX);
    assert!(read(600).unwrap().is_none());
    assert!(matches!(
        read(usize::MAX),
        Err(StoreError::CorruptLog { .. })
    ));
    // Newer damage, which paging meets first: more lines than the limit before it in the segment
    // answer "exceeded" here, and an error by page. An unbounded read reports it either way.
    let at = lines.len() - 3;
    lines[at] = b"{damaged".to_vec();
    reseal(&seg, &lines);
    let hot = head(&store) - seg.last;
    let limit = usize::try_from(hot).unwrap() + 100;
    assert!(read(limit).unwrap().is_none());
    assert!(paged(&store, seg.first).is_err());
    assert!(read(usize::MAX).is_err());
}

#[test]
fn a_missing_or_deleted_thread_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let missing = |id: &str| {
        matches!(
            store.read_after(&tid(id), 0),
            Err(StoreError::ThreadMissing(_))
        )
    };
    assert!(missing("none"));
    store.delete_thread(&tid("t")).unwrap();
    assert!(missing("t"));
}

/// Seals `lines` as the segment `seg` (a damaged history).
fn reseal(seg: &segment::Segment, lines: &[Vec<u8>]) {
    let mut raw = Vec::new();
    for line in lines {
        raw.extend_from_slice(line);
        raw.push(b'\n');
    }
    std::fs::write(&seg.path, zstd::encode_all(raw.as_slice(), 3).unwrap()).unwrap();
}

fn raw_lines(seg: &segment::Segment) -> Vec<Vec<u8>> {
    let raw = zstd::decode_all(File::open(&seg.path).unwrap()).unwrap();
    raw.split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// What is broken, and how to break it.
type Damage = (&'static str, Box<dyn Fn()>);

#[test]
fn a_damaged_segment_fails_with_the_error_of_the_paged_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let segments = sealed(&store);
    let seg = &segments[1];
    let good = raw_lines(seg);
    let sealed_bytes = std::fs::read(&seg.path).unwrap();
    let middle = good.len() / 2;
    let mut damages: Vec<Damage> = Vec::new();
    let (bad, at) = (good.clone(), seg.clone());
    damages.push((
        "two lines that are not JSON",
        Box::new(move || {
            let mut lines = bad.clone();
            lines[3] = b"{older".to_vec();
            lines[middle] = b"{newer".to_vec();
            reseal(&at, &lines);
        }),
    ));
    let (bad, at) = (good.clone(), seg.clone());
    damages.push((
        "a line with another seq",
        Box::new(move || {
            let mut lines = bad.clone();
            lines[middle] = lines[middle + 1].clone();
            reseal(&at, &lines);
        }),
    ));
    let (bad, at) = (good.clone(), seg.clone());
    damages.push((
        "a line too few",
        Box::new(move || reseal(&at, &bad[..bad.len() - 1])),
    ));
    let (bad, at) = (good.clone(), seg.clone());
    damages.push((
        "a line too many",
        Box::new(move || {
            let mut lines = bad.clone();
            lines.push(lines[0].clone());
            reseal(&at, &lines);
        }),
    ));
    let (bytes, at) = (sealed_bytes.clone(), seg.clone());
    damages.push((
        "a frame cut short",
        Box::new(move || std::fs::write(&at.path, &bytes[..bytes.len() / 2]).unwrap()),
    ));
    for (name, damage) in damages {
        damage();
        let expected = paged(&store, 0).unwrap_err().to_string();
        let err = store.read_after(&tid("t"), 0).unwrap_err();
        assert!(
            matches!(err, StoreError::CorruptLog { .. }),
            "{name}: {err}"
        );
        assert_eq!(err.to_string(), expected, "{name}");
        // Newer history does not touch the damaged segment.
        assert!(store.read_after(&tid("t"), seg.last).is_ok(), "{name}");
        std::fs::write(&seg.path, &sealed_bytes).unwrap();
        assert!(store.read_after(&tid("t"), 0).is_ok(), "{name}: repaired");
    }
    std::fs::remove_file(&seg.path).unwrap();
    assert!(store.read_after(&tid("t"), 0).is_err(), "a segment is gone");
}

#[test]
fn a_log_cut_outside_the_store_is_refused_and_quarantined() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let path = log_path(dir.path(), "t");
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_len(200).unwrap();
    let err = store.read_after(&tid("t"), 0).unwrap_err();
    assert!(matches!(err, StoreError::CorruptLog { .. }), "{err}");
    assert!(store.append(&tid("t"), vec![notified("lost")]).is_err());
}

/// Runs `write` on its own thread once the next read on this one took its snapshot. The read goes on
/// when `write` is done. On Windows a file that is open cannot be replaced, so the swap or the delete
/// in `write` waits for the read: there the read goes on while `write` still runs. Join after the read.
fn write_after_snapshot(write: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    let (go, start) = channel();
    let (began, running) = channel();
    let (finished, done) = channel();
    let writer = std::thread::spawn(move || {
        start.recv().unwrap();
        began.send(()).unwrap();
        write();
        // On Windows nobody listens any more.
        let _ = finished.send(());
    });
    AFTER_SNAPSHOT.set(Some(Box::new(move || {
        go.send(()).unwrap();
        running.recv().unwrap();
        if cfg!(windows) {
            let waiting = done.recv_timeout(Duration::from_millis(200));
            assert_eq!(waiting, Err(RecvTimeoutError::Timeout));
        } else {
            done.recv().unwrap();
        }
    })));
    writer
}

/// Lines appended and sealed after the read took its snapshot change nothing in it.
#[test]
fn a_read_keeps_its_snapshot_across_appends_and_a_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(compacted(dir.path()));
    let expected = only_lines(paged(&store, 0).unwrap());
    let segments = sealed(&store).len();
    let writer = store.clone();
    let writer = write_after_snapshot(move || {
        add_runs(&writer, 1000, 1400);
        assert!(sealed(&writer).len() > segments, "a compaction ran");
    });
    let (opened, lines) = opens(|| store.read_after(&tid("t"), 0).unwrap());
    assert!(AFTER_SNAPSHOT.take().is_none(), "the hook ran");
    assert_eq!(lines, expected);
    assert_eq!(opened, segments);
    writer.join().unwrap();
    let later = store.read_after(&tid("t"), 0).unwrap();
    assert_eq!(later, only_lines(paged(&store, 0).unwrap()));
    assert!(later.len() > lines.len());
}

/// A thread deleted and made again while it is read: the answer is the first thread's lines or an
/// error, never lines of both. On Windows the delete waits for the read, which gets every line.
#[test]
fn a_read_never_mixes_two_threads_of_one_id() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(compacted(dir.path()));
    let first = only_lines(paged(&store, 0).unwrap());
    let writer = store.clone();
    let writer = write_after_snapshot(move || {
        writer.delete_thread(&tid("t")).unwrap();
        writer
            .create_thread(Some(tid("t")), created("second", "/w"))
            .unwrap();
    });
    let read = store.read_after(&tid("t"), 0);
    assert!(AFTER_SNAPSHOT.take().is_none(), "the hook ran");
    if cfg!(windows) {
        assert_eq!(read.unwrap(), first);
    } else {
        assert!(read.is_err());
    }
    writer.join().unwrap();
    assert_eq!(store.read_after(&tid("t"), 0).unwrap().len(), 1);
}

/// Whole reads beside a writer whose appends seal segments: each is a complete prefix.
#[test]
fn whole_reads_beside_appends_and_compactions_are_complete() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), 32 * 1024);
    store
        .create_thread(Some(tid("t")), created("busy", "/w"))
        .unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            add_runs(&store, 0, 300);
            done.store(true, Ordering::SeqCst);
        });
        loop {
            let last = done.load(Ordering::SeqCst);
            let before = head(&store);
            let lines = store.read_after(&tid("t"), 0).unwrap();
            assert!(lines.len() as u64 >= before);
            assert!(lines.iter().zip(1..).all(|(line, seq)| line.seq == seq));
            if last {
                break;
            }
        }
    });
    assert!(sealed(&store).len() > 3);
}

/// Regression (P0 #3): paging backwards through multi-page compacted `.jsonl.zst` segments must
/// decompress each segment once (single-snapshot backward reader), not O(P^2) times.
#[test]
fn paging_backwards_through_compacted_segments_decompresses_each_segment_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = compacted(dir.path());
    let segments = sealed(&store);
    assert!(segments.len() >= 3);
    let (paged_opens, by_page) = opens(|| paged(&store, 0).unwrap());
    let whole = store.read_after(&tid("t"), 0).unwrap();
    assert_eq!(only_lines(by_page), whole);
    assert_eq!(
        paged_opens,
        segments.len(),
        "paging through {} segments opened zstd {paged_opens} times instead of once per segment",
        segments.len()
    );
    // Repeated forward `read_raw` paging across the same segments also hits the cached snapshots.
    let (raw_opens, raw_first_page) = opens(|| store.read_raw(&tid("t"), 0, 200).unwrap());
    let (raw_opens_2, raw_second_page) = opens(|| store.read_raw(&tid("t"), 200, 200).unwrap());
    assert_eq!(raw_opens, 0);
    assert_eq!(raw_opens_2, 0);
    assert_eq!(raw_first_page.len(), 200);
    assert_eq!(raw_second_page.len(), 200);
    // Rewriting a segment in place invalidates the cached snapshot immediately.
    let seg = &segments[1];
    let saved = std::fs::read(&seg.path).unwrap();
    let mut tampered = raw_lines(seg);
    let mid = tampered.len() / 2;
    tampered[mid] = b"{corrupt".to_vec();
    reseal(seg, &tampered);
    assert!(matches!(
        paged(&store, 0),
        Err(StoreError::CorruptLog { .. })
    ));
    std::fs::write(&seg.path, &saved).unwrap();
    assert_eq!(only_lines(paged(&store, 0).unwrap()), whole);
    // Equal-length in-place rewrite also invalidates the cached snapshot (head/tail checksum + id).
    let mut same_len = saved.clone();
    let last = same_len.len() - 1;
    same_len[last] ^= 0xff;
    std::fs::write(&seg.path, &same_len).unwrap();
    assert!(paged(&store, 0).is_err());
    std::fs::write(&seg.path, &saved).unwrap();
    assert_eq!(only_lines(paged(&store, 0).unwrap()), whole);
}
