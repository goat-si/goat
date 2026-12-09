# Host idle 0 Hz follow-ups: no `ps` in process checks, parked card flusher, deferred start sweep (Part 4 P4-B)

## Goal
Close the P4-B open gaps left by #4719 and #4815 with surgical changes (`crates/goat2-host-core/src`
net production lines <= 0): no `/bin/ps` child in the host's process checks, the card flusher and
the bot attention writer at 0 Hz while nothing waits to be written, and no full card-index scan at
host start.

## Baseline & Audit Evidence
Baseline `origin/goat2` 32c2eb4c6e (2026-12-09), read at that commit:

- `process_identity` is already native (P4-B #4719). `host_process::process_gone`
  (`crates/goat2-host-service/src/host_process.rs`) still runs `ps -o stat=` for every live pid to
  tell a zombie; `record_gone` -> `process_gone_since` reaches it when a host start, stop or update
  checks a `host.json` record.
- The engine memory sampler (`crates/goat2-host-core/src/core/host_maintenance.rs`
  `read_os_group_rss_snapshot`) spawns `/bin/ps -A -o pgid=,rss=` on every sample tick while engine
  sessions exist.
- `StallRecorder` is gated already (runs or commands > 0, tests `an_idle_host_never_wakes_the_ticker`,
  `a_command_in_flight_wakes_the_ticker_without_runs`); nothing to change.
- Idle wakers: `Host::spawn_flusher` ticks every 500 ms for the life of the host and each tick walks
  every thread slot (`goat2-thread-store` `Store::flush`) and the index maintenance check;
  `bot/attention.rs` writer ticks every 500 ms although it has a `dirty` flag.
- Start-up scans: `thread_actions::timers::sweep_loop` runs the auto-settle sweep at t=0 (delete
  receipt prune, artifact thread detach, a pass over every card), right when the first clients load
  their snapshots. Every other maintenance loop already waits one period (`interval_after`,
  `interval_at`) or is event driven; the pending-upload sweep keeps its t=0 run on purpose (#4719).

## Decisions
- U1 `process_gone`: zombie state from the kernel: Linux `/proc/<pid>/stat` state, macOS
  `sysctl(KERN_PROC_PID)` `kp_proc.p_stat == SZOMB` (what adv_cmds `ps` reads; libc has no Darwin
  `kinfo_proc`, so the LP64 size 648 and the `p_stat` offset 36 are spelled out). The plan's
  `proc_pidinfo(PROC_PIDTBSDINFO)` failed on macOS 26.6: it refuses a zombie (caught by
  `server::stop_tests::process_gone_tells_a_live_process_from_an_exited_one` on the Mac). A state
  that cannot be read falls back to `kill(pid, 0)`: ESRCH is gone, anything else `None` (A-Gate P2,
  as a failed `ps` was). Other unix keeps `ps`.
- U2 group RSS snapshot moves to `goat2-host-service` (`host_process::group_rss_snapshot`): Linux
  `/proc/<pid>/stat` pgrp plus `/proc/<pid>/status` `VmRSS` (procps 4 reads VmRSS; the `stat` rss
  field is the kernel's approximate per-CPU count, 1880 kB against 2056 kB for one `sleep`), macOS `proc_listallpids` + `PROC_PIDTBSDINFO` pgid + `PROC_PIDTASKINFO`
  resident size. host-core calls it and loses its `/bin/ps` code.
- U3 card flusher: `goat2-thread-store` `Store::set_flush_waker` registers a callback the store calls
  when something waits for `flush` (an append, a slot marked stale, a log write that poisons a
  thread, a slot still stale or poisoned after a flush, a create and a launched-by backfill, whose
  index rows count toward maintenance, and once at registration). `ThreadStore::set_flush_waker` forwards it (default:
  false, the flusher keeps its 500 ms tick). The host flusher waits on a `Notify`, then 500 ms of
  batching, then flushes: in-run batching and the retry of a failed cache write are unchanged.
- U4 bot attention writer: `mark_dirty` sets the flag and wakes the writer; the writer parks on it.
- U5 the auto-settle sweep's first pass waits a start-up grace (30 s) after `Host::start`; it still
  runs once per start, then every `auto_settle_sweep`. Snooze wakes do not use it (`wake_loop`).
- A-Gate (codex xai/grok-4.7 xhigh): PASS, no P0/P1; P2s fixed forward as above.
- C-Gate (codex xai/grok-4.7 xhigh, on aefa42c854): PASS, no P0/P1. P2 fixed forward: the
  `sync_log` poison path (`store/create.rs`) wakes the flusher too. P3 left: no direct unit test for
  the zombie and reaped branches beyond the existing `goat2-host` server stop test.
- `crates/goat2-host-core/src` production lines: net -16 (43 added, 59 deleted).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p4b-host-idle-0hz | P4-B follow-up lane | this slice | see PR |

## Verification Proofs
Red first (each failed on this branch before its fix, then passed):
- `cargo test -p goat2-thread-store --test flush_waker` with `write.rs` reverted to base: both tests
  failed (`left: 1, right: 2`: no wake for a batched card; no wake to retry a failed cache write).
- `cargo test -p goat2-host-service --lib -- liveness_checks` with the `ps -o stat=` probe restored:
  `process_gone spawned a child`, `left: Err(Timeout)` (it waited for the spawn lock).
- `the_native_group_rss_is_what_ps_adds_up` failed with the `stat` rss field, passes with VmRSS.

Linux (cc-03, RUST_TEST_THREADS=4): `goat2-thread-store` all targets, `goat2-host-service --lib`
608 passed, `goat2-host-store --lib` 75, `goat2-host-search --lib` 79, `goat2-host-core --lib --
attention timers memory flush` 42, `goat2-host --lib -- process_gone server` 35, `goat2-host --test
thread_actions` 53, `--test memory_sampler_perf` 2, `--test core_behaviour` 310, `--test serve_first`
2: all passed. `cargo clippy --locked --no-deps -p goat2-thread-store -p goat2-host-store -p
goat2-host-search -p goat2-host-service -p goat2-host-core --all-targets -- -D warnings` clean;
`cargo fmt --all --check`; `cargo check --workspace --all-targets --locked`; `pnpm check:ratchets`
(host-core-src-lines 159025 / 159252); `python3 scripts/v1-lift.py --check` 0 problems;
`node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

macOS 26.6.2 (a lane Mac, review worktree, head 844bbac171): `goat2-host --lib -- process_gone server`
38 passed, 3 of 3 runs; `goat2-host-service --lib -- process_identity` 5 passed; `goat2-thread-store
--test flush_waker` 2 passed; clippy `-D warnings` on goat2-host-service and goat2-thread-store clean.

NOT RUN: Windows build (the changed code is cfg-gated to macOS/Linux; `locked_output` is now
`cfg(all(unix, not(target_os = "linux")))`); the full `goat2-host-core` and `goat2-host` suites; an
idle-host wakeup count on a packaged app.

## Open Gaps
- Bot alerts settle timer (2 s) and bot waits poll (5 s) keep their timers.
- Engine crates' own `/bin/ps` group probes (`goat2-engine-*/src/process.rs`) are out of this slice.
