# Host event-loop stalls, encoder memory and relay chatter

## Goal

A busy host keeps its async runtime responsive (event-loop stalls under 20 ms instead of hundreds of
milliseconds), does not hold tens of MiB of zstd encoder state per runtime thread or per-thread map
entries forever, and a 20-peer mesh stops resending whole host statuses and whole live-heads digests
every few seconds. Class: C4 (wire fields on the peer mux protocol, persisted-log compaction moved to
another thread, one new dependency edge on an existing workspace crate).

## Baseline & Audit Evidence

Baseline: `goat2` at `534cb24f`, 2026-12-18. All findings below inferred from reading the code at that
commit.

- `crates/goat2-thread-store/src/store/recovery_append.rs:27-30,69-72,171-174`: `append`,
  `append_at` and `append_recovery_decided` ran `Store::compact` inline after releasing the slot lock,
  still on the caller's thread: zstd of everything before the checkpoint, the hot-file rewrite and its
  syncs (`crates/goat2-thread-store/src/store/compact.rs:42-158`). The host calls `append` from async
  tasks.
- `crates/goat2-host-ws/src/http_wire.rs:74,102`: the snapshot middleware ran SHA-256 and zstd level 5
  over bodies up to 64 MiB on the async worker.
- `crates/goat2-host-kit/src/stall.rs:127-159`: `StallRecorder::record`, called by the event-loop
  ticker task and actor handlers, wrote and rotated `stalls.ndjson` synchronously, with a stat of the
  rotated file on every record.
- `crates/goat2-host-ws/src/ws/client_compression.rs:244-281`: two `thread_local!` zstd compressors
  (raw and dictionary) per thread that ever compressed a frame, with `window_log(23)`, never released.
- `crates/goat2-host-core/src/core/host_threads.rs:14-22,165-171`: the `fences` map and the tracked
  task handles only grew; `crates/goat2-host-store/src/store/mod.rs:514-521`: one write-lock entry per
  thread ever written, never removed (documented as such).
- `crates/goat2-host-ports/src/ws/peer.rs:38-62`: every host status (each peer asks every 15 s)
  cloned every card to count four integers.
- `crates/goat2-host-mesh/src/pen_links/tasks.rs:161-195`: linked machines polled every 15 s for
  the full `PeerHostStatus`; `crates/goat2-host-mesh/src/pen_links/live_heads.rs:157-231`: a changed
  live heads hash (every 30 s activity bucket of a running thread) pulled the whole digest although
  `LiveHeadTracker` already produced a `LiveHeadDelta` for each change.

## Decisions

