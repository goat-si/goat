//! Cold storage of idle threads (`Store::compact_cold_thread`): the history before the last
//! checkpoint is sealed into a zstd segment and the tool output blobs the log names are packed into
//! one indexed zstd file. Every read must return exactly what it returned before, across restarts,
//! crashes between steps and new appends.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{ColdPolicy, Faults, Store, StoreError, StoreOptions, testing};
use serde_json::json;

const PACK: &str = ".pack-v1.gpk";

fn open_with(dir: &Path, faults: Faults) -> Store {
    Store::open(
        dir,
        StoreOptions {
            faults,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

/// Cold right away, and any log with lines worth sealing.
fn now_policy() -> ColdPolicy {
    ColdPolicy {
        min_idle: Duration::ZERO,
        archived_min_idle: Duration::ZERO,
        seal_min_log_bytes: 1024,
    }
}

/// Text shaped like real tool output: build lines, paths, counts and timings that repeat with
/// variation, about `size` bytes.
fn tool_output(n: usize, size: usize) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    while out.len() < size {
        let k = n * 31 + i;
        match i % 4 {
            0 => out.push_str(&format!(
                "   Compiling goat2-crate-{} v0.0.{} (/Users/dev/goat2/crates/goat2-crate-{})\n",
                k % 17,
                k % 9,
                k % 17
            )),
            1 => out.push_str(&format!(
                "test store::tests::case_{}_{} ... ok ({}.{:03}s)\n",
                k % 211,
                n,
                k % 7,
                (k * 37) % 1000
            )),
            2 => out.push_str(&format!(
                "src/module_{}/file_{}.rs:{}:{}: warning: unused variable \u{2018}value_{}\u{2019}\n",
                k % 13,
                k % 29,
                k % 400,
                k % 80,
                k % 50
            )),
            _ => out.push_str(&format!(
                "{} files changed, {} insertions(+), {} deletions(-) [{:08x}]\n",
                k % 12,
                (k * 3) % 300,
                (k * 5) % 200,
                k.wrapping_mul(2654435761)
            )),
        }
        i += 1;
    }
    out
}

/// `runs` runs on thread t, each with `tools` command outputs of about `size` bytes.
fn fill(store: &Store, runs: usize, tools: usize, size: usize) {
    let t = tid("t");
    if store.card(&t).unwrap().is_none() {
        store
            .create_thread(Some(t.clone()), created("cold", "/w"))
            .unwrap();
    }
    let start = store.fold(&t).unwrap().unwrap().counters.runs as usize;
    for n in start..start + runs {
        let (run, input_id) = (format!("r{n}"), format!("i{n}"));
        let mut events = vec![
            input(&input_id, &format!("question {n}")),
            started(&run, &[&input_id]),
            accepted(&run),
            delivered(
                &input_id,
                &run,
                DeliveredAs::Turn,
                DeliveryOutcome::Accepted,
            ),
        ];
        for k in 0..tools {
            events.push(item(
                &run,
                &format!("{run}-c{k}"),
                json!({"type": "command_execution", "input": format!("cargo test {k}"),
                       "output": tool_output(n * 100 + k, size)}),
            ));
        }
        events.push(answer(&run, &format!("{run}-a"), &format!("answer {n}")));
        events.push(finished(&run, RunOutcome::Completed));
        store.append(&t, events).unwrap();
    }
}

/// Every blob ref in the thread's history, read through the store.
fn blob_contents(store: &Store) -> BTreeMap<String, Vec<u8>> {
    let t = tid("t");
    let mut out = BTreeMap::new();
    for line in page_all(store) {
        if let LogEvent::ItemCompleted(item) = &line.event
            && let Some(blob) = &item.blob
        {
            let bytes = store.read_blob(&t, blob).unwrap();
            assert_eq!(
                store.read_blob_bounded(&t, blob, bytes.len()).unwrap(),
                bytes
            );
            out.insert(blob.path.clone(), bytes);
        }
    }
    out
}

fn page_all(store: &Store) -> Vec<LogLine> {
    let t = tid("t");
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    let mut before = head + 1;
    let mut all: Vec<LogLine> = Vec::new();
    loop {
        let page = store.read_page(&t, before, 50).unwrap();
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
        let batch = store.read_raw(&t, out.len() as u64, 64).unwrap();
        if batch.is_empty() {
            return out;
        }
        out.extend(batch);
    }
}

/// What every history read returns, for before/after comparison.
#[derive(Debug, PartialEq)]
struct View {
    pages: Vec<String>,
    raw: Vec<String>,
    blobs: BTreeMap<String, Vec<u8>>,
    fold: Fold,
    head: u64,
}

fn view(store: &Store) -> View {
    let t = tid("t");
    View {
        pages: page_all(store)
            .iter()
            .map(|l| serde_json::to_string(l).unwrap())
            .collect(),
        raw: raw_all(store),
        blobs: blob_contents(store),
        fold: store.fold(&t).unwrap().unwrap(),
        head: store.card(&t).unwrap().unwrap().applied_seq,
    }
}

fn blobs_dir(dir: &Path) -> std::path::PathBuf {
    dir.join("threads/t/blobs")
}

fn loose_txt(dir: &Path) -> usize {
    std::fs::read_dir(blobs_dir(dir))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name().into_string().unwrap();
            name.ends_with(".txt") && !name.starts_with('.')
        })
        .count()
}

