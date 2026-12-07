//! PERF-P1-02: the SQLite-backed usage ledger's heap stays flat as history grows. A counting global
//! allocator (this test binary only) measures the peak Rust heap above the starting point while a
//! ledger scans a new history and while it builds a snapshot, at 5,000 and at 50,000 events. SQLite's
//! own page cache is allocated by the bundled C library outside this allocator and bounded by its
//! cache size. The in-memory ledger is measured the same way for contrast.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_host_engines::providers::usage_ledger::{UsageLedger, UsageLedgerConfig};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Runs `f` and returns (its result, peak heap above the starting point, heap still held after it).
fn measure<T>(f: impl FnOnce() -> T) -> (T, usize, isize) {
    let start = CURRENT.load(Ordering::Relaxed);
    PEAK.store(start, Ordering::Relaxed);
    let out = f();
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(start);
    let held = CURRENT.load(Ordering::Relaxed) as isize - start as isize;
    (out, peak, held)
}

fn write_history(home: &Path, files: usize, per_file: usize) {
    for f in 0..files {
        let dir = home.join(".claude/projects").join(format!("p{}", f % 9));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = String::new();
        for e in 0..per_file {
            let day = (f * 7 + e) % 100;
            let _ = writeln!(
                out,
                r#"{{"type":"assistant","sessionId":"s{f}","requestId":"r{f}-{e}","timestamp":"2026-{:02}-{:02}T10:00:00.000Z","message":{{"id":"m{f}-{e}","model":"claude-sonnet-4-6","role":"assistant","usage":{{"input_tokens":{},"cache_read_input_tokens":900,"cache_creation_input_tokens":40,"output_tokens":{}}}}}}}"#,
                8 + day / 28,
                1 + day % 28,
                100 + e,
                20 + f % 50
            );
        }
        std::fs::write(dir.join(format!("s{f:05}.jsonl")), out).unwrap();
    }
}

struct Reading {
    scan_peak: usize,
    snapshot_peak: usize,
    held_after_scan: isize,
}

fn run(files: usize, per_file: usize, database: bool) -> Reading {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    write_history(&home, files, per_file);
    let config = UsageLedgerConfig::new(&home, Some(tmp.path().join("data")));
    let mut ledger = if database {
        let ledger = UsageLedger::open(config);
        assert!(ledger.uses_database());
        ledger
    } else {
        UsageLedger::in_memory(config)
    };
    let (_, scan_peak, held_after_scan) = measure(|| ledger.scan().unwrap());
    let (snap, snapshot_peak, _) = measure(|| ledger.snapshot());
    assert_eq!(snap.all.totals.event_count as usize, files * per_file);
    Reading {
        scan_peak,
        snapshot_peak,
        held_after_scan,
    }
}

const MIB: usize = 1024 * 1024;

/// Peak heap of importing a legacy cursor file holding `files x per_file` events (first open).
fn import_peak(files: usize, per_file: usize) -> usize {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    write_history(&home, files, per_file);
    let mut legacy = UsageLedger::in_memory(UsageLedgerConfig::new(&home, None));
    legacy.scan().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    legacy
        .cursor_store()
        .save_atomic(&data.join("usage-ledger-cursor.json"))
        .unwrap();
    drop(legacy);
    let config = UsageLedgerConfig::new(&home, Some(data));
    let (ledger, peak, _) = measure(|| UsageLedger::open(config));
    assert!(ledger.uses_database());
    assert_eq!(
        ledger.snapshot().all.totals.event_count as usize,
        files * per_file
    );
    peak
}

/// Part of the single test below: one test per binary, so no other test thread moves the counter.
fn legacy_import_heap_stays_flat_from_5k_to_50k_events() {
    let small = import_peak(50, 100);
    let large = import_peak(500, 100);
    println!(
        "legacy import peak {:.2} -> {:.2} MiB",
        small as f64 / MIB as f64,
        large as f64 / MIB as f64
    );
    assert!(large < small + 2 * MIB, "{large} vs {small}");
}

#[test]
fn sqlite_ledger_heap_stays_flat_from_5k_to_50k_events() {
    // Scan: 10x the files at a fixed file size (the scan bound is the largest file).
    let small = run(50, 100, true);
    let large = run(500, 100, true);
    // Snapshot: 10x the events per session at a fixed session count.
    let snap_small = run(50, 100, true);
    let snap_large = run(50, 1_000, true);
    let mem_large = run(500, 100, false);
    println!(
        "database scan peak {:.2} -> {:.2} MiB, held after scan {:.2} -> {:.2} MiB; \
         snapshot peak {:.2} -> {:.2} MiB; in-memory ledger at 50K: scan peak {:.2} MiB, held {:.2} MiB",
        small.scan_peak as f64 / MIB as f64,
        large.scan_peak as f64 / MIB as f64,
        small.held_after_scan as f64 / MIB as f64,
        large.held_after_scan as f64 / MIB as f64,
        snap_small.snapshot_peak as f64 / MIB as f64,
        snap_large.snapshot_peak as f64 / MIB as f64,
        mem_large.scan_peak as f64 / MIB as f64,
        mem_large.held_after_scan as f64 / MIB as f64,
    );
    // Resident after a scan: cursor metadata only, a few hundred bytes per file.
    assert!(
        large.held_after_scan < (MIB as isize),
        "{} bytes held",
        large.held_after_scan
    );
    // Scan peak grows with the number of files (metadata), not with the events they hold.
    assert!(
        large.scan_peak < small.scan_peak + 2 * MIB,
        "{} vs {}",
        large.scan_peak,
        small.scan_peak
    );
    // Snapshot peak does not grow with events per session.
    assert!(
        snap_large.snapshot_peak < snap_small.snapshot_peak + MIB,
        "{} vs {}",
        snap_large.snapshot_peak,
        snap_small.snapshot_peak
    );
    // The in-memory ledger holds the whole history: the database ledger must hold far less.
    assert!(mem_large.held_after_scan > 10 * large.held_after_scan.max(1));

    legacy_import_heap_stays_flat_from_5k_to_50k_events();
}
