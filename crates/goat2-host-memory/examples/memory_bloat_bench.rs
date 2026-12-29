//! Cost of the memory service's background work: time, bytes read and written, and the peak of live heap.
//!
//! cargo run -p goat2-host-memory --example memory_bloat_bench --release
//!
//! - the same snapshot received again by a machine with many old forgets and many turn receipts
//! - episodic retention that retires many daily notes at once
//! - a status refresh and a watcher pass over a vault of 1,000 pages
//! - one more finished session with a full dream cursor
//! - an editor that saves a page of that vault every second, seen by the live watcher
//!
//! Bytes come from /proc/self/io and processor time from /proc/self/stat (Linux only; 0 elsewhere).

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use goat2_contracts::{MemoryEpisodicRetention, MemoryVersionVector};
use goat2_host_memory::{MemoryFsReconciler, MemoryService, MemoryWatcherConfig};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator unchanged; only the sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        PEAK.fetch_max(live, Ordering::Relaxed);
        // SAFETY: the caller's contract is passed on.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's contract is passed on.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn io(key: &str) -> u64 {
    fs::read_to_string("/proc/self/io")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix(key)?.trim().parse().ok())
        .unwrap_or(0)
}

/// Processor time of this process, in clock ticks of 10 ms.
fn cpu_ms() -> u64 {
    let stat = fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after_name = stat.rsplit(')').next().unwrap_or_default();
    let fields: Vec<&str> = after_name.split_whitespace().collect();
    [11, 12]
        .iter()
        .filter_map(|i| fields.get(*i)?.parse::<u64>().ok())
        .sum::<u64>()
        * 10
}

struct Measure {
    at: Instant,
    cpu: u64,
    read: u64,
    written: u64,
    live: usize,
}

impl Measure {
    fn start() -> Self {
        let live = LIVE.load(Ordering::Relaxed);
        PEAK.store(live, Ordering::Relaxed);
        Self {
            read: io("rchar:"),
            written: io("wchar:"),
            live,
            cpu: cpu_ms(),
            at: Instant::now(),
        }
    }

    fn report(self, step: &str) {
        let took = self.at.elapsed();
        const MB: f64 = 1024.0 * 1024.0;
        println!(
            "{:>10.1} ms {:>7} ms cpu {:>9.1} MB read {:>8.2} MB written {:>7.1} MB peak heap  {step}",
            took.as_secs_f64() * 1e3,
            cpu_ms() - self.cpu,
            (io("rchar:") - self.read) as f64 / MB,
            (io("wchar:") - self.written) as f64 / MB,
            PEAK.load(Ordering::Relaxed).saturating_sub(self.live) as f64 / MB,
        );
    }
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, content).expect("write");
}

/// `threads` receipt files of 40 turns with 4 entries.
fn write_receipts(root: &Path, threads: usize) -> u64 {
    let mut bytes = 0;
    for thread in 0..threads {
        let name = format!("thread-{thread}");
        let turns: Vec<_> = (0..40)
            .map(|turn| {
                let entries: Vec<_> = (0..4)
                    .map(|n| {
                        serde_json::json!({
                            "id": format!("tmr-{thread}-{turn}-{n}"), "kind": "recalled",
                            "memoryId": format!("chunk-{turn}-{n}"),
                            "path": format!("projects/page-{n}.md"), "scope": "shared",
                            "source": format!("projects/page-{n}.md"), "query": "how do we deploy the site",
                            "excerpt": "The site is deployed from the main branch after the checks pass. ".repeat(3),
                            "recordedAt": "2026-12-01T00:00:00.000Z",
                        })
                    })
                    .collect();
                serde_json::json!({
                    "threadId": name, "turnId": format!("turn-{turn}"), "entries": entries,
                    "recalledIds": [], "writtenIds": [], "truncated": false, "incomplete": false,
                    "updatedAt": "2026-12-01T00:00:00.000Z",
                })
            })
            .collect();
        let raw = serde_json::to_string(&turns).expect("json");
        bytes += raw.len() as u64;
        write(&root.join(format!(".receipts/{name}.json")), &raw);
    }
    bytes
}

