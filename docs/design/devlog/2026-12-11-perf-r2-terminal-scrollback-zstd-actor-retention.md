# Perf-R2 · Idle and ended terminals compress their scrollback; idle actors leave after 60 s

Base `origin/goat2` `05487db1df`. Class C3 (terminal service internals across `goat2-host-terminal`,
`goat2-contracts` limits, `goat2-host-kit` idle policy). No wire change, no new crate in `Cargo.lock`.

## Goal

A terminal nobody watches, or one that has ended, stops holding up to 8 MiB of raw scrollback in host memory.
Streams, MCP reads and reconnects see exactly the bytes and positions they saw before. An idle thread actor
whose engine was already stopped leaves host memory after one minute instead of ten.

## Baseline & audit (read on `05487db1df`)

- Every attach keeps one `BoundedHistory` (`crates/goat2-host-terminal/src/terminal/history.rs`): a raw
  `VecDeque<u8>` of up to `DEFAULT_HISTORY_BYTE_LIMIT` (8 MiB) and 5,000 lines, for live, unwatched and ended
  terminals alike. The registry keeps up to `KEEP_ENDED` = 32 ended attaches readable
  (`terminal/service.rs`), so ended terminals alone could pin about 256 MiB.
- Subscriptions were not counted anywhere: a stream holds an `AttachHandle` and a broadcast receiver
  (`crates/goat2-host-ports/src/terminal/ws/output.rs` `stream`), and nothing ran when the last one went.
- `ACTOR_IDLE_RETENTION_SECS` = 600 (`crates/goat2-contracts/src/limits.rs`), read by
  `goat2_host_kit::idle_reclaim::ACTOR_IDLE_RETENTION` and wired into `HostOptions`
  (`crates/goat2-host-core/src/core/host_options.rs`). The actor only applies it after its idle engine
  was stopped (`core/actor/session.rs` `evict`).
- zstd is already pinned per crate as `zstd = "0.13"` (host-store, thread-store, host-ws, control), with no
  workspace entry; the terminal crate takes the same pin.

## Design

History (`terminal/history.rs`):

- `HistoryBuffer::Resident(VecDeque<u8>) | Suspended { compressed, raw_len }`; `line_breaks`,
  `end_position`, `sequence_state` and `pending_continuations` stay outside the enum, unchanged.
- `suspend()` skips below 16 KiB (`SUSPEND_MIN_BYTES`) or when already suspended, compresses with
  `zstd::bulk::compress(.., 1)`, and installs only if the frame is at most 75% of the bytes; the old buffer
  is dropped on install. An incompressible revision is remembered so it is not copied and retried.
- The service needs to compress off its lock, so `suspend()` is built from `snapshot_for_suspend()` (copy),
  `SuspendTicket::compress()` and `install_suspended()`, which refuses a frame whose revision is stale
  (output arrived during compression).
- `ensure_resident()` runs at the start of `append`, `read` and `value` (they take `&mut self` now).
  Decode is `zstd::bulk::decompress(frame, raw_len)`: the capacity caps output, and anything other than exactly
  `raw_len` bytes fails closed. The buffer is emptied, positions are kept so readers see `gap`, and a
  warning is logged. No panic.

Service (`terminal/service/suspend.rs`, `service.rs`, `service/attach.rs`, `service/io.rs`):

- `AttachHandle` wraps a `Viewer`: each subscription (with its clones) counts once in
  `AttachedState.suspend.viewers`; its drop at zero restarts the idle time and arms the timer.
- The timer is armed (one task per attach, at most) when the last viewer leaves, when output reaches a terminal
  with no viewers, when the terminal ends, or when a read wakes a suspended buffer. It ends (disarms) when the
  buffer is suspended, someone watches again, or the buffer is too small/incompressible, so no timer runs at
  rest. Arming and disarming happen under the state lock, so a wake cannot slip between a timer's last check
  and its exit. The task holds only a `Weak` while it sleeps.
- Due time = last activity + delay × (1 ± up to 15%). Idle delay `TERMINAL_HISTORY_IDLE_SUSPEND_SECS` = 60 with
  no viewers; ended `TERMINAL_HISTORY_EXITED_SUSPEND_SECS` = 5, watched or not (its output is final).
  `GOAT2_TERMINAL_IDLE_SUSPEND_SECS` overrides the idle delay (held to a day; `0` turns both off; the ended
  delay never exceeds the idle one).
- Pacing: one compression at a time per service (`tokio::sync::Mutex` pacer), the copy taken under the state
  lock, the compression on `spawn_blocking`, then a 25 ms pause before the next terminal's turn.
- Wire protocol, `TerminalRead`/`HistoryRead`, cursors and epochs are unchanged.

Actors: `ACTOR_IDLE_RETENTION_SECS` 600 -> 60.

## Verification (observed on the final branch head, mac-studio, dev profile, so C code in zstd-sys runs unoptimized)

RED first:

- The new history tests compiled against the base `history.rs` fail with 25 errors (no `suspend`,
  `is_suspended`, `resident_bytes`, `snapshot_for_suspend`, `HistoryBuffer`).
