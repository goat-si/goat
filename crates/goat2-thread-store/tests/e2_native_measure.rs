//! E2 measurement (P3-A, lane E's bar for read_native_agents): how many read_page calls and how
//! long the UI's recovery takes to page from the head back to seq 1 of a thread with 2,000 native
//! subagent items, collecting every native subagent item.completed line. Not a product test: run
//! with E2_MEASURE_DIR=<scratch> cargo test -p goat2-thread-store --test e2_native_measure -- --ignored --nocapture

mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Store, StoreOptions};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;

const RUNS: usize = 200;
const AGENTS_PER_RUN: usize = 10;
const OTHER_PER_RUN: usize = 10;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Prose-like filler (random words), so zstd compresses it about as much as real text.
    fn text(&mut self, bytes: usize) -> String {
        const WORDS: &[&str] = &[
            "the", "store", "reads", "page", "agent", "thread", "segment", "while", "function",
            "returns", "error", "value", "because", "client", "host", "build", "should", "with",
            "test", "result", "line", "offset", "checkpoint", "compaction", "native", "subagent",
            "provider", "item", "status", "completed", "before", "limit", "cursor", "fold",
        ];
        let mut s = String::with_capacity(bytes + 16);
        while s.len() < bytes {
            let r = self.next();
            s.push_str(WORDS[(r % WORDS.len() as u64) as usize]);
            s.push(if r >> 40 & 15 == 0 { '\n' } else { ' ' });
            if r >> 50 & 63 == 0 {
                s.push_str(&format!("{} ", r >> 20 & 0xffff));
            }
        }
        s
    }
}

fn agent(run: &str, item_id: &str, sub: &str, prompt: &str) -> LogEvent {
    item(
        run,
        item_id,
        json!({
            "type": "subagent", "subagentId": sub, "origin": "provider_native", "driver": "codex",
            "providerInstanceId": "codex", "childThreadId": null, "prompt": prompt,
            "result": "done", "status": "completed", "title": format!("agent {sub}"),
        }),
    )
}

fn opts() -> StoreOptions {
    StoreOptions {
        fsync: false, // generation speed only; reads never sync
        ..Default::default()
    }
}

/// One thread "t" with RUNS runs; filler_bytes is the size of each of the OTHER_PER_RUN assistant
/// messages (0 = short tool/assistant items).
fn generate(dir: &Path, filler_bytes: usize) {
    let (store, _) = Store::open(dir, opts()).unwrap();
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("e2", "/w"))
        .unwrap();
    let mut rng = Rng(0x9e3779b97f4a7c15);
    for r in 0..RUNS {
        let run = format!("r{r}");
        let inp = format!("i{r}");
        store
            .append(&t, vec![input(&inp, "go"), started(&run, &[&inp]), accepted(&run)])
            .unwrap();
        for k in 0..AGENTS_PER_RUN {
            let n = r * AGENTS_PER_RUN + k;
            let prompt = rng.text(200);
            store
                .append(&t, vec![agent(&run, &format!("a{n}"), &format!("sub-{n}"), &prompt)])
                .unwrap();
            let id = format!("o{n}");
            let other = if filler_bytes > 0 {
                answer(&run, &id, &rng.text(filler_bytes))
            } else if k % 2 == 0 {
                answer(&run, &id, &rng.text(300))
            } else {
                item(
                    &run,
                    &id,
                    json!({"type": "command_execution", "input": "cargo test", "status": "completed"}),
                )
            };
            store.append(&t, vec![other]).unwrap();
        }
        store
            .append(&t, vec![finished(&run, RunOutcome::Completed)])
            .unwrap();
    }
}

fn disk(dir: &Path) -> (u64, u64, Vec<String>) {
    let tdir = dir.join("threads/t");
    let mut total = 0;
    let mut hot = 0;
    let mut segs = Vec::new();
    for e in std::fs::read_dir(&tdir).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().into_string().unwrap();
        let len = e.metadata().unwrap().len();
        if name == "goat.jsonl" {
            hot = len;
        }
        if name.ends_with(".jsonl.zst") {
            segs.push(format!("{name} ({:.1} MiB)", len as f64 / 1048576.0));
        }
        if name.starts_with("goat") {
            total += len;
        }
    }
    (total, hot, segs)
}

struct Recovery {
    pages: usize,
    ms: f64,
    lines: usize,
    bytes: usize,
    agents: usize,
}

/// The UI's recovery: page back from the head to seq 1 with a fixed limit, keep native subagent
/// item.completed lines. A fresh Store each time (as after a host restart; the OS page cache is warm).
fn recover(dir: &Path, limit: u32) -> Recovery {
    let (store, _) = Store::open(dir, opts()).unwrap();
    let t = tid("t");
    let t0 = Instant::now();
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    let mut before = head + 1;
    let (mut pages, mut lines, mut bytes) = (0, 0, 0);
    let mut seen = std::collections::HashSet::new();
    loop {
        let page = store.read_page(&t, before, limit).unwrap();
        pages += 1;
        for l in &page.lines {
            lines += 1;
            bytes += serde_json::to_vec(l).unwrap().len() + 1;
            if let LogEvent::ItemCompleted(ic) = &l.event
                && let TurnItemBody::Subagent { origin, subagent_id, .. } = &ic.item.body
                && matches!(origin, SubagentOrigin::ProviderNative { .. })
            {
                seen.insert(subagent_id.clone());
            }
        }
        if !page.has_more {
            break;
        }
        before = page.first_seq.unwrap();
    }
    Recovery {
        pages,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
        lines,
        bytes,
        agents: seen.len(),
    }
}

fn case(root: &Path, name: &str, filler_bytes: usize) {
    let dir: PathBuf = root.join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let g = Instant::now();
    generate(&dir, filler_bytes);
    let (total, hot, segs) = disk(&dir);
    let raw = {
        let (store, _) = Store::open(&dir, opts()).unwrap();
        store.card(&tid("t")).unwrap().unwrap().applied_seq
    };
    println!(
        "[{name}] generated in {:.1}s: head seq {raw}, on disk {:.1} MiB (hot goat.jsonl {:.1} MiB), segments {:?}",
        g.elapsed().as_secs_f64(),
        total as f64 / 1048576.0,
        hot as f64 / 1048576.0,
        segs
    );
    for limit in [50u32, 500] {
        let mut ms = Vec::new();
        for i in 0..3 {
            let r = recover(&dir, limit);
            assert_eq!(r.agents, RUNS * AGENTS_PER_RUN, "every native subagent collected");
            println!(
                "[{name}] limit {limit} run {i}: pages {} total {:.1} ms, {:.2} ms/page, lines {}, bytes {:.1} MiB, agents {}",
                r.pages,
                r.ms,
                r.ms / r.pages as f64,
                r.lines,
                r.bytes as f64 / 1048576.0,
                r.agents
            );
            ms.push((r.ms, r.pages));
        }
        ms.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        println!(
            "[{name}] limit {limit} MEDIAN pages {} ms {:.1} ms/page {:.2}",
            ms[1].1,
            ms[1].0,
            ms[1].0 / ms[1].1 as f64
        );
    }
}

#[test]
#[ignore = "measurement, run by hand"]
fn e2_native_agent_recovery_cost() {
    let root = PathBuf::from(std::env::var("E2_MEASURE_DIR").expect("E2_MEASURE_DIR"));
    case(&root, "uncompacted", 0);
    case(&root, "compacted", 40 * 1024);
}

