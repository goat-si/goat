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

## Decisions (plan)
- U1 `process_gone`: zombie state from the kernel: Linux `/proc/<pid>/stat` state, macOS
  `proc_pidinfo(PROC_PIDTBSDINFO).pbi_status == SZOMB`; other unix keeps `ps`.
- U2 group RSS snapshot moves to `goat2-host-service` (`process_identity`): Linux `/proc/*/stat`
  pgrp and rss pages, macOS `proc_listallpids` + `PROC_PIDTBSDINFO` pgid + `PROC_PIDTASKINFO`
  resident size. host-core calls it and loses its `/bin/ps` code.
- U3 card flusher: `goat2-thread-store` `Store::set_flush_waker` registers a callback the store calls
  when something waits for `flush` (an append, a slot marked stale, a slot still stale or poisoned
  after a flush, and once at registration). `ThreadStore::set_flush_waker` forwards it (default:
  false, the flusher keeps its 500 ms tick). The host flusher waits on a `Notify`, then 500 ms of
  batching, then flushes: in-run batching and the retry of a failed cache write are unchanged.
- U4 bot attention writer: `mark_dirty` sets the flag and wakes the writer; the writer parks on it.
- U5 the auto-settle sweep's first pass waits a start-up grace (30 s) after `Host::start`; it still
  runs once per start, then every `auto_settle_sweep`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p4b-host-idle-0hz | P4-B follow-up lane | this slice | see PR |

## Verification Proofs
(filled during C)

## Open Gaps
- Bot alerts settle timer (2 s) and bot waits poll (5 s) keep their timers.
- Engine crates' own `/bin/ps` group probes (`goat2-engine-*/src/process.rs`) are out of this slice.
