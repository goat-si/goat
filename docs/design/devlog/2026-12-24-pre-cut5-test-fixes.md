# Pre-cut 5 test fixes: failed-start summary and parked settings saves

## Goal
Two tests on `goat2` stop failing for reasons that have nothing to do with the product: one web test that fails on
every run and one `goat2-host-core` test that rarely hangs on Linux. No production code changes.

## Baseline & Audit Evidence
Base `origin/goat2` `2dabcb1fe38`.

- Observed: `apps/web/src/sidebar/failedMarks.test.tsx`, "matches the summary the host's start_failed_hold writes",
  fails (1 failed, 4 passed). It looked for the source text `summary: START_FAILED_SUMMARY.to_owned()`. #7301
  (`15405f31be`) builds the request with `RequestOpened::new(...)` instead
  (`crates/goat2-host-core/src/core/actor/support.rs:206-219`). The constant (`support.rs:190`) and the text people
  see did not change.
- Reported by the coordinator: `sign_in_environment_writes_make_older_probes_stale` hung in 1 of 40 runs alone and once
  in a full `--lib` run on Linux.
- Read in the code: `Providers::publish` (`crates/goat2-host-engines/src/providers/entries.rs:31-38`) sends the list and
  then saves `account-health.json`. The test goes on as soon as it sees the list and sets a hook that parked every save
  under its data dir. The late health save could park next to the sign-in save. The test sends one release, so one of
  the two stayed parked, and the writer waited forever either way: for the release, or for the `health_saved` lock in
  its own publish.
- Observed with a temporary probe (not committed) that delays the health save by 100 ms and prints what parks: the old
  test hung in 5 of 5 runs with `provider-secrets.json.wal` and `account-health.json` parked together. The fixed test
  passed 5 of 5 with the same delay. At 0, 5 and 25 ms the health save came before the hook was set, and the old test
  passed 5 of 5 each time.
- Not reproduced: the hang without the probe, in 460 runs of the unchanged test (150 of them on one CPU).

This is a fault of the tests. In the product a save ends when the disk answers, and no lock cycle was found.

## Decisions
- The web test checks that the body of `start_failed_hold` uses `START_FAILED_SUMMARY` and that the constant equals
  `FAILED_START_SUMMARY`, however the request is built. The text a failed start really emits is checked in Rust
  (`crates/goat2-host/tests/core_behaviour.rs`, `an_engine_that_cannot_start_waits_for_resend_or_drop`).
- The sign-in test parks only the file its own write saves first, `provider-secrets.json.wal`.
- `a_parked_settings_save_holds_up_nothing_else` had the same hook and gets the same change (it parks only
  `provider-instances.json`), approved by the coordinator. This one rests on reading the code. It clears the hook right
  after the first save parks, and in every probe run (delays from 0 to 100 ms, old and new test) the health save missed
  that short time. Those runs neither show the hang nor test its fix.

## Verification Proofs
On Linux, with the code of the final commit:
- `vitest run --project unit src/sidebar/failedMarks.test.tsx src/dock/requests.test.ts`: 35 passed.
- Loop with a hard timeout per run, no hang and no failure: the sign-in test 100 of 100, the sibling 100 of 100, both
  together 60 of 60, both together on one CPU 60 of 60.
- `cargo test -p goat2-host-core --lib` binary, whole suite once: 731 passed, 0 failed, 2 ignored.
- `cargo clippy -p goat2-host-core --lib --tests --locked -- -D warnings`, `rustfmt --check` on the changed file, `apps/web`
  typecheck, oxlint on the changed file, `pnpm check:ratchets` and `scripts/check-discipline.ts`: exit 0.
- Independent review: no P0, P1 or P2.

NOT RUN: CI, macOS, Windows, the `goat2-host` integration tests, the full `apps/web` suite.

## Open Gaps
- `save_account_health` holds `health_saved` across the disk write, so a stalled `account-health.json` write delays
  other callers of `publish`. It is a delay and existed before; nothing here changes it.
