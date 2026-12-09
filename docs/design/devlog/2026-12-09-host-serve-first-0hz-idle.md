# Host serve-first startup and 0 Hz idle (Part 4 Wave 1, P4-B)

## Goal
The Rust host answers `/health` and snapshot reads as soon as its store is open (`ListenerReady`),
while restart recovery runs behind a fail-closed barrier (`OperationalReady`): no queued run starts
and no UI or MCP command runs until recovery finished, and a recovery that fails keeps both closed.
Startup and engine-group writes no longer spawn `/bin/ps`, and an idle host neither wakes the stall
ticker nor scans at t=0.

## Baseline & Audit Evidence
Baseline `origin/goat2` fb44541de7 (2026-12-09). Observed by reading code at that commit:

- `crates/goat2-host/src/server.rs` `start_inner` ran CUA driver resolution, the search catch-up and
  the whole of `Host::start` (settle, bots, dedupe rebuild, receipts, every maintenance spawn)
  before the axum server task was spawned; a recovery error ended `start()` with `Err`.
- `process_identity` (server.rs and `crates/goat2-host-service/src/host_process.rs`) spawned
  `ps -o lstart= -o comm=` at every start and for every engine-group snapshot.
- `StallRecorder::spawn_ticker` (`crates/goat2-host-kit/src/stall.rs`) woke every 50 ms for the life
  of the host; the stray scan, `pr_watch` and `pr_sync` sweeps used `tokio::time::interval`, whose
  first tick fires at once.
- A UI resend arriving before `rebuild_dedupe` was accepted as a new input (observed in the red run
  below), so serving earlier without a barrier would run a turn twice.

## Decisions
- The barrier (`goat2_host_kit::startup::StartupBarrier`) lives on the existing `Scheduler`
  (`host-core-inner-fields` is at its ceiling) and holds the scheduler's own `AdmissionHold`; the
  command gate sits in `commands::handle_for_connection`, the one entry for WS, phone, peer and MCP
  commands. Internal recovery wakes use `commands::ask` and never wait on it.
- A barrier starts `Operational`; only the server calls `begin`, so hosts that never recover
  (tests, parity replays) behave as before.
- `settle_and_resume` is split into `settle_interrupted_runs` (inside recovery) and
  `resume_queued_runs` (after the barrier opens).
- A failed recovery keeps the listener up with `/health` `startup.phase = failed`; the old code
  exited instead. `Running::shutdown` waits for an in-flight recovery so it is never cut halfway.
- Native identity is byte-identical to `ps` (macOS: `proc_pidinfo` start time, `KERN_PROCARGS2`
  `argv[0]`, 28-wide lstart column, `(p_comm)` fallback; Linux: `/proc/<pid>/stat` comm and start
  tick plus `btime`, 24-wide column), so `host.json` records of older hosts still match. Other
  platforms return `None` as Windows always did.
- The pending-upload sweep keeps its t=0 run: its first sweep settles draft bindings of any age,
  which is only safe before this process has drafts.
- The stall ticker runs while the host has admitted runs; a stall while idle delays no run.
- Reads that depend on what recovery loads wait for it on the WebSocket: `client_settings_get`
  (main bot), `query_usage` (usage ledger) and the bot section of a cards answer, after the card
  frames, so `cards_caught_up` follows the bots (`WsHost::wait_operational`). Card frames, thread
  pages and `/health` never wait.
- Review round 1 (independent, read-only): no P0/P1. Fixed forward: the search catch-up now runs
  before `Host::start` so no command searches a stale index; queued restart runs are ticked before
  the barrier opens and the admission hold drops before commands are let on.
- Control-plane start stays before the listener: disabled returns at once, enabled opens only its
  local Raft log (network sync was already in the background).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part4_p4b_host_serve_first_0hz_idle | P4-B lane | this slice | see PR |

## Verification Proofs
Red first (each observed on this branch before the fix, then green):
- (d) `cargo test -p goat2-host-kit --lib -- an_idle_host_never_wakes_the_ticker` with the ticker
  ungated: `idle: no ticker wake-ups` failed; gated: passes (paused clock, 0 ticks idle).
- (c) `cargo test -p goat2-host-service --lib -- process_identity` with the `ps` reader:
  `reading_an_identity_never_waits_for_the_spawn_lock` failed with `Err(Timeout)`; native: 3/3 pass
  on macOS and on Linux (procps-ng 4.0.4).
- (a) `cargo test -p goat2-host --test serve_first` on base production code: the second
  `start()` returned `Err("startup: io: File exists (os error 17)")`; on the branch both tests pass.
- (b) `cargo test -p goat2-host --test core_behaviour -- startup_barrier` without the command gate:
  the resend was answered before recovery with a new input id (`deduped: None`), and after a failed
  recovery the write was accepted; with the gate both pass.

Gates: `cargo fmt --all --check`; `cargo clippy -p goat2-host -p goat2-host-core -p goat2-host-kit
-p goat2-host-service -p goat2-host-cua --all-targets --locked -- -D warnings` (macOS; Linux for
host-service and host-kit); `pnpm check:ratchets` (host-core-src-lines at its ceiling,
goat2-host-src-lines one under); `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

Full suites (`cargo test --locked --no-fail-fast -p goat2-host-kit -p goat2-host-service -p
goat2-host-cua -p goat2-host-core -p goat2-host`, a Mac build machine, open-file limit raised): 4357
passed, 6 failed on the review-round-1 head. Two were real (`client_settings_ws`,
`end_to_end`: settings and bots read before recovery) and are fixed by the WebSocket waits above;
one needs Go on PATH (`seam_contracts`); three passed when rerun alone (`worktree_restore`
restore-from-branch, host-core external mailbox stress, host-service SSH upgrade).

## Open Gaps
- Other idle wakers remain and are out of this slice: the card flusher (500 ms), the bot attention
  writer (500 ms), bot alerts (2 s) and bot waits (5 s). Each needs a dirty signal before it can sleep.
