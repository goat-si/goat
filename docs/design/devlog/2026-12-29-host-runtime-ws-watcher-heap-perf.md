# Host Tokio Runtime, Idle Timers, File Watchers, WS Fanout & Live Heap Optimization

## Goal
Eliminate unnecessary background wakeups, persistent idle Tokio blocking threads, `notify-rs` SQLite WAL/SHM inotify storms, redundant per-subscriber WebSocket JSON serializations, and avoidable live-heap retention across `goat2-host`, `goat2-host-service`, `goat2-host-ws`, `goat2-host-kit`, `goat2-host-ports`, `goat2-host-skills`, and `goat2-host-assets`, while keeping `crates/goat2-host-core/src` at `+0L`.

## Baseline & Audit Evidence
- **Baseline commit:** `d3a821103c17ffdd03059c1f3cab91d1432fbe56` (`origin/goat2`, 2026-12-29).
- **Reported (2026-12-29 nightly audit):**
  - 4-vCPU Linux host retained ~20 persistent `tokio-rt-worker` threads (5x core count).
  - macOS host showed `stall.rs` 50 ms (20 Hz) ticker as the #1 active sample hotspot (53/190 samples), `goat2-cards-forward` waking every 200 ms (5 Hz) indefinitely, and 466 MiB live heap / 1.2M live allocations across ~2,730 threads.
  - Linux host showed `notify-rs` inotify waking 51.8 times/sec (205,814 wakeups in 1.1 h) from data-directory SQLite WAL/SHM and thread writes.
- **Inferred from reading code at `d3a821103c`:**
  - `crates/goat2-host/src/main.rs:281-285`: Tokio `Builder::new_multi_thread().enable_all()` left `thread_keep_alive = 10s` and `max_blocking_threads = 512`. Under Linux glibc futex FIFO wakeups on Tokio's blocking-pool condvar, a trickle of ~1.6 blocking/`block_in_place` calls/s rotates through ~16 parked blocking threads inside 10 s, keeping them alive indefinitely.
  - `crates/goat2-engine-api/src/fs_gate.rs:21-27,671-687` & `crates/goat2-host-ws/src/files/ws.rs:75-90`: `PROBES_IN_FLIGHT = 256` is explicitly sized as half of Tokio's default 512 blocking pool, and `files/ws` calls `probe_blocking` (which spawns a nested `spawn_blocking` + `recv_timeout(5s)`) from inside `spawn_blocking`. Aggressively capping `max_blocking_threads` to 32/64 would risk blocking-pool self-deadlock and 30 s `NOT_RESPONDING_BACKOFF` cascades.
  - `crates/goat2-host-service/src/group_feed.rs`: `GroupFeed::engines()` spawned a fresh OS thread per engine-group change with no coalescing.
  - `crates/goat2-host-ports/src/core/card_forward.rs`: `goat2-cards-forward` polled `rx.recv_timeout(200ms)` forever even when idle.
  - `crates/goat2-host-kit/src/stall.rs`: fixed 50 ms (20 Hz) `tokio::time::interval` while active/busy without idle-transition cancellation or adaptive backoff.
  - `crates/goat2-host-skills/src/skills/catalog_watch.rs`: `parent_of()` unconditionally watched the parent directory of `<dataDir>/skills` (i.e. `<dataDir>` itself, alongside `threads.sqlite-wal/-shm`, `search.sqlite-wal/-shm`, and `host.json`), waking inotify on every DB write.
  - `crates/goat2-host-assets/src/files/watch.rs`: `classify()` forwarded SQLite `-wal`/`-shm`/`-journal` events into `WatchHub`.
  - `crates/goat2-host-memory/src/memory/watcher.rs:818` *(out of scope for this lane)*: installs `RecursiveMode::Recursive` on `<dataDir>/memory/`, which on Linux places kernel inotify watches on `.index/` (`fts.sqlite-wal`), `.sync/` (`sync.sqlite-wal`), `.sessions/`, `.history/`, and `.archive/` even though userspace `is_relevant_fs_event` ignores them.
  - `crates/goat2-host-ws/src/ws/`:
    - `connection.rs`: spawned up to 8 independent `AbortOnDrop` watch/broadcast tasks per WS connection.
    - `board.rs`: `BoardHub::tick` ran a 1 s interval forever even after all watched boards dropped.
    - `thread_feed.rs`: held permanent 25 ms (`tick`) and 120 ms (`widget_tick`) intervals even with no pending buffered deltas.
    - `fanout.rs` / `outgoing.rs` / `cards_client.rs` / `cards_feed.rs` / `feeds_status.rs` / `feeds_inbox.rs`: `SharedFrame` used `Arc<String>`, never pruned dead `Weak` entries before cap, unconditionally cloned `ThreadCard` into `Built`, and did not share serialized wire frames for `BotChanged`, `BotWorkChanged`, `ProactiveChanged`, `Providers` (where each subscription also retained a full cloned `Vec<ServerProviderEntry>`), `Projects`, `Settings`, or `Usage`.
    - `feeds_status.rs` / `cards_answer.rs` / `project_pages_rollups.rs`: `CardsSeen::by_thread` accumulated every thread ID from full bootstrap answers without reclaiming entries covered by `floor`.
    - `project_pages_fold.rs` / `project_pages_archived.rs` / `streams.rs`: duplicated `Place` structs per thread, `Vec<ThreadId>` in `ArchivedFold::Held`, unpruned `machine.owned` maps, and double `Vec<u16>` allocations in `streams::text_matches_at`.

