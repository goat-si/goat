# Windows SDK Pi session tests

## Goal

Run the entire SDK library test suite on native Windows x64 with every existing Pi session test enabled.

## Baseline and audit

- Observed on clean `origin/goat2` at `8a2bd3f9978383f1e9d20517640c0ab436f0047a` with native `x86_64-pc-windows-msvc` Rust 1.95.0. `cargo test --locked -p goat2-engine-sdk --lib` reported 61 passed, 29 failed and 0 ignored.
- All 29 failed to spawn with Windows OS error 3. The echo fixture used `/bin/cat` in 27 tests (`crates/goat2-engine-sdk/src/pi/session.rs:2725,3213` at the baseline). The config-response and idle fixtures used `/usr/bin/perl` in the remaining two (baseline lines 3448 and 3664).
- After replacing the fixtures, three tests that paused the clock after runtime startup hung waiting for the start watchdog. Advancing exactly to the requested deadline can leave the timer's rounded millisecond tick pending, and Windows blocking pipe reads can inhibit automatic clock advancement.

## Decisions

- The fixtures launch Node directly through the same SDK process path as before. They echo stdin, answer `get_state` with a changed session file, or stay alive with stdin unread. The tests that depend on a live child before starting their deadline check for a readiness record.
- GOAT 1 uses newline-delimited JSON in `packages/provider-pi/src/server/test/fakePi.ts:128-160,241-268` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`. Its in-memory spawner at lines 275-295 uses a no-op kill. The SDK tests retain real pipes and process termination, so there was no fixture to lift.
- `bun scripts/fp.mjs preflight --runtime node --operation spawn --target node` on corpus `14506174c541755db772d117d18c7d99013afbc4` ranked `get-command-where-disagree`, `spawn-npm-enoent-einval`, `caller-picks-interpreter-not-shebang`, `ubuntu-cloud-node-missing-libatomic`, `backslash-quote-ends-span` and `dollar-backslash-vars`. The fixtures pass JavaScript as a single argument to the Node executable on PATH.

## Verification

- Branch `goat2_fix_win_sdk_pi_tests`, code commit `186ac01d3d751360dcd42c688643d17a48608565`. Native Windows x64 `cargo test --locked -p goat2-engine-sdk --lib` reported 90 passed, 0 failed, 0 ignored.
- Ran the compiled test binary 50 times with `RUST_TEST_THREADS=4` and 16 CPU load workers, one per logical CPU. All 50 repetitions passed with six tests each: the three watchdog-ordering tests, the config and pump failure tests, and the settlement retry test with a real-time bound.
- `cargo fmt --check` hit Windows command length error 206. `cargo fmt -p PACKAGE --check` passed for all 49 workspace packages individually.
- `cargo clippy --locked -p goat2-engine-sdk --lib --tests --no-deps -- -D warnings` exited 1 with the existing `unused_mut` at `crates/goat2-engine-sdk/src/pi/text_generation.rs:38` as its only diagnostic. The fix for that warning is in held PR [#4476](https://github.com/goat-si/goat/pull/4476).
- `pnpm run check:ratchets` stopped at `python3 scripts/check-layers.py --manifests --json` because `python3` on PATH resolved to the Windows app alias and exited 9009.
- `node scripts/check-discipline.ts origin/goat2 HEAD` and `git diff --check origin/goat2 HEAD` passed.
- Local Terra xhigh review approved the code commit with zero findings.

NOT RUN: Windows hosted CI; Linux and macOS SDK suites.
