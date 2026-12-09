# 2026-12-09 Part 8 P4-03 / P4-09: remote helper install and two-machine thread lifecycle

Lane: Part 8 P4-03 + P4-09 audit and hardening. Branch `goat2_part8_p4_09_stop_cascade` from `origin/goat2`
`bc9ea28a25`. Neither ID is defined in the repository; the coordinator gave the scope: P4-03 = on-demand
helper/runtime install, P4-09 = two-machine remote thread lifecycle and recovery.

## Already landed (audit on `bc9ea28a25`)

| Item | Where | Status |
|---|---|---|
| P4-03 GOAT runtime on a new machine | `ssh_connect` runs host_prepare with this build's release feed, SHA-256 verified, then joins Pen (`docs/lanes/goat2_ssh_fleet_connect.md` rows 2.5, 2.6) | present |
| P4-03 computer-use driver | `crates/goat2-host-cua/src/cua/provision.rs`: bundled, verified cache, then opt-in HTTPS install (`GOAT2_CUA_AUTO_INSTALL`), SHA-256 before extraction | present (install opt-in) |
| P4-09 lost launch answer | keyed launches: `remote_dispatch/thread_launch.rs`, `peer_launch.rs` (in-flight table, receipts, `idempotency_mismatch`), cancel by correlation id when the answer never came (`peer_thread_ops.rs` `handle_remote_cancel`) | present |
| P4-09 restart recovery | `remote_dispatch/service.rs` `restore_watchers`, completion replay from the saved `completionSeq` (`completion.rs`), 24 h completion-wake retry | present |
| P4-09 remote stop, interrupt, cancel | `remote_control.rs` (`thread_stop_remote`, `thread_interrupt_remote`, `cancel_dispatched` with older-peer stop fallback and retries), peer cancel reaches the threads the worker started there | present |
| P4-09 `thread.interrupt` `stopCascade: true` | refused as `Unshipped::StopCascade` in the MCP pipeline, the local handler and the remote route | **gap, fixed here** |

## Slice

`thread.interrupt` with `stopCascade: true` stops the whole thread as GOAT 1 does
(v1 `apps/server/src/mcp/OrchestratorMcpService.ts:3615-3651` @ 916b5ccc1b2):

- `runId` with `stopCascade` is refused `invalid_params` ("stopCascade stops the whole thread; omit runId.") in
  `crates/goat2-host-mcp/src/mcp/call_pipeline.rs` and `mcp_thread_interrupt`.
- Local: `stop_cascade_here` (`crates/goat2-host-core/src/mcp/remote_dispatch/remote_control.rs`) cancels the thread as
  `task.cancel` does (run ended, start withdrawn) and holds its queue (`cancel_and_hold`: `Msg::StopCascade { hold }`,
  the agents view's stop, because a cancel without a named stopper does not hold a running thread's queue), then the
  same for each thread it started or launched here. Answer: `threadId`, `runId`, `status` (GOAT 1's
  `interrupt_requested` / `no_active_run`), `stopCascade: true`, `childrenStopped` (only the ones whose cancel
  succeeded) and `childrenNotStopped` when any failed.
- With `host`: `task_cancel_remote` (`remote_dispatch.cancel/1`); the owning machine authorizes the launcher and
  cancels its threads there. Its answer gains `childrenStopped` (additive). A machine without remote cancel gets the
  plain interrupt and the answer says `stopCascade: false` (v1 `ChannelRemoteWorkers.ts:2683-2700`). The peer's
  `CancelThread` now holds the queue too, as its contract says, and lists only children it stopped. An outside MCP
  client is refused `stopCascade` here and with `host`: a cancel cannot check its runtime ceiling inside the thread's
  actor as an interrupt does.
- `Unshipped::StopCascade` removed; `unwired-stub-placeholders` 38 -> 35; catalog text updated.

Not covered (P2, fix forward): threads the cascaded thread launched on a third machine are not cancelled
(local `descendants_here` and the peer's own walk are per machine); the parity scenario
`crates/goat2-parity/scenarios/remote_worker_stop_cascade` stays pending (it also needs MCP `thread.start` with
`machine`).

## Review

Terra xhigh round 1 on `3d9aa9aced`: BLOCK with three P1s (queue not held for a running thread, outside-client ceiling
checked outside the actor, child cancel failures reported as stopped) and two P2s (v1 statuses, other machines'
descendants). The P1s and the status P2 are fixed; the queue P1 has a regression assertion that failed with the hold
removed.

Round 2 on `a87e435fbf`: PASS (no P0/P1). Fix forward: remote `task.cancel` now holds a running thread's queue
(the peer's cancel contract) while local `task.cancel` still does not; `childrenStopped` also lists children that
were already idle (the peer's capability-change stop must still reach them); descendants on other machines.

## Verification

Red first: the three tests in `crates/goat2-host/tests/remote_dispatch_pen2/stop_cascade.rs` failed on the base with
`stopCascade is not available yet`, then passed. They use the in-process loopback mesh and a fake older peer; the
new waits follow card updates (no new sleeps; setup reuses the harness's bounded waits).

Fresh on the branch head (Linux):

- `cargo test -p goat2-host --test remote_dispatch_pen2 --test mcp_interrupt`: 120 + 1 passed.
- `cargo test -p goat2-host-core` lib: 1411 passed, 1 failed (an exact-answer test that now also gets
  `childrenStopped`), fixed; `--lib remote_dispatch` then 92 passed.
- `cargo test -p goat2-host-ports -p goat2-host-mcp -p goat2-host-api`: 41, 225, 186 passed.
- `cargo clippy -p goat2-host-ports -p goat2-host-api -p goat2-host-mcp -p goat2-host-core -p goat2-host --tests -- -D warnings`: clean.
- `cargo fmt --all --check`, `pnpm check:ratchets` (`unwired-stub-placeholders` 35/35, `host-core-src-lines`
  159241/159252, `prompt-budget` within its ceiling), `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- The queue-hold assertions failed with the hold turned off (`hold: false`) and pass with it.

NOT RUN: `cargo test --workspace`; macOS and Windows; a live two-machine Pen 2 run (the tests use the in-process
loopback mesh); a test for the outside-client refusal (no outside-client fixture in this harness); full CI.

