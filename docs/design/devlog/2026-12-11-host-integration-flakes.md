# Host integration flakes

## Baseline and audit

Baseline: `98e812109617c6062d5fc239b0f620223381e074`.

- Observed: full CI run 48587994278 at `fb051607200c907d400accd15e8a48705e731624` timed out waiting for the restore's git wrapper; the log does not show the restore result.
- Observed under load: the original restore test failed 12/20 times at the same marker timeout. An otherwise identical diagnostic build that also watched the restore task exposed an immediate `busy` refusal in 4/4 attempts: the thread was running or had pending work (`crates/goat2-host-core/src/worktree/restore/in_place.rs:87` at the baseline). The original CI log did not record the restore result, so it cannot prove the same refusal occurred there.
- Inferred: `crates/goat2-host/tests/restore_setup_race.rs` observed the setup-script marker before `crates/goat2-host-worktree/src/worktree/prepare/setup.rs` necessarily released its shared worktree lease. Restore also refuses that lease, independently of the observed busy refusals.
- Observed: full CI run 48393107043 used `73fb03a5641e9e92cc3fc2b20ecf5e559d9207f8`, whose `crates/goat2-host-core/src/thread_actions/timers.rs` unconditionally delayed the first sweep 30 seconds; the integration test waited 10 seconds. Commit `e3cb83e35987f6baa407c22044b09ca9e8536499`, already in the baseline, fixed short quiet times by sweeping at startup.

## Decision

Wait for the runtime and worktree lease to become idle before restore, and report an early restore result instead of masking it behind a marker timeout. Keep the delete between the wrapper's ready and release signals and retain the setup-start assertion. Do not duplicate the existing auto-settle fix.

## Verification

- `cargo fmt --check`: passed.
- `cargo test -j 8 -p goat2-host --test restore_setup_race --test auto_settle_env`: passed, 1 and 2 tests respectively.
- With 16 CPU busy loops, `RUST_TEST_THREADS=4`, at most four independent test-binary copies at a time, and each output checked for one test passed: original restore 8/20, final fixed restore 50/50, auto-settle 20/20; diagnostic original 0/4 with the busy refusal in each result. CPU-loop children were killed and reaped after each run.
- Each loaded invocation used `RUST_TEST_THREADS=4 <test-binary> <test-name> --exact`; groups of at most four ran concurrently while 16 `while :; do :; done` children ran.
- `cargo clippy -j 8 -p goat2-host --all-targets -- -D warnings`: passed on the final source.
- NOT RUN: the full `cargo test -p goat2-host` suite and cross-platform checks; this lane ran the affected integration tests.
