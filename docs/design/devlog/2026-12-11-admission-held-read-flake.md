# Admission held-read flake (`overflow_requeues_a_warm_run_and_rechecks_its_cwd`)

## Goal

`Rust tests (host-it-1-of-3)` in ci:full 48738045388 failed on `e43b4b159959` with
`reads must not spin while held: left 4 vs right 3` (`crates/goat2-host/tests/admission.rs:328`).
Done: the cause is named, the production side is fixed, the test counts only what it means to count,
and the run-requeue tests stay green under CPU load.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `853902ddd3`.

- Inferred from code: the test's reader counts every read of the run's cwd (`/tmp`), including the
  background disk monitor's (`spawn_disk_monitor`, `crates/goat2-host-core/src/core/host_pressure.rs`),
  which reads every tracked volume, and `/tmp` is tracked after the warm run's first start.
- Inferred from code: an overflow onset wakes the monitor twice. `apply_disk_overflow` calls
  `disk_refresh.notify_one()` when it creates the overflow, then `publish_pressure` calls it again
  because the published hard hold flips on. The first call wakes the parked monitor, the second
  stores a permit, so the monitor runs two identical passes over every volume.
- Observed: before the fix, 4 copies x 25 runs of the warm test under 16 busy loops on a 16-core
  Linux machine failed 20/100: 12 times `left 3 / right 2` (one late monitor pass) and 8 times
  `left 4 / right 3` (the CI shape: both passes counted, the second after the measurement).
- Observed: the new paused-clock unit test failed before the fix with 2 passes where 1 is expected.

Classification: (a) and (b). The actor never spins: the held run reads its cwd once per admission.
Production did one redundant full disk pass per overflow onset, and the test raced the
monitor's legitimate onset pass, which can join the held read or land after the release.

## Decisions

- An overflow onset asks the monitor for one pass: `publish_pressure` returns whether it woke the
  monitor (a hard hold began), and `apply_disk_overflow` notifies only when it created the overflow
  and that publication did not already ask. On a multithreaded runtime the monitor can otherwise
  wake between the two requests and run twice (review round 1, P2).
- The monitor drops a stored wake-up when a pass begins (`notified().now_or_never()`): a pass reads
  the volumes as they are when it starts, so every request made before it is served. A request made
  while the pass reads still runs the next pass.
- `disk_passes` counts finished monitor passes; `Host::disk_monitor_passes_for_test` (test-support)
  exposes it. Both `overflow_requeues_run` and `pressure_requeues_after_start_slot` wait for the
  monitor's first pass, wait for the hold onset's pass before counting held reads, keep the exact
  `reads must not spin while held` equality over 150 ms, and add `one disk pass per hold onset`.

## Proof

- `cargo test -p goat2-host-core --lib overflow_onset_wakes_the_idle_disk_monitor_for_one_pass`:
  failed before the fix (`left: 2, right: 1`), passes after.
- `cargo test -p goat2-host-core --lib`: 779 passed, 0 failed, 2 ignored (after the round 1 P2 fix too).
- `cargo test -p goat2-host --test admission`: 24 passed.
- Load stress after the fix (16 busy loops, 4 parallel copies, `RUST_TEST_THREADS=4`): the warm test
  100/100 passed; all 8 `requeue` tests 100/100 runs passed, again 100/100 after the P2 fix.
- `cargo fmt --check` ok; `cargo clippy --locked -p goat2-host -p goat2-host-core --tests --no-deps -- -D warnings` ok.

## Review

Round 1, Codex `gpt-6.1-terra` (reasoning effort high), read-only, on `507f5e588d`: 0 P0 / 0 P1.
P2 (double wake-up possible on a multithreaded runtime) fixed forward in the next commit. P2 note:
the exact pass counts assume no timed monitor pass during a test (the first one is at least 60 s
away). No round 2 (only P0/P1 open one).

NOT RUN: `cargo clippy --locked -p goat2-host --tests -- -D warnings` without `--no-deps` stops on 12
pre-existing `missing_transmute_annotations` errors in
`crates/goat2-host-cua/src/cua/desktop/clipboard_owner/linux.rs` (from `612f331088`, #5249), Linux only.
NOT RUN: macOS and Windows runs of the stress loop.