fn segments(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("threads/t"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".jsonl.zst")
        })
        .count()
}

#[test]
fn cold_seal_replaces_the_log_with_a_cached_append_writer() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    let t = tid("t");
    fill(&store, 1, 1, 1500);
    let before = view(&store);
    let original = testing::log_identity(&store, &t).unwrap();
    assert_eq!(testing::open_logs(&store), 1);

    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert!(report.log_sealed, "{report:?}");
    assert_ne!(testing::log_identity(&store, &t).unwrap(), original);
    assert_eq!(view(&store), before);
    fill(&store, 1, 0, 0);
    let resumed = view(&store);
    assert!(resumed.head > before.head);
    drop(store);
    assert_eq!(view(&open_with(dir.path(), Faults::default())), resumed);
}

#[cfg(windows)]
#[test]
fn denied_hot_log_swap_keeps_the_original_writable() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    let t = tid("t");
    fill(&store, 1, 0, 0);
    let lower = store.recovery_boundary(&t).unwrap();
    let original = testing::log_identity(&store, &t).unwrap();
    // Simulate an external reader that allows appends but denies replacement.
    let reader = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dir.path().join("threads/t/goat.jsonl"))
        .unwrap();
    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert!(!report.log_sealed && report.skipped.is_some(), "{report:?}");
    assert_eq!(testing::log_identity(&store, &t).unwrap(), original);
    fill(&store, 1, 0, 0);
    drop(reader);
    let resumed = view(&store);
    let retry = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert!(retry.log_sealed, "{retry:?}");
    drop(store);

    let store = open_with(dir.path(), Faults::default());
    assert_eq!(view(&store), resumed);
    let (upper, lines) = store.recovery_scan(&t, &lower).unwrap();
    assert_eq!(upper.seq, resumed.head);
    assert_eq!(lines.len() as u64, upper.seq - lower.seq);
}

#[test]
fn a_cold_thread_reads_byte_identical_after_sealing_and_packing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    fill(&store, 12, 5, 3000);
    let before = view(&store);
    assert_eq!(loose_txt(dir.path()), 60);

    let report = store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    assert_eq!(report.skipped, None, "{report:?}");
    assert!(report.log_sealed, "{report:?}");
    assert_eq!(report.blobs_packed, 60);
    assert_eq!(report.loose_files_removed, 60);
    assert!(
        report.log_bytes_after < report.log_bytes_before,
        "{report:?}"
    );
    assert_eq!(loose_txt(dir.path()), 0);
    assert_eq!(segments(dir.path()), 1);
    assert!(blobs_dir(dir.path()).join(PACK).exists());
    assert_eq!(view(&store), before);

    // A second pass finds nothing to do and changes nothing.
    let again = store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    assert!(!again.log_sealed && again.blobs_packed == 0, "{again:?}");
    assert_eq!(view(&store), before);

    // A restart reads the same thread.
    drop(store);
    let store = open_with(dir.path(), Faults::default());
    assert_eq!(view(&store), before);
}

