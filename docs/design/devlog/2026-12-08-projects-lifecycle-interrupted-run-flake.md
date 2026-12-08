# projects_lifecycle interrupted-run flake

## Goal
Full CI `48173328961` `Rust tests (host-it-3-of-3)` failed only on
`run_as_check_in_shared_checkout_runs_without_worktree_env_and_timeout_kills_child`
(`crates/goat2-host/tests/projects_lifecycle.rs`, "timed out waiting for run to finish on t-interrupted-run").
Done means the test is deterministic under load, with no change in host behaviour.

## Baseline & Audit Evidence
Baseline `origin/goat2` `b733e1df14` (2026-12-08).

- Observed: the original test failed 14 of 14 runs with `RUST_TEST_THREADS=4` and a busy loop on every core.
- Observed (debug dump on timeout): the run had finished (`latest_run_completed_at` set, outcome
  `StoppedByPerson`, reason `stopped`), but `card.status` was `Queued`, so the wait for `Idle` never ended.
- Inferred from code: the test sent `stop_thread` as soon as `run.started` was on disk. Since #4525
  (`b89d634535`) the host answers Stop during the pre-run checkpoint in `begin_run`, so the start ends
  before the engine sees it, `InputDelivered` is `Declined`, the input stays queued under the hold, and
  `refresh_status` (`crates/goat2-thread-store/src/fold.rs`) reports `Queued`.
- #4659 (`5acbedd15f`) is not involved: `StopThread` calls `stop_thread(hold: true)`, so the new
  `if hold` in `stop.rs` behaves as before.

## Decisions
- The fix is test-only. Keeping a stopped, never-started input queued under the hold is the intended host
  behaviour (`crates/goat2-host-core/src/core/actor/stop.rs`, citing v1 `ChildNeedsStop.ts`).
- Case 3a stops only after `FakeEngine::active_turn` shows that the engine took the turn. Case 3b holds the
  turn start inside the engine and stops it. It asserts `StoppedByPerson`, `Queued`, one cancelled start,
  that the observed check is not pending, and that runAsCheck never ran.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_projects_lifecycle_interrupted_run` | fix lane | test-only | see PR head (2026-12-08) |

## Verification Proofs
Run on the fix commit:
- `cargo fmt --check`: exit 0.
- `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings`: exit 0.
- `cargo test --locked -p goat2-host --test projects_lifecycle`: 9 passed, 0 failed.
- `cargo test --locked -p goat2-host --test core_behaviour`: 308 passed, 0 failed.
- Fixed test under 4-core load: 30/30, 10/10 and 20/20 passed.
- `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Read-only review (Grok 4.7): no P0/P1.

NOT RUN: the full CI `host-it-3-of-3` shard on the pushed head; macOS and Windows runs.

## Open Gaps
- P3 (reported by review): GOAT 1 marks a run stopped before start as interrupted and drops the message,
  while GOAT 2 keeps the input queued under the hold, so the card reads Queued. This is an owner decision,
  outside this fix.
