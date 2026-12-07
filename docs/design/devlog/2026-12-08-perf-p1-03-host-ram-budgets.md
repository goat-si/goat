# PERF-P1-03 · Host RAM budgets: idle live thread rings

Lane `goat2_r4_mem_rss_p1_03`, row PERF-P1-03 (`docs/backlog/P1.md`, Performance table). Base `origin/goat2`
`30c5532dcf7`. Machine: lidge (Linux x86_64, 16 cores). Class C3 (host memory lifecycle): full review.

## Audit (P): what a finished thread keeps in host RAM

Line numbers are at `30c5532dcf7`.

| Holder | Where | Lifetime before this slice | Size | Verdict |
|---|---|---|---|---|
| Live broadcast ring per thread (`LiveThread`) | `crates/goat2-host-core/src/core/mod.rs:6931` (`broadcast::channel(1024)`), made by `watch` / `item_started` / `stream_text` / `usage_update` / `stream_done` (`mod.rs:4071,4160,4224,4247,4331`) | until the thread is deleted (`forget_thread`, `mod.rs:3488`, the only removal) | 96 KiB each: tokio allocates all 1024 `Mutex<Slot<ThreadLive>>` slots up front (`tokio-1.54.1/src/sync/broadcast.rs:372,584`), 96 bytes per slot | **largest unbounded per-thread holder; fixed here** |
| Thread actor per thread | `mod.rs:3318` (`Host::actor` spawns), loop `actor.rs:1821` ends only after `Msg::Delete` + `Msg::Forget` | until delete | one tokio task, an unbounded mpsc and the `Actor` struct per thread that got any command | unbounded by count; **deferred** (below) |
| Thread-store slot (card + fold + hints) | `crates/goat2-thread-store/src/store.rs:609` | every thread, from startup | this machine's 328 threads: card.json 1.37 MB in total (p50 3.0 KB, p95 7.0 KB, max 163 KB); native agent history 0 entries in every thread | small; startup already leaves native history unloaded (`store.rs:2347`); no change |
| Store `subscribe_thread` channel (`sync_channel(1024)`) | `store.rs:5246` | dead senders stay until the thread's next write | 1024 slots per subscribe | only tests call it (the host uses its own live ring); no change |
| Cell recovery snapshots | `crates/goat2-host-ports/src/mcp/cell_recover.rs:45-46` | released at the run's end (`end_run`, `cell_recover.rs:439`, called from `mod.rs:4009` on `run.finished`) | at most 32 per running thread | already bounded |
| Gate / CUA log views | `crates/goat2-host-core/src/gate_log.rs:444` | bounded by `7ebfd04132` | | already bounded |
| Per-thread maps of small values (`runtime`, `read_refreshes`, attention, inbox feed) | `mod.rs:1008,919`, `bot/attention.rs:39-51` | until delete | one small struct or a u64 per thread | small; no change |

With 328 threads and every one shown or run once, the live rings alone come to 328 x 96 KiB = 30.8 MiB, held until
each thread is deleted.

## Design (A): tiers for live rings, with a byte budget

`crates/goat2-host-core/src/core/live_residency.rs`:

- **hot**: a receiver is alive (someone watches) or a run uses the entry (streaming text, running items, or streams
  that ended in the current run). Never evicted.
- **warm**: idle, kept while the idle entries fit in `HostOptions::live_idle_budget_bytes`
  (default `LIVE_IDLE_BUDGET_BYTES` = 8 MiB, about 85 rings).
- **cold**: evicted, least recently watched first. The next watch or run event makes a fresh entry.

The budget is enforced while the live lock is held at three points. A `watch` enforces it after the new receiver
subscribes, and a run's end (`stream_clear`) enforces it too: those are the moments an entry is made or turns idle.
tokio gives no hook when a receiver drops, so `Host::spawn_live_sweep` (started in `Host::start` and tracked, so
shutdown aborts it) also runs `Host::sweep_live` every `LIVE_SWEEP_INTERVAL` (30 s). The idle set can therefore
exceed the budget by the threads whose viewers left since the last trim, for about one interval. That is a scheduling
bound, not a hard wall-clock guarantee: the tick waits for the runtime and the live lock.

