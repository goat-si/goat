# Queued schedule cancellation and team step isolation

## Plan and audit

Baseline `de5ec10b87c`, branch `goat/6b219536`. Source inspection in
`crates/goat2-host-scheduler/src/` found cancellation handled as a failure
in `runner/watch.rs:109-123,255-260,375-378` and unscoped step output in
`team_routines.rs:864-883`. Test each failure before changing its handler.
Keep cancellation visible in history while suppressing notification and retry.
Check whether a failed team routine replays completed work and whether deleting
a schedule purges queued steps. Keep the public contract and regular cadence.
Run crate tests, strict all-target Clippy, workspace formatting and diff checks.

## Queued cancellation

Observed with `cargo test -p goat2-host-scheduler cancelling_a_queued_automatic_firing`:
before the change the watcher sent a failure notification and scheduled a retry
in two minutes. The focused regression, log recovery and ordinary retry checks
passed after separating queued cancellation from run failures. The run keeps
its error and unsuccessful status. Recovery here means the watcher's log replay.
At process startup, `crates/goat2-host-ports/src/scheduled_tasks/service.rs:128-131`
opens the store and settles interrupted runs separately.

## Team step output

Observed in the `team_step_output_is_only` regression. A three-step routine
returned the first answer again for an empty step and a nested reply for the
last step. Matching the completed run and excluding nested messages preserved
the first answer and produced two empty outputs. The focused test passed.

## Partial team failure

At baseline `runner/dispatch.rs:225-242,443-462` scheduled a retry even after
a step succeeded. Observed in `team_partial_failure` with the fake clock:
after two minutes the first step ran twice. The focused check passed with
one run and no retry. Keep the normal retry path when no step succeeded.

## Queued team step deletion

At `de5ec10b87c`, `team_routines.rs:693-707,795-822` retained a timed-out
step under a routine name. `runner.rs:92-104` looked up the deleted task ID and
`crates/goat2-host-core/src/core/actor/steer.rs:478-488` excluded team inputs.
The deletion regression observed two queued inputs instead of one.
Scheduled dispatch now passes the task ID through to each step. The actor
requires a named, pending system input to cancel a team step. Its timeout
watcher releases the guard on cancellation. The independent executor keeps
its existing identity when invoked without a schedule.

## Verification

Local commits `d36f50370be`, `e669fdd8a16` and `3cb050591b2` cover cancellation,
output and retries. With the deletion fix, observed
`cargo test -p goat2-host-scheduler -- --test-threads=4` pass 63 tests,
including the shared-routine deletion case and stale-run reopen check.
Observed `cargo fmt --check` and `git diff --check de5ec10b87c` pass.

NOT RUN: live provider and packaged app. The tests use isolated hosts and fake engines.

Observed `cargo test -p goat2-host-core -- --test-threads=4` pass 623 tests
with zero failures and one ignored test. The scheduler rerun passed 63/63.
`cargo clippy -p goat2-host-scheduler -p goat2-host-core --all-targets -- -D warnings`
exited successfully.

NOT RUN: the existing ignored real herdr-core smoke test in
`crates/goat2-host-core/src/terminal/tui_tests.rs:1196` requires an external binary.