#[test]
fn a_resumed_cold_thread_appends_and_packs_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    fill(&store, 6, 4, 2000);
    store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    let sealed = view(&store);

    // New runs after the seal: lines and blobs land as before.
    fill(&store, 3, 4, 2000);
    let resumed = view(&store);
    assert_eq!(&resumed.pages[..sealed.pages.len()], &sealed.pages[..]);
    assert_eq!(resumed.blobs.len(), sealed.blobs.len() + 12);
    assert_eq!(loose_txt(dir.path()), 12);

    // The thread goes cold again: the new blobs join the pack, the old ones stay readable.
    let report = store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    assert_eq!(report.blobs_packed, 12, "{report:?}");
    assert_eq!(loose_txt(dir.path()), 0);
    assert_eq!(segments(dir.path()), 2);
    assert_eq!(view(&store), resumed);
    drop(store);
    let store = open_with(dir.path(), Faults::default());
    assert_eq!(view(&store), resumed);
    // And it keeps taking appends after a restart.
    fill(&store, 1, 1, 100);
}

#[test]
fn a_crash_before_the_unlink_loses_nothing_and_the_next_pass_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    fill(&store, 4, 3, 1500);
    let before = view(&store);
    drop(store);

    let store = open_with(
        dir.path(),
        Faults {
            stop_pack_before_unlink: true,
            ..Faults::default()
        },
    );
    store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    // Both copies are there, and the same bytes come back.
    assert_eq!(loose_txt(dir.path()), 12);
    assert!(blobs_dir(dir.path()).join(PACK).exists());
    assert_eq!(view(&store), before);
    drop(store);

    // A torn partial pack from another crash is swept, never read.
    std::fs::write(
        blobs_dir(dir.path()).join(".pack-v1.0badf00d.partial"),
        b"torn",
    )
    .unwrap();
    let store = open_with(dir.path(), Faults::default());
    assert_eq!(view(&store), before);
    let report = store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    assert_eq!(report.blobs_packed, 0, "already packed: {report:?}");
    assert_eq!(report.loose_files_removed, 12);
    assert_eq!(loose_txt(dir.path()), 0);
    assert!(
        !blobs_dir(dir.path())
            .join(".pack-v1.0badf00d.partial")
            .exists()
    );
    assert_eq!(view(&store), before);
}

#[test]
fn an_interrupted_seal_is_finished_by_the_next_open() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    fill(&store, 8, 2, 1000);
    let before = view(&store);
    drop(store);

    let store = open_with(
        dir.path(),
        Faults {
            stop_compaction_before_swap: true,
            ..Faults::default()
        },
    );
    let report = store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    assert!(!report.log_sealed, "{report:?}");
    assert!(report.skipped.is_some(), "{report:?}");
    // The segment is in place but the hot file was not swapped; nothing was packed.
    assert_eq!(segments(dir.path()), 1);
    assert_eq!(loose_txt(dir.path()), 16);
    drop(store);

    let store = open_with(dir.path(), Faults::default());
    assert_eq!(view(&store), before);
    store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    assert_eq!(view(&store), before);
    assert_eq!(loose_txt(dir.path()), 0);
}

#[test]
fn attachments_and_unreferenced_files_stay_loose() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    let t = tid("t");
    fill(&store, 2, 2, 800);
    // An attachment stored through the store, then sent with an input.
    let attachment = store.put_blob(&t, "notes", b"attached text").unwrap();
    let LogEvent::InputAccepted(mut with_file) = input("i-att", "see file") else {
        unreachable!()
    };
    with_file.attachments = vec![ChatAttachment {
        kind: ChatAttachmentType::File,
        id: "att-1".into(),
        name: "notes.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: attachment.size_bytes,
        blob: Some(attachment.clone()),
        duration_ms: None,
        width: None,
        height: None,
    }];
    store
        .append(
            &t,
            vec![
                LogEvent::InputAccepted(with_file),
                started("r-att", &["i-att"]),
                accepted("r-att"),
                delivered(
                    "i-att",
                    "r-att",
                    DeliveredAs::Turn,
                    DeliveryOutcome::Accepted,
                ),
                answer("r-att", "r-att-a", "ok"),
                finished("r-att", RunOutcome::Completed),
            ],
        )
        .unwrap();
    // An upload not sent yet, and a file a person dropped in.
    let pending = store.put_blob(&t, "pending", b"not sent").unwrap();
    std::fs::write(blobs_dir(dir.path()).join("by-hand.txt"), b"mine").unwrap();
    let before = view(&store);

    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert_eq!(report.blobs_packed, 4, "{report:?}");
    assert_eq!(report.loose_files_kept, 3, "{report:?}");
    for kept in [&attachment.path, &pending.path] {
        assert!(dir.path().join("threads/t").join(kept).exists(), "{kept}");
    }
    assert!(blobs_dir(dir.path()).join("by-hand.txt").exists());
    assert_eq!(store.read_blob(&t, &attachment).unwrap(), b"attached text");
    assert_eq!(view(&store), before);
}