- Compaction is still planned under the slot lock exactly as before; only the run moves to a
  per-store worker thread (`compact_queue.rs`). `Slot::compacting` already refuses a second plan, so
  the queue holds at most one plan per thread. A queued plan that has not started is taken back by a
  delete, a held read or a recovery check instead of making them wait behind other threads'
  compactions. Stores without a worker (tools, the store's own tests, cold storage) keep compacting
  inline. The worker holds only a `Weak<Store>` between plans, so dropping the host's store ends it.
  Host shutdown calls `ThreadStore::stop_background_work` before the final flush: queued plans are
  dropped (planned again at the thread's next checkpoint), a running one is waited for (up to 30 s),
  so no compaction keeps the store, and its data folder lock, past the host. A compaction that
  panics poisons its thread until a reopen reconciles the folder, as a failed swap does.
- Snapshot bodies of 64 KiB and more go through `spawn_blocking`; smaller ones stay in place (a
  hop costs more than hashing them). If the blocking task cannot finish (runtime shutting down) the
  optional step is skipped, as an encoder error already was.
- The stall recorder starts one writer thread per recorder on its first record, fed by a bounded
  queue of 1024 lines; when full, records are counted (`dropped_records`) and still kept in memory
  for host pressure. `flush()` lets readers wait; its 5 s deadline covers both queueing behind a
  full queue and the writer's answer, and a timeout is returned as an error.
- Two process-wide encoder pools (raw and dictionary) keep at most 4 idle contexts each. Every frame
  uses the smallest window log that covers it (17 to 23), and a context used for a frame over 512 KiB
  is dropped after use. The frame format and decoder limits are unchanged.
- Map pruning uses the reference count under the map lock: a handle is only created under that lock,
  so an entry with a count of one has no holder or waiter. Write-lock entries go with their last
  handle (each handle is released under the map lock, so two last handles dropped at once never
  both keep the entry); fences are swept when the map doubles past 64 and on `forget_thread`;
  finished task handles
  are dropped as the list doubles, and tracking numbers are kept for the test helpers.
- Card status counts are kept in the thread store's card map and move with every insert, remove and
  clear. `ThreadStore::card_status_counts` walks `cards()` by default, so test stores keep working.
- The peer mux protocol gains optional fields only. `peer_status_hash` covers the slow-changing part
  of a status (capabilities, providers, provider routes, update state). A matching `ifStatusHash` gets
  `statusUnchanged` and the status without that part; the hub completes it from its held copy, and
  asks again in full if the held copy changed meanwhile. Older hosts ignore the field and answer in
  full. The mux types moved to `crates/goat2-host-peer/src/peer_mux.rs` (re-exported from `peer.rs`)
  so `peer.rs` stays under 1000 lines. `goat2-host-peer` gains a `sha2` dependency edge (already a
  workspace crate; one line in `Cargo.lock`).
- A linked machine's status monitor slows to 45 s after 2 quiet statuses in a row and to 60 s after
  4 (quiet: same hash, thread counts and live heads, nothing running or waiting), unless someone has
  the machine in focus; putting it in focus wakes the wait, so the next status comes at most 15 s
  after the last one. Unlinked probes and their 45 s liveness window are unchanged. The hub merges
  an unchanged status only when the answer echoes the hash it sent and its held copy still has
  that hash; otherwise it asks again in full.
- `LiveHeadTracker` keeps its last 32 deltas. A hub that holds a version of the same store epoch
  names it (`liveHeadsSince`) on mux pulls and applies the deltas; a delta that does not apply makes
  it pull the whole digest at once. A batch applies as one change (`LiveHeadDirectory::apply_deltas`
  stages it and commits only when every delta applies). The one-shot `/mesh/live_heads` stream still
  sends the digest.
- Independent review (round 1, read-only): 0 P0, 4 P1 (the lock kept by a running compaction at
  shutdown, the write-lock drop race, focus not waking the slowed monitor, an unbounded flush) and
  P2s (worker start race, partial delta batches and pull counting, no check of the answered status
  hash, hidden worker failures, three weak tests). All were fixed in the follow-up commit with tests.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/opt-13-host-stalls-rss-relay` | host performance lane | this entry | see the PR (2026-12-18) |

## Verification Proofs

Fail-first (each new test run against the old behaviour first, then against the change):

- `cargo test -p goat2-thread-store --test background_compaction` with an inline-compaction stub:
  2 of 5 failed (the append did not return while its compaction was paused; no queued plan to take
  back). With the queue: 5 passed.
- `cargo test -p goat2-host-kit --lib stall` with the synchronous writer: `record_never_waits_for_the_log_file`
  failed. With the writer thread: 14 passed.
- `cargo test -p goat2-host-ports --lib peer_counts` with the old loop: failed (1 full card copy per
  status). With kept counts: passed.
- `cargo test -p goat2-host-ws --lib http_wire::tests::large_snapshot` before the offload: failed (the
  256 KiB body was hashed and compressed on the async worker). `cargo test -p goat2-host-ws --test
  client_compression_pool` before the pool: failed (24 idle threads held 48 zstd contexts).
- Not fail-first by construction (new API or accessors): `card_status_counts` in
  `goat2-thread-store`, the write-lock and fence/task pruning tests, the mux wire tests, the tracker's
  `deltas_since` test and the hub's quiet-poll tests.

Suites (observed 2026-12-18; source as of `027c189d` unless noted, the later commits change only test comments and
lock-poison recovery, re-tested below):

- `cargo test --locked -j 2 --no-fail-fast -p goat2-thread-store -p goat2-host-kit -p goat2-host-store -p
  goat2-host-peer -p goat2-mesh -p goat2-host-ports -p goat2-host-mesh -p goat2-host-search -p goat2-host-core -p
  goat2-host-ws`: 78 test binaries, 0 failed, exit 0 (host-core 652, host-ws 526, host-ports 394, host-mesh 339,
  host-kit 302, mesh 228, host-store 123, host-search 116, thread-store 95 unit plus every integration test,
  host-peer 85; `wire_budget`, `client_compression_pool`, `background_compaction`, `card_status_counts` included).
- `cargo test --locked -j 2 -p goat2-host --test live_heads_fleet --test provider_switch`: 1 + 20 passed. The hub
  test now also asserts that the mux pull was answered with deltas and that the unchanged status was completed.
  The machine's `cc` is clang, which picks a GCC folder without `libstdc++.so`; the run used
  `LIBRARY_PATH=/usr/lib/gcc/x86_64-linux-gnu/13` for linking only.
- The paused-time status monitor tests, 20 repeated runs: 0 failures.
- `cargo clippy --locked --all-targets -- -D warnings` (workspace): exit 0.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `python3
  scripts/check-layers.py --manifests`: ok, 74 crates, 0 violations. `git diff --check`: clean.
  `node scripts/check-discipline.ts 534cb24f HEAD`: 0 findings.
- Rust ratchets checked by hand: no changed file newly passes 1000 lines; the change adds no production
  `.unwrap()` or `.expect(` outside `#[cfg(test)]`.

NOT RUN: `pnpm check:ratchets` (this clone has no `node_modules`; the Rust ratchets were checked by hand as above).
NOT RUN: a load measurement of event-loop delay, RSS and relay bytes on a real busy host (see Open Gaps).

## Open Gaps

- Review P2 (fix forward): a reconnect that happens entirely while a quiet status monitor sleeps keeps its old
  periodic deadline; the connect itself fetches the status at once, so only the next periodic poll is late.
  Next step: wake the monitor on a connect generation change.
- Review P3: a timed-out pause barrier in `tests/background_compaction.rs` leaves a detached waiter thread.
- The 420 ms to under 20 ms `eventLoopDelayMs` figure and the RSS and bandwidth figures in the brief
  were not re-measured on a loaded host here; the change removes the blocking work the audit found, and
  the tests prove where that work now runs. Next step: a stall and RSS capture on a busy Mac host after
  merge.