/// What retention leaves: one forgotten path for each retired daily note.
fn forgotten(count: usize) -> Vec<String> {
    (0..count)
        .map(|n| {
            serde_json::json!({
                "tombstoneId": format!("ret-{n}"), "path": format!("episodic/2025-01-01/device-{n}.md"),
                "contentSha256": "0".repeat(64), "at": "2026-01-01T00:00:00.000Z", "actor": "memory-retention",
                "origin": "other-mac", "hlc": {"ms": 1, "c": 0},
            })
            .to_string()
        })
        .collect()
}

fn open(dir: &Path) -> std::sync::Arc<MemoryService> {
    MemoryService::open(dir.to_path_buf(), "bench", true, true).expect("open")
}

#[tokio::main]
async fn main() {
    for (forgets, threads) in [(100, 100), (500, 200)] {
        let dir = tempfile::tempdir().expect("dir");
        let service = open(dir.path());
        let bytes = write_receipts(service.memory_root(), threads);
        let lines = forgotten(forgets);
        let vector = MemoryVersionVector::default();
        for step in ["first", "again"] {
            let m = Measure::start();
            service
                .apply_snapshot(Vec::new(), lines.clone(), vector.clone(), true)
                .await
                .expect("snapshot");
            m.report(&format!(
                "snapshot {step}: {forgets} old forgets, {threads} receipt files ({} MB)",
                bytes / 1024 / 1024
            ));
        }
    }

    let dir = tempfile::tempdir().expect("dir");
    let service = open(dir.path());
    for day in 0..200 {
        let date = Utc
            .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
            .single()
            .expect("date")
            + chrono::Duration::days(day);
        let date = date.format("%Y-%m-%d");
        write(
            &service
                .memory_root()
                .join(format!("episodic/{date}/bench.md")),
            &format!(
                "# Episodic Log — {date} (device: bench)\n\n## 09:00 UTC · thread:t\n<!-- e:E{day} src:user observed:{date} scope:shared -->\n- A decision of that day.\n"
            ),
        );
    }
    let m = Measure::start();
    let pruned = service
        .prune_expired_episodic(
            MemoryEpisodicRetention::Days90,
            Utc.with_ymd_and_hms(2026, 12, 28, 0, 0, 0)
                .single()
                .expect("date"),
        )
        .await
        .expect("prune");
    m.report(&format!(
        "retention: {} daily notes retired",
        pruned.pruned_shards
    ));

    let dir = tempfile::tempdir().expect("dir");
    let service = open(dir.path());
    let body = "- The build runs on the Linux machine and takes four minutes.\n".repeat(130);
    for n in 0..1_000 {
        write(
            &service.memory_root().join(format!("projects/page-{n}.md")),
            &format!("# Page {n}\n\n{body}"),
        );
    }
    service.rebuild_index().await.expect("index");
    let m = Measure::start();
    service.refresh_status_now().await.expect("status");
    m.report("status refresh, 1,000 pages of 8 KB");
    let mut reconciler = MemoryFsReconciler::new(
        service.memory_root().to_path_buf(),
        Duration::from_secs(300),
    );
    reconciler.seed_from_disk().expect("seed");
    write(
        &service.memory_root().join("projects/page-7.md"),
        "# Page 7\n\n- Edited.\n",
    );
    let m = Measure::start();
    let changes = reconciler.reconcile_disk(Instant::now());
    m.report(&format!(
        "watcher pass, {} of 1,000 pages edited",
        changes.len()
    ));

    let store = service.dream_engine().cursor_store();
    store
        .update(|c| {
            c.consumed_entry_ids = (0..50_000).map(|n| format!("01JE{n:022}")).collect();
        })
        .expect("cursor");
    let m = Measure::start();
    store.record_completed_session().expect("session");
    m.report("one finished session, 50,000 consumed notes in the cursor");

    service
        .start_watcher(MemoryWatcherConfig::default())
        .expect("watcher");
    let mut indexed = service.subscribe_sync_triggers();
    let m = Measure::start();
    for save in 0..30 {
        write(
            &service.memory_root().join("projects/page-9.md"),
            &format!("# Page 9\n\n- Save number {save}.\n"),
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let mut refreshes = 0;
    while indexed.try_recv().is_ok() {
        refreshes += 1;
    }
    m.report(&format!(
        "30 s of an editor saving every second, {refreshes} index refreshes"
    ));
}