#[test]
fn a_thread_with_an_active_run_or_recent_change_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    let t = tid("t");
    fill(&store, 3, 2, 800);
    // Changed just now: not cold under the default week.
    let report = store
        .compact_cold_thread(&t, &ColdPolicy::default())
        .unwrap();
    assert_eq!(
        report.skipped.as_deref(),
        Some("the thread changed recently")
    );
    assert!(store.cold_candidates(&ColdPolicy::default()).is_empty());
    assert_eq!(store.cold_candidates(&now_policy()), vec![t.clone()]);
    // A run in flight.
    store
        .append(
            &t,
            vec![input("i-live", "go"), started("r-live", &["i-live"])],
        )
        .unwrap();
    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert_eq!(report.skipped.as_deref(), Some("a run is active"));
    assert_eq!(loose_txt(dir.path()), 6);
    assert_eq!(segments(dir.path()), 0);
    assert!(store.cold_candidates(&now_policy()).is_empty());
}

/// The seal runs without the thread's lock. A run that starts meanwhile makes the thread active:
/// the seal may finish (compaction is safe under appends) but nothing is packed.
#[test]
fn a_run_started_during_the_seal_stops_the_pack() {
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open_with(dir.path(), Faults::default()));
    let t = tid("t");
    fill(&store, 6, 2, 1000);
    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    goat2_thread_store::testing::pause_compactions(
        &store,
        Some((reached.clone(), release.clone())),
    );
    let cold = {
        let store = store.clone();
        let t = t.clone();
        std::thread::spawn(move || store.compact_cold_thread(&t, &now_policy()))
    };
    reached.wait();
    goat2_thread_store::testing::pause_compactions(&store, None);
    store
        .append(
            &t,
            vec![input("i-live", "go"), started("r-live", &["i-live"])],
        )
        .unwrap();
    release.wait();
    let report = cold.join().unwrap().unwrap();
    assert_eq!(
        report.skipped.as_deref(),
        Some("the thread changed while its history was sealed"),
        "{report:?}"
    );
    assert_eq!(report.loose_files_removed, 0);
    assert_eq!(loose_txt(dir.path()), 12);
    assert!(!blobs_dir(dir.path()).join(PACK).exists());
    // The thread reads whole and keeps running.
    let after = view(&store);
    assert_eq!(after.blobs.len(), 12);
    store
        .append(&t, vec![finished("r-live", RunOutcome::Completed)])
        .unwrap();
}

/// A held read of the folder (soft-delete snapshots) waits for a running seal to finish, and
/// needs no writable log.
#[test]
fn a_held_read_waits_for_the_seal_and_sees_one_layout() {
    use std::sync::{Arc, Barrier, mpsc};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open_with(dir.path(), Faults::default()));
    let t = tid("t");
    fill(&store, 6, 2, 1000);
    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    goat2_thread_store::testing::pause_compactions(
        &store,
        Some((reached.clone(), release.clone())),
    );
    let cold = {
        let (store, t) = (store.clone(), t.clone());
        std::thread::spawn(move || store.compact_cold_thread(&t, &now_policy()))
    };
    reached.wait();
    goat2_thread_store::testing::pause_compactions(&store, None);
    let (signal, events) = mpsc::channel();
    let reader = {
        let (store, t) = (store.clone(), t.clone());
        std::thread::spawn(move || {
            signal.send(()).unwrap();
            store
                .with_thread_held(&t, |dir| {
                    signal.send(()).unwrap();
                    (
                        segments(dir.parent().unwrap().parent().unwrap()),
                        loose_txt(dir.parent().unwrap().parent().unwrap()),
                    )
                })
                .unwrap()
        })
    };
    // Start the observation window only once the reader is about to request the lock.
    events
        .recv_timeout(Duration::from_secs(10))
        .expect("reader started");
    let entered = events.recv_timeout(Duration::from_millis(100));
    release.wait();
    cold.join().unwrap().unwrap();
    // Sealed and packed before the read, or neither: here the seal finished first.
    let (segs, _) = reader.join().unwrap();
    assert_eq!(
        entered,
        Err(mpsc::RecvTimeoutError::Timeout),
        "the held read waits for the seal"
    );
    events.try_recv().expect("reader entered after the seal");
    assert_eq!(segs, 1);
    assert!(matches!(
        store.with_thread_held(&tid("absent"), |_| ()),
        Err(StoreError::ThreadMissing(_))
    ));
}

