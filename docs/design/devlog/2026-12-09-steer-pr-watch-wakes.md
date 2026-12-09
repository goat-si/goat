# Steer for PR watch wakes, Steer now on queued system notices, no ghost wakes after schedule.delete

Branch `goat2_fix_steer_pr_schedule_wakes_and_queue_ui`, base `9dce15517c`.

## Problem (reported by the owner, 2026-12-09)

GitHub PR watch updates and scheduled-task wakes sat in a busy thread's Queue as system rows with
only Remove. The person could not steer them in, and a wake from a schedule that had already been
deleted (`Check goat-si/goat Full CI run ...`) stayed queued.

## Decisions

- Web: `apps/web/src/v1/seam/goat2/composer/ComposerQueuedMessages.tsx` shows Steer now on a
  system notice while a steerable turn runs (same gate as user rows). Edit and reorder stay off.
  Child reports keep no Steer, because the host refuses to steer them by design
  (`core/queue_policy.rs` `promote`).
- Host, PR watch: `core/actor/handle.rs` `Msg::Wake` admits a watch update as `steer` when
  `Actor::wake_steers_now` holds (started, unstopped turn; the engine steers; no resend block;
  not a bot). Otherwise the old `HELD` path applies. An engine `RefusedUnowned` on that steer
  is handled as a decline (`steering_watch_wake` flag in `core/actor/steer.rs`), so the
  update waits for the next turn instead of being recorded and lost.
- Host, schedules: bound-thread scheduled wakes stay `followup`, a turn of their own. Steering
  them automatically was tried in `01057a97d6` and reverted in `cc18e9f345`: a routine steered
  into a person's turn makes that turn a scheduled run. The recursion guard then blocks the
  person's agent from `schedule.run`/`schedule.create` (caught by
  `crates/goat2-host/tests/mcp_schedule.rs`), and the routine's `[SILENT]` and notification
  handling apply to the person's run. The person can steer a queued routine with Steer now.
- Host, delete: `ScheduledTaskService::delete_task_with_wakes` and `purge_wakes` (in
  `scheduled_tasks/runner.rs`) cancel the deleted task's firings still queued. Firings come from
  the stored unfinished runs and, after any in-flight dispatch of the task finishes, from the live
  ones. They are cancelled through `Msg::CancelWatchWakes`, which now also takes scheduled
  firing ids. Both the MCP and UI delete paths use it.
- Host, claimed-then-deleted: the ticker claims a due task before it takes the task's dispatch
  guard, so a delete can land in between (a race already on the base). `dispatch_task_with_guard`
  now re-reads the task under the guard and drops the firing if the task is gone. Every dispatch
  either stops there or finishes under the guard before `purge_wakes` reads the live firings.

## Proofs (observed at the PR head)

- Failing first: the PR watch steer, refused-steer, delete-purge and claimed-then-deleted host
  tests, and the two web tests, each failed on the code before the fix.
- `cargo test -p goat2-host-core --lib`: all passed (1464 + 3 ignored). `cargo clippy -p goat2-host-core -p goat2-host --all-targets -- -D warnings`: clean.
- `cargo test -p goat2-host --test mcp_schedule --test pr_card_state --test orch_v2_queue_and_receipts --test remote_thread_view --test phone_ws`: 103 passed.
- Web: `QueuedMessages.test.tsx` + `steerFlash.test.tsx` 12 passed; `e2e/queued-system-steer.spec.ts` passed; `pnpm typecheck` clean.
- `pnpm check:ratchets` (host-core-src-lines 170313 / 170313), `scripts/v1-lift.py --check` 0 problems, `check-discipline` 0 findings.

NOT RUN: `cargo test --workspace`, the full CI lane, macOS/Windows runs, 50-run load proof (no
new fake-child deadline tests).

## Open

- A routine the person steers by hand still marks that turn as a scheduled run (recursion guard).
  That is the person's explicit choice.

## 2026-12-09: ratchet after merging goat2

After merging `origin/goat2`, host-core-src-lines read 170419 / 170313, because goat2 had
grown to just under the ceiling. The settlement and snooze rules (`thread_actions/rules.rs`,
pure logic over card fields with no host-core dependency) moved to
`crates/goat2-host-ports/src/thread_rules.rs`. host-core re-exports them as
`thread_actions::rules`, so every caller path is unchanged. host-core-src-lines is now
170021 / 170313.
