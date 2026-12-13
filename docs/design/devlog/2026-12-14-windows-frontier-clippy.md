# Windows cross-lint for phone and CUA

## Baseline

Run 49176257147, job 151278370176 reported unused imports and a dead test helper
on `e4b5fae80ca64506dc593e1d2fabff4de7113de0`. On the clean base, the MSVC command
at `.github/workflows/ci.yml:301` and the additional GNU check both exited 101
with the same 14 source locations. Native Linux Clippy also failed on
`crates/goat2-host-cua/src/cua/engine/wave90b.rs:18`.

## Scope

- The only PID inspection call at `wave90b.rs:57` is macOS-only. Its import needs
  that same predicate because a Windows exclusion alone leaves Linux red.
- The PNG and base64 imports belong to the Unix test at
  `crates/goat2-host-screen/src/screen/phone_frontier_tests.rs:96`.
- In `crates/goat2-phone/src`, split Unix dependencies from shared imports in
  `frontier_tests.rs` and `frontier_regression_tests.rs`. Keep the portable pipe
  and validation tests available on Windows. Gate only the import in
  `sidecar_tests_part3.rs:1` and restrict the test helper at `adapter/state.rs:63`
  to Unix tests because its only callers are at `frontier_regression_tests.rs:474,479`.
  All line references above use the baseline commit.

## Linux fixture follow-up

The coordinator also requested the three Linux failures in job 151278370575.
The baseline native suite reproduced all three in the CUA library (965 passed,
3 failed, 10 ignored). In `crates/goat2-host-cua/src/cua/engine/tests`,
`linux_bound_identity_tests.rs:103-117` wrapped observation in a fresh startup
wait. The helper at `approvals_refusals_tests.rs:99-112` removes the prior marker
and waits 30 seconds for another initialize response.

PR #6001 (`979c710ad28f3e46ce02d57f9e518091a9734ec6`) pinned the direct driver
to `0.73.1-goat.15` and introduced in-place manifest reload in
`crates/goat2-host-cua/src/cua/engine/session.rs:154-195`. A healthy driver
can now answer the read without a second initialize. The fixture still requires
the initial handshake on bind. On observe it waits for a new marker only when
the driver needs to restart. On hot reload it checks that the generation stayed
the same, including on a refused read. The tree, executable admission and
refusal assertions remain intact.

## Branch and review

`goat/4c2d8f5a` carries the platform guards in `ae5bb102b263adb9815314b99eb4dcc9c5122576`
and the Linux fixture in `7b5b55e72a825d2987caa5fa851e5d07a9bcab91`.
The first independent Grok review passed. The six files matched the reviewed
patch byte for byte. No test gained a platform restriction and the largest
of the seven files is 877 lines.

## Verification on 7b5b55e72a

- `cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets --locked --keep-going -- -D warnings` passed with no warnings.
- `ORT_SKIP_DOWNLOAD=1 cargo clippy --target x86_64-pc-windows-gnu --workspace --all-targets --locked --keep-going -- -D warnings` passed with no warnings.
  The first GNU run without this setting also failed to obtain an unsupported
  prebuilt GNU binary from `ort-sys`. Its check-only mode defers linking.
- `cargo clippy --locked --all-targets -p goat2-host-cua -p goat2-host-screen -p goat2-phone -- -D warnings` passed with no warnings.
- `cargo test --locked -p goat2-host-cua --lib` ran 968 passing tests, 0 failed, 10 existing ignores.
  Ran the three previously failing tests by exact name against that test executable
  50 times with `RUST_TEST_THREADS=4`, one copy at a time, with one low-priority
  busy loop per CPU. All 150 invocations passed and the workers were reaped.
- `GOAT2_BROWSER_HELPER_SANDBOX=0 cargo test --locked -p goat2-host-cua -p goat2-host-screen -p goat2-phone`
  passed with 968 CUA, 758 screen and 150 phone unit tests plus one doctest,
  0 failed and 11 existing ignores. All 29 tests in the touched files ran.
  The first combined run without the CI setting at `.github/workflows/ci.yml:175`
  had 52 browser startup failures in the screen suite.
- `cargo fmt --check`, `pnpm run check:ratchets` and `git diff --check` passed.
  `pnpm run check:discipline` returned `ERR_PNPM_NO_SCRIPT`. The CI entry points
  `node --test scripts/check-discipline.test.ts` and
  `node scripts/check-discipline.ts e4b5fae80ca6 HEAD` passed (10 tests and 0 findings).

NOT RUN: Native Windows tests, GNU linking and a macOS build. Windows coverage
here is cross-lint. The Linux fixture uses the pinned hot-reload driver, so the
older driver restart path was checked by inspection only.