#[test]
fn a_damaged_pack_fails_closed_and_is_never_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    let t = tid("t");
    fill(&store, 2, 2, 800);
    let before = view(&store);
    store.compact_cold_thread(&t, &now_policy()).unwrap();
    let pack = blobs_dir(dir.path()).join(PACK);
    let mut bytes = std::fs::read(&pack).unwrap();
    bytes[20] ^= 0xff;
    std::fs::write(&pack, &bytes).unwrap();
    let (path, _) = before.blobs.iter().next().unwrap();
    let blob = BlobRef {
        path: path.clone(),
        size_bytes: before.blobs[path].len() as u64,
    };
    assert!(matches!(
        store.read_blob(&t, &blob),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData
    ));
    // New blobs after the damage are not packed into (or over) it.
    fill(&store, 1, 2, 800);
    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert!(
        report
            .skipped
            .as_deref()
            .is_some_and(|s| s.contains("cannot be read")),
        "{report:?}"
    );
    assert_eq!(loose_txt(dir.path()), 2);
    assert_eq!(std::fs::read(&pack).unwrap(), bytes);
}

/// Size of a file on disk (allocated blocks) where the platform says, else its length.
fn on_disk(path: &Path) -> u64 {
    let meta = std::fs::metadata(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.blocks() * 512
    }
    #[cfg(not(unix))]
    meta.len()
}

fn folder_on_disk(dir: &Path) -> (u64, usize) {
    let mut bytes = 0;
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let (b, f) = folder_on_disk(&path);
            bytes += b;
            files += f;
        } else {
            bytes += on_disk(&path);
            files += 1;
        }
    }
    (bytes, files)
}

/// A realistic thread (median-sized tool outputs, 3.3 KiB) shrinks several times on disk and its
/// file count collapses.
#[test]
fn a_realistic_cold_thread_shrinks_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    fill(&store, 40, 6, 3300);
    let thread = dir.path().join("threads/t");
    let (bytes_before, files_before) = folder_on_disk(&thread);
    let before = view(&store);
    let report = store.compact_cold_thread(&tid("t"), &now_policy()).unwrap();
    let (bytes_after, files_after) = folder_on_disk(&thread);
    assert_eq!(view(&store), before);
    assert_eq!(report.blobs_packed, 240);
    println!(
        "cold thread: {bytes_before} -> {bytes_after} bytes on disk, {files_before} -> {files_after} files"
    );
    assert!(
        files_after * 20 < files_before,
        "{files_before} -> {files_after}"
    );
    assert!(
        bytes_after * 3 < bytes_before,
        "{bytes_before} -> {bytes_after}"
    );
}

#[test]
fn default_cold_policy_min_idle_is_24_hours() {
    let policy = ColdPolicy::default();
    assert_eq!(policy.min_idle, Duration::from_secs(24 * 60 * 60));
    assert_eq!(policy.archived_min_idle, Duration::from_secs(24 * 60 * 60));
}