A run's end installs fresh `running_items` / `ended` tables in place of `clear()`, so an idle entry keeps no table
allocation. `entry_bytes` counts the ring plus table capacity and stream text. It is an estimate: hash table control
bytes and nested values (the `Arc`'d items) are not counted. For an idle entry it is exact up to tokio's
allocation header, because only the ring remains.

Why eviction loses nothing: an idle entry equals a fresh `new_live()` apart from its ring, and a ring without receivers
holds no values (tokio returns a value sent with no receiver). Eviction takes the same lock as `watch` and every send,
so a receiver always belongs to the entry in the map. Thread lines come from the store as before. Only
`watch` hands out a receiver, and nothing keeps a clone of a live sender: in `crates/goat2-host-core/src/core`, `.tx.subscribe()` appears only in `watch`, and every `.tx.clone()` copies an actor mailbox.

## Proof (B/C)

Tests in `crates/goat2-host-core/src/core/live_residency_tests.rs`. They use no sleeps or timing and assert exact counts and bytes:

| Test | Shows |
|---|---|
| `one_live_ring_costs_its_whole_capacity` | one ring = 1024 x 96 B = 98,304 B; an idle entry costs exactly that |
| `finished_threads_shown_once_keep_only_the_budget_of_idle_rings` | 40 threads shown once, budget 3 rings: 4 idle entries after the views, 1 hot + 3 warm after the next watch, the least recently used went first; **3,932,160 B before, 393,216 B after** |
| `watched_and_running_threads_are_never_evicted` | zero budget: a watched thread, a streaming thread with no viewer and a thread with a running tool all stay; the streaming text is in the next snapshot; the watcher still receives |
| `run_end_evicts_an_unwatched_thread_and_it_reloads_on_the_next_watch` | the run's end evicts an unwatched thread; the cold reload's receiver gets the next run's frames |
| `enforce_drops_idle_entries_least_recently_used_first` | order and the hot exemption on the bare map |
| `viewers_leaving_together_are_swept_back_within_the_budget` | review R1 P1: 30 held receivers dropped together after the last watch, 30 idle entries; the sweep evicts 27, the 3 most recent stay |
| `the_sweep_task_trims_idle_rings_within_one_interval` | the sweep task on a paused tokio clock: no sweep at half an interval, within budget after the next tick (the test starts the task directly; `Host::start` wiring is one line next to `spawn_secret_sweep`) |
| `a_finished_run_leaves_no_table_capacity_in_its_idle_entry` | review R1 P2: after 200 streamed items and a running tool, the idle entry costs exactly one ring; fails with `clear()` (`live_residency_tests.rs:342`) |
| `watches_racing_sweeps_and_run_events_never_orphan_a_receiver` | 50 rounds of 3 threads racing cold reload watches of one thread, other threads' sweeps and run start, stream end and run end on the same thread: every held receiver gets the next frame |

Red first: with `enforce` made a no-op (the old behaviour) the five eviction and race tests fail
(`live_residency_tests.rs:93,142,178,202,273`) and the ring size test passes; with the fix all six pass.

Before/after on a host that has shown or run N finished threads: rings held = N x 96 KiB before. After, within one sweep
interval, at most 8 MiB of idle rings plus 96 KiB per watched or running thread. On this machine's 328 threads:
30.8 MiB -> 8 MiB + hot.

## Next candidate: store fold history (not changed here)

Every thread's slot stays in the store for the process lifetime (`store.rs:609`). Two parts can grow on busy hosts,
though neither does on this machine today:

- Native agent history: up to `NATIVE_AGENTS_MAX` = 256 summaries per thread (`fold.rs:161`). Each has bounded
  strings: ids up to 256 UTF-16 units, title and task up to 200, model up to 64. Worst case is about 1.5 KB per entry,
  roughly 400 KB per thread. Startup leaves it unloaded (`store.rs:2347`) and `restore_native` brings it back on
  first use (`store.rs:3175`), but it then stays. Dropping it again for idle threads would reuse that path (slot back
  to `native_loaded = false`, `Health::Unverified`).
- Read hints: one (seq, offset) per 64 lines seen (`store.rs:366`), about 16 KB per 64,000 lines before BTreeMap
  overhead.

Measure on a host with heavy subagent use before changing `goat2-thread-store`.

## Deferred: idle thread actors

Ending an idle actor (no run, no session, nothing pending) would remove the other unbounded per-thread holder.
Callers clone an actor's mailbox outside the actors lock and send after releasing it (`Host::send`,
`send_if_live`, `mod.rs:3110`). An actor that ended on its own between that clone and the send would lose the message,
and `send` would report the thread as missing. A safe version needs retry on a closed mailbox at every send
site, plus a list of the in-memory actor state that must survive (`settle_after`, `last_run_end`, `fork_holds`,
`deferred_bot_switch`, `restore_failure`). That is a separate C3 slice.

Local checks after rebasing onto `origin/goat2` `437dec85581`: `cargo test -p goat2-host-core --lib` 1279 passed,
0 failed (the 9 `live_residency` tests among them); `cargo test -p goat2-host-ws` 256 passed, 0 failed;
`cargo clippy -p goat2-host-core --tests --no-deps -- -D warnings` and the lib-only clippy clean; `cargo fmt --all --check`
clean; `pnpm check:ratchets` passes (`rust-file-lines-over-1000` 249/250; this slice adds no file over 1000 lines, its new
files are under 400); `scripts/check-discipline.ts` 0 findings; `scripts/check-layers.py` ok. Before the rebase, at
`30c5532dcf7`, 11 `terminal::tui_tests` failed at base as well (`tui_tests.rs:161`); they pass at the rebased base.

Final rebase onto `origin/goat2` `10ac3e1364c`: that tip does not compile on its own (`crates/goat2-host-peer/src/peer.rs:175`,
`MESH_CAPABILITIES` declares 52 + unix entries and lists 53 + unix, after two capability additions landed together). With a local,
uncommitted length fix the 9 `live_residency` tests pass and `cargo clippy -p goat2-host-core --tests --no-deps -- -D warnings`
is clean. The fix belongs to whoever owns that crate's capability list; this branch does not touch it.

Review: gpt-6.1-terra xhigh, round 1 REQUEST_CHANGES (P1 viewers leaving together, fixed with the sweep; P2 table
capacity, fixed), round 2 APPROVE at `69164f0a4f8`. GOAT 1 unloads idle Codex threads and clears per-thread runtime
state (`apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts:7364-7386` at `origin/dev`). It has no
per-thread broadcast ring.

NOT RUN: whole-host RSS before and after on one machine (a second `goat2-host` next to the live one breaks the
one-server-per-machine rule); size of an idle actor (task + mailbox + `Actor`); macOS / Windows runs (the change is
platform-neutral Rust).
