//! P0-02.4 (GOAT 1 #3865): GOAT 1 kept every superseded update of a settled thread, so history
//! grew to 20x its budget. The store writes finished items only, plus one `checkpoint` per
//! `run.finished` that copies the card and fold. Only the newest copy is current; the older ones
//! are superseded state. A fold holding native agent history (up to 256 agents) makes each copy
//! about 170 KB, so the hot log must not keep those copies until it reaches the 64 MiB
//! compaction threshold.

mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Store, StoreOptions};
use serde_json::json;

fn open_store(dir: &std::path::Path) -> Store {
    Store::open(
        dir,
        StoreOptions {
            fsync: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

fn run_with_new_agent(n: usize) -> Vec<LogEvent> {
    let (run, input_id) = (format!("r{n}"), format!("i{n}"));
    let sub = format!("agent-{n:04}-0123456789abcdef");
    vec![
        input(&input_id, "ask a subagent"),
        started(&run, &[&input_id]),
        accepted(&run),
        item(
            &run,
            &format!("sa{n}"),
            json!({
                "type": "subagent", "subagentId": sub, "origin": "provider_native",
                "driver": "codex", "providerInstanceId": "codex", "childThreadId": null,
                "prompt": "p".repeat(300), "result": null, "status": "completed",
                "title": format!("{sub} {}", "t".repeat(150)),
            }),
        ),
        answer(&run, &format!("m{n}"), "done"),
        finished(&run, RunOutcome::Completed),
    ]
}

fn checkpoint_lens(dir: &std::path::Path, id: &str) -> Vec<usize> {
    log_text(dir, id)
        .lines()
        .filter(|line| line.contains("\"type\":\"checkpoint\""))
        .map(str::len)
        .collect()
}

#[test]
fn superseded_checkpoint_copies_do_not_pile_up_in_the_hot_log() {
    const RUNS: usize = 300;
    let dir = tempfile::tempdir().unwrap();
    let store = open_store(dir.path());
    let t = tid("agents");
    store
        .create_thread(Some(t.clone()), created("agents", "/w"))
        .unwrap();
    for n in 0..RUNS {
        store.append(&t, run_with_new_agent(n)).unwrap();
    }
    let fold = store.fold(&t).unwrap().unwrap();
    assert_eq!(fold.native_agents.len(), 256);
    assert_eq!(fold.native_agents_truncated, (RUNS - 256) as u32);
    let largest = *checkpoint_lens(dir.path(), "agents").iter().max().unwrap();
    assert!(largest > 128 * 1024, "each copy is large: {largest} bytes");

    let hot = std::fs::metadata(log_path(dir.path(), "agents"))
        .unwrap()
        .len();
    assert!(
        hot <= 8 * 1024 * 1024,
        "hot log holds {hot} bytes after {RUNS} runs of ~1 KB each"
    );

    // Every line is still there, in order, across the sealed segments and the hot file.
    let head = store.card(&t).unwrap().unwrap().applied_seq;
    let mut seqs = Vec::new();
    let mut agents = 0;
    let mut before = head + 1;
    loop {
        let page = store.read_page(&t, before, 512).unwrap();
        for line in page.lines.iter().rev() {
            seqs.push(line.seq);
            if let LogEvent::ItemCompleted(item) = &line.event
                && matches!(item.item.body, TurnItemBody::Subagent { .. })
            {
                agents += 1;
            }
        }
        if !page.has_more {
            break;
        }
        before = page.first_seq.unwrap();
    }
    seqs.reverse();
    assert_eq!(seqs, (1..=head).collect::<Vec<_>>());
    assert_eq!(agents, RUNS);

    // A reopened store reads the same thread.
    drop(store);
    let store = open_store(dir.path());
    assert_eq!(store.fold(&t).unwrap().unwrap(), fold);
}

#[test]
fn a_checkpoint_of_plain_runs_does_not_grow_with_the_number_of_runs_before_it() {
    const RUNS: usize = 300;
    let dir = tempfile::tempdir().unwrap();
    let store = open_store(dir.path());
    let t = tid("long");
    store
        .create_thread(Some(t.clone()), created("long", "/w"))
        .unwrap();
    for n in 0..RUNS {
        store
            .append(
                &t,
                full_run(&format!("r{n}"), &format!("i{n}"), "the same answer"),
            )
            .unwrap();
    }
    store.close().unwrap();

    let checkpoints = checkpoint_lens(dir.path(), "long");
    assert_eq!(checkpoints.len(), RUNS, "one checkpoint per finished run");
    let (tenth, last) = (checkpoints[9], checkpoints[RUNS - 1]);
    // Only counters, seqs and ids gain digits between run 10 and run 300.
    assert!(
        last <= tenth + 64,
        "checkpoint after run 10: {tenth} bytes, after run {RUNS}: {last} bytes"
    );
}

#[test]
fn checkpoint_copies_appended_while_a_compaction_runs_still_count_after_its_swap() {
    use goat2_thread_store::testing;
    use std::sync::{Arc, Barrier};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(open_store(dir.path()));
    let t = tid("agents");
    store
        .create_thread(Some(t.clone()), created("agents", "/w"))
        .unwrap();
    let thread_dir = dir.path().join("threads").join("agents");
    let sealed = move || {
        std::fs::read_dir(&thread_dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".jsonl.zst")
            })
            .count()
    };
    let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
    testing::pause_compactions(&store, Some((reached.clone(), release.clone())));
    // Runs until the first compaction, which waits right before it writes its segment.
    let appender = {
        let (store, t, sealed) = (store.clone(), t.clone(), sealed.clone());
        std::thread::spawn(move || {
            for n in 0..200 {
                store.append(&t, run_with_new_agent(n)).unwrap();
                if sealed() > 0 {
                    return;
                }
            }
            panic!("no compaction within 200 runs");
        })
    };
    reached.wait();
    testing::pause_compactions(&store, None);
    // These land after the cut, so the swap keeps them in the hot file.
    for n in 1_000..1_120 {
        store.append(&t, run_with_new_agent(n)).unwrap();
    }
    release.wait();
    appender.join().unwrap();
    let hot = || {
        std::fs::metadata(log_path(dir.path(), "agents"))
            .unwrap()
            .len()
    };
    assert!(
        hot() > 4 * 1024 * 1024,
        "the swap kept 120 runs: {} bytes",
        hot()
    );

    let before = sealed();
    store.append(&t, run_with_new_agent(1_120)).unwrap();
    assert_eq!(sealed(), before + 1, "the next run compacts the copies");
    assert!(hot() < 1024 * 1024, "hot log after it: {} bytes", hot());
}