#[test]
fn cold_pack_skips_legacy_binary_asset_txt_and_already_compressed_image_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_with(dir.path(), Faults::default());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("binary-skip", "/w"))
        .unwrap();

    // Thread with only legacy asset-png-*.txt / asset-webp-*.txt files (never referenced by item.completed):
    // compact_cold_thread skips scanning/packing them while accurately counting them in loose_files_kept.
    let blobs = blobs_dir(dir.path());
    std::fs::create_dir_all(&blobs).unwrap();
    let png = [
        0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13,
    ];
    let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 \x18\x00\x00\x00";
    std::fs::write(blobs.join("asset-png-deadbeef.txt"), png).unwrap();
    std::fs::write(blobs.join("asset-webp-12345678.txt"), webp).unwrap();

    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert_eq!(report.skipped, None, "{report:?}");
    assert_eq!(report.blobs_packed, 0);
    assert_eq!(report.loose_files_removed, 0);
    assert_eq!(report.loose_files_kept, 2);
    assert!(!blobs.join(PACK).exists());
    assert!(blobs.join("asset-png-deadbeef.txt").exists());
    assert!(blobs.join("asset-webp-12345678.txt").exists());

    // Thread whose ONLY item.completed blob is raw PNG bytes: must NOT error on missing pack,
    // must NOT pack it, and must keep it loose.
    let item_with_blob = |run: &str, id: &str, blob: BlobRef| -> LogEvent {
        let mut ev = item(
            run,
            id,
            json!({"type": "command_execution", "input": "capture", "output": ""}),
        );
        if let LogEvent::ItemCompleted(ref mut completed) = ev {
            completed.blob = Some(blob);
        }
        ev
    };
    // Older hosts named every blob .txt, pictures too.
    let stored_as_txt = |name: &str, bytes: &[u8]| {
        std::fs::write(blobs.join(name), bytes).unwrap();
        BlobRef {
            path: format!("blobs/{name}"),
            size_bytes: bytes.len() as u64,
        }
    };
    let png_blob = stored_as_txt("img-item-0123abcd.txt", &png);
    store
        .append(
            &t,
            vec![
                input("i-png", "capture"),
                started("r-png", &["i-png"]),
                accepted("r-png"),
                delivered(
                    "i-png",
                    "r-png",
                    DeliveredAs::Turn,
                    DeliveryOutcome::Accepted,
                ),
                item_with_blob("r-png", "r-png-i", png_blob.clone()),
                answer("r-png", "r-png-a", "done"),
                finished("r-png", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert_eq!(report.skipped, None, "{report:?}");
    assert_eq!(report.blobs_packed, 0);
    assert_eq!(report.loose_files_removed, 0);
    assert_eq!(report.loose_files_kept, 3);
    assert!(!blobs.join(PACK).exists());
    assert!(dir.path().join("threads/t").join(&png_blob.path).exists());

    // Plain text starting with "def ftype" (contains ASCII "ftyp" at offset 4) MUST still be packed
    // (no ISO BMFF false positive), while JPEG binary blob stays loose.
    let jpeg = [
        0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0, 1,
    ];
    let jpg_blob = stored_as_txt("jpg-item-0123abcd.txt", &jpeg);
    let text_with_ftyp = b"def ftype_check(): return True\n".repeat(40);
    let txt_blob = store.put_blob(&t, "txt-item", &text_with_ftyp).unwrap();
    store
        .append(
            &t,
            vec![
                input("i-mix", "mix"),
                started("r-mix", &["i-mix"]),
                accepted("r-mix"),
                delivered(
                    "i-mix",
                    "r-mix",
                    DeliveredAs::Turn,
                    DeliveryOutcome::Accepted,
                ),
                item_with_blob("r-mix", "r-mix-jpg", jpg_blob.clone()),
                item_with_blob("r-mix", "r-mix-txt", txt_blob.clone()),
                answer("r-mix", "r-mix-a", "done"),
                finished("r-mix", RunOutcome::Completed),
            ],
        )
        .unwrap();
    let report = store.compact_cold_thread(&t, &now_policy()).unwrap();
    assert_eq!(report.skipped, None, "{report:?}");
    assert_eq!(report.blobs_packed, 1, "{report:?}");
    assert_eq!(report.loose_files_removed, 1, "{report:?}");
    assert_eq!(report.loose_files_kept, 4, "{report:?}");
    assert!(!dir.path().join("threads/t").join(&txt_blob.path).exists());
    assert!(dir.path().join("threads/t").join(&jpg_blob.path).exists());
    assert_eq!(store.read_blob(&t, &txt_blob).unwrap(), text_with_ftyp);
    assert_eq!(store.read_blob(&t, &jpg_blob).unwrap(), jpeg);
}