## Decisions
1. **Keep `max_blocking_threads = 512`, shorten `thread_keep_alive` to `3s` (`crates/goat2-host/src/main.rs`)**: Avoids nested `fs_gate::probe_blocking` pool starvation while raising the FIFO trickle threshold 3.3x so transient blocking bursts drain promptly.
2. **Coalesce `GroupFeed::engines` onto at most one short-lived `"goat2-group-feed"` thread with RAII `UnwindGuard` (`crates/goat2-host-service/src/group_feed.rs`)**: Caps burst thread creation to <=1 thread, exits cleanly when idle, and never wedges `worker_running` on panic.
3. **Zero-Hz idle timers (`card_forward.rs`, `stall.rs`, `board.rs`, `thread_feed.rs`)**:
   - `card_forward.rs`: blocking `rx.recv()` (0 Hz idle; exits immediately when store drops channel on shutdown).
   - `stall.rs`: adaptive cadence (`100ms -> 250ms -> 500ms`, snapping back to `100ms` on `late >= 50ms`) with pinned `sleep_until`, `biased;` `select!` prioritizing `active`/`busy` cancellation (0 trailing wakeups), and post-loop `late >= STALL_THRESHOLD` check so synchronous stalls are never dropped.
   - `board.rs`: `BoardHub::tick` exits and clears `ticker` when `watched` empties (`ticker -> watched` lock ordering; `watch()` respawns if finished).
   - `thread_feed.rs`: demand-driven `Option<Instant>` deadlines (`text_due`, `widget_due`) replacing permanent 25 ms/120 ms intervals.
4. **Precision `notify-rs` SQLite filtering (`catalog_watch.rs`, `files/watch.rs`)**:
   - `catalog_watch.rs`: suppress high-churn `<dataDir>` parent watch once `<dataDir>/skills` exists (`key.real().is_some()`), while still watching parent when missing so late root creation wakes and transitions off `<dataDir>` immediately.
   - Both `catalog_watch.rs` and `files/watch.rs`: require a dotted SQLite DB extension before `-wal`/`-shm`/`-journal` (case-insensitive) so valid hyphenated skill folders (`daily-journal`) and workspace files (`work-journal`, `pg-wal`, `ipc-shm`) are never dropped.