- With arming disabled (`arm_suspend` returning at once), the three service tests fail at their suspension wait;
  with the pacer pause set to 0 the pacing test fails (`10.8ms between compressions`). Both restored.

Measured (`cargo test -p goat2-host-terminal --lib -- --nocapture`):

| Measure | Result |
|---|---|
| 8 MiB synthetic ANSI log (colored timestamps, levels, paths, ✓) | 8,388,608 B -> 538,332 B, **15.6x**, compress 30.9 ms |
| Wake: decode of that frame; decode + full 8 MiB read | 19.1 ms; 48.3 ms |
| Re-attach of a suspended 211 KB terminal (subscribe incl. fake-core round trip) | 1.6 ms |
| Ended terminal (shipped 5 s default, jitter ±15%) | suspended 5.04 s after it ended |
| Pacer, 4 terminals due together (150 ms idle) | every gap between compressions >= 25 ms |

The same test in a release build (`cargo test --release -p goat2-host-terminal --lib -- an_8_mib --nocapture`):
compress **6.3 ms**, decode (wake) **2.5 ms**, decode + full 8 MiB read **3.5 ms**, ratio 15.6x.

Tests:

- `history.rs`: 8 MiB ratio and exact reads (`gap`, `retained_start`, split UTF-8 across appends); a randomized
  differential test (3 limit pairs × 400 steps of ANSI/UTF-8 fragments, cuts at any byte, a clear, suspend
  before every read) comparing a suspended history with a resident twin on every observable including
  `sequence_state` and `pending_continuations`; small/incompressible histories stay resident; a stale frame
  is not installed; flipped, truncated, over-long ("expansion") and short frames fail closed.
- `terminal/tests.rs`: unwatched terminal stays resident while watched, suspends after its idle time (not
  before 85% of it), re-attach returns the identical read, new output wakes and lands after the old bytes,
  and it suspends again; ended terminal suspends at 5 s while still watched and its last output stays
  readable; four idle terminals take turns with >= 25 ms between compressions.
- `service/suspend.rs`: defaults (60 s / 5 s), override, `0` off, huge value held to a day; jitter within ±15%.

Gates on the final tree:

- `cargo fmt --all --check`: ok.
- `cargo clippy -p goat2-contracts -p goat2-host-terminal -p goat2-host-kit --all-targets -- -D warnings`: ok.
- `cargo check --workspace --locked --all-targets`: ok.
- `cargo test -p goat2-host-terminal -p goat2-host-kit -p goat2-contracts`: 1,079 passed, 0 failed, 2 ignored (need a real hc or a live machine).
- `cargo test -p goat2-host-core --lib -- idle_reclaim terminal`: 36 passed, 1 ignored (needs a real hc).
- `cargo test -p goat2-host-ports --lib -- terminal`: 15 passed.
- `python3 scripts/check-layers.py --manifests`: ok, 52 crates, 0 violations (the brief's
  `scripts/check-layers.mjs` does not exist; this is the repository's layer check).
- `pnpm check:ratchets`: ok (exit 0). `pnpm check:parity`: 0 findings. `node scripts/check-discipline.ts 05487db1df HEAD`: 0 findings.

NOT RUN: full `cargo test --workspace` and the Windows/Linux cross-check (CI fast gate covers changed crates);
a live-app memory profile of a real 8 MiB terminal over a day.

## Review (Codex `gpt-6.1-terra`, reasoning effort high, on `232c40205f`)

Verdict: no P0/P1. Three P2s, all fixed before the PR opened:

1. An unwatched terminal that ended while its timer slept toward the 60 s idle time waited out that
   deadline. Each attach now has a `Notify` that the end fires (`Attached::ended_arm`), and the sleeping timer
   wakes and takes the 5 s ended time. Test
   `an_unwatched_terminal_that_ends_suspends_on_its_ended_time_not_its_idle_time` failed before the fix (5 s
   wait expired) and passes after.
2. A viewer that subscribed during a compression read the resident buffer without changing its revision, so
   the frame was installed while the terminal was watched. The timer now re-checks, under the lock, that the
   terminal is still due (no viewer, no newer activity) before installing. Test
   `a_viewer_that_arrives_during_a_compression_keeps_the_buffer_resident` (a test-only gate holds the
   compression between copy and install) failed before the fix and passes after. A compression task that
   failed (a `JoinError`) no longer re-arms at once, so it cannot loop.
3. Timing assertions that could fail on a loaded machine: the "not yet suspended at 80%" and "not yet at 4 s"
   checks are replaced by lower bounds measured from before the triggering event, and the pacing test waits
   for all four compression records before comparing gaps.

Repeat proof of the five service tests: 20 of 20 runs passed with `RUST_TEST_THREADS=4` and 4 busy loops
on a 16-core machine (the fake core is in-process; no child process is involved).

## Limits

- The default history keeps 5,000 lines, so ordinary line-based output reaches 8 MiB only with long lines
  (progress bars, TUI redraws); the saving per terminal scales with what it holds.
- A wake decodes under the attach's state lock (milliseconds for 8 MiB); that is the price of transparent reads.
- An idle terminal that keeps printing (a dev server logging every few seconds) never reaches its idle time.

