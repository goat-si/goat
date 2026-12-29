//! Cost of what runs on every outside edit and status update: the guarded text refresh with
//! forgotten sentences, and the status snapshot.
//!
//! cargo run -p goat2-memory --example index_guard_bench --release -- [files] [bytes per file] [forgotten sentences]
//!
//! Read bytes come from /proc/self/io and show 0 outside Linux.

use std::fs;
use std::path::Path;
use std::time::Instant;

use goat2_memory::{ForgetRequest, MemoryStore};

fn read_bytes() -> u64 {
    fs::read_to_string("/proc/self/io")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("rchar: ")?.trim().parse().ok())
        .unwrap_or(0)
}

/// Text with mostly different words per file, half English, half Korean.
fn page(file: usize, version: usize, bytes: usize) -> String {
    let mut seed = (file as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ version as u64;
    let mut out = format!("# Page {file}\n\n## Current\n");
    while out.len() < bytes {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        out.push_str("- ");
        for shift in [0, 12, 24, 36] {
            let n = (seed >> shift) & 0xFFF;
            out.push_str(&format!("word{n:x} "));
            out.extend(
                (0..3).filter_map(|i| char::from_u32(0xAC00 + ((n as u32 * 7 + i * 131) % 11_172))),
            );
            out.push(' ');
        }
        out.push('\n');
    }
    out
}

fn write(root: &Path, file: usize, version: usize, bytes: usize) {
    fs::write(
        root.join(format!("concepts/page-{file}.md")),
        page(file, version, bytes),
    )
    .unwrap();
}

fn forget(store: &mut MemoryStore, n: usize) {
    store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some(format!(
                "the staging password number {n} rotates every second friday"
            )),
            source_id: None,
            path: None,
            actor: "bench".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
}

fn measure<R>(name: &str, run: impl FnOnce() -> R) {
    let (bytes, started) = (read_bytes(), Instant::now());
    run();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "{name:<44} {ms:>9.1} ms {:>10} KB read",
        (read_bytes() - bytes) / 1024
    );
}

fn main() {
    let mut args = std::env::args()
        .skip(1)
        .map(|a| a.parse::<usize>().expect("a number"));
    let files = args.next().unwrap_or(1000);
    let bytes = args.next().unwrap_or(8 * 1024);
    let forgotten = args.next().unwrap_or(10);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "bench").unwrap();
    (0..forgotten).for_each(|n| forget(&mut store, n));
    fs::create_dir_all(root.join("concepts")).unwrap();
    (0..files).for_each(|f| write(root, f, 0, bytes));
    println!("{files} files of {bytes} bytes, {forgotten} forgotten sentences");
    measure("first build", || store.rebuild_index().unwrap());
    write(root, 3, 1, bytes);
    measure("1 file edited: refresh", || store.refresh_index().unwrap());
    measure("nothing edited: refresh", || store.refresh_index().unwrap());
    measure("nothing edited: collect vector chunks", || {
        store.collect_vector_chunks().unwrap()
    });
    drop(store);
    let mut store = MemoryStore::open(root, "bench").unwrap();
    measure("first refresh after a restart", || {
        store.refresh_index().unwrap()
    });
    for _ in 0..3 {
        measure("status snapshot", || {
            store.status_snapshot(true, false).unwrap()
        });
    }
    forget(&mut store, forgotten);
    measure("refresh after one more forgotten sentence", || {
        store.refresh_index().unwrap()
    });
}