5. **Single-task connection pushes & shared WS fanout / heap trimming (`goat2-host-ws`)**:
   - Consolidated up to 8 per-connection push tasks into one `AbortOnDrop` `tokio::select!` task (`connection.rs`).
   - Switched `SharedFrame` to `Arc<str>`, pruned dead `Weak` entries with exact `ring.bytes` accounting, replaced `Built::card` with `CachedCard::{MatchesSource, Custom(Box<ThreadCard>)}` + borrowed serializers, extended shared serialization to bot/proactive/providers/projects/settings/usage feeds, replaced per-subscription `Vec<ServerProviderEntry>` retention with a 32-byte stamp-free SHA-256 digest (`providers_stamp_free_digest`, deleting replaced `only_check_stamps_moved`), reclaimed `CardsSeen::by_thread` via `advance_floor()`, interned `Arc<Place>`, used `Box<[ThreadId]>` + `owned` pruning in `ArchivedFold`, and removed `Vec<u16>` allocations in `streams::text_matches_at`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/de9d3268` | C3 Host Perf Lane | `goat2-host`, `goat2-host-service`, `goat2-host-ws` (excl. `feeds_fleet.rs`), `goat2-host-kit/src/stall.rs`, `goat2-host-ports/src/core/card_forward.rs`, `goat2-host-skills/src/skills/catalog_{watch,tests}.rs`, `goat2-host-assets/src/files/watch.rs` | `030b87dd6e` (initial patch), `bc2ef43c42` (C-Gate review fixes, 2026-12-29) |

## Verification Proofs
All proofs observed on this branch; final code state `bc2ef43c42b9a2b617ac2507dc4123bc3a940314` (and `030b87dd6e` for unchanged suites):
- `cargo test -p goat2-host-skills --lib catalog` (on `bc2ef43c42`) -> `ok. 13 passed; 0 failed; 1 ignored` (includes `data_dir_sqlite_wal_writes_never_wake_the_skill_watcher` and `missing_data_dir_skills_root_is_discovered_when_created_later`).
- `cargo test -p goat2-host-assets --lib files::watch` (on `bc2ef43c42`) -> `ok. 2 passed; 0 failed` (includes `classify_skips_sqlite_wal_shm_and_journal_sidecars` with `work-journal`/`pg-wal`/`ipc-shm` preservation).
- `cargo test -p goat2-host-kit --lib stall` (on `bc2ef43c42`) -> `ok. 26 passed; 0 failed` (includes `an_idle_host_never_wakes_the_ticker` and `adaptive_cadence_relaxes_when_healthy_and_snaps_back_on_delay`).
- `cargo test -p goat2-host-service --lib group_feed` (on `bc2ef43c42`) -> `ok. 3 passed; 0 failed` (includes `engines_burst_coalesces_to_latest_snapshot`).
- `cargo test -p goat2-host-ws --lib` (on `030b87dd6e`, plus `providers_tests` 4/4 and `board_tests` on `bc2ef43c42`) -> `856 passed; 0 failed; 1 ignored` across `goat2-host-ws --lib`.
- `cargo test -p goat2-host --bin goat2-host runtime_tests` (on `030b87dd6e`, `main.rs` unchanged in `bc2ef43c42`) -> `ok. 1 passed; 0 failed`.
- `cargo test -p goat2-host --lib card_order_tests` (on `030b87dd6e`, `card_forward.rs` unchanged in `bc2ef43c42`) -> `ok. 6 passed; 0 failed`.
- `cargo fmt --check` (on `bc2ef43c42`) -> exit 0.
- `cargo clippy -p goat2-host-kit -p goat2-host-skills -p goat2-host-assets -p goat2-host-service -p goat2-host-ws --tests -- -D warnings` (on `bc2ef43c42`, and full 7-crate clippy including `goat2-host-ports` & `goat2-host` on `030b87dd6e`) -> exit 0 (0 warnings).
- `node scripts/check-discipline.ts origin/goat2 HEAD` (on `bc2ef43c42`) -> `discipline: 0 finding(s)`.
- `pnpm check:parity` (on `bc2ef43c42`) -> `surface parity: 0 finding(s)`, `client parity pairs: 0 finding(s)`.
- Independent C-Gate Code Review (Round 1 -> 2 P1 + 3 P2/P3 fixed -> Round 2 on `bc2ef43c42`) -> `VERDICT: PASS`.
- `NOT RUN:` Full workspace `cargo test --workspace`, live production soak/profiling on macOS/Linux fleet hosts, `goat2-host` integration tests under `crates/goat2-host/tests/` (outside targeted `card_order_tests`), and `cargo test --release -p goat2-host-ws --lib fanout_bench -- --ignored`.

## Open Gaps
1. **Out-of-scope `notify-rs` recursive watch in `goat2-host-memory` (`P1` follow-up for memory lane):** `crates/goat2-host-memory/src/memory/watcher.rs:818` installs `RecursiveMode::Recursive` on `<dataDir>/memory/`, causing kernel inotify wakeups on `.index/fts.sqlite-wal`, `.sync/sync.sqlite-wal`, `.sessions/`, `.history/`, and `.archive/` even though userspace filters them. Follow-up lane owning `goat2-host-memory` should replace that recursive root watch with non-recursive watches on user markdown folders (excluding dot-prefixed internal directories).
2. **Non-blocking `P3` follow-up (`catalog_watch.rs`):** Add `"cards.sqlite"` / `"cards.sqlite-wal"` to `is_high_churn_data_dir` `MARKERS` alongside `"store.lock"`, `"threads.sqlite"`, `"search.sqlite"`, and `"host.json"`.
3. **Out-of-scope `WsHost::serve_card` signature (`P3` follow-up):** Local `cards_feed.rs` still clones `ThreadCard` once when calling `WsHost::serve_card(&self, card: ThreadCard)` (`crates/goat2-host-ports/src/api.rs:263`); changing it to `Cow<'_, ThreadCard>` or `&ThreadCard` when `serve_card` makes no host-derived modification would eliminate the last local clone.
