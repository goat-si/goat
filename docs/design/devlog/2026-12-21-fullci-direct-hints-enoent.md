# Full CI: direct hint tests failed with ENOENT

## Goal
The four `pen::direct_hints::tests` that failed in full CI run 50906057151 (`Rust tests (core)`) on
`goat2` at `eab5215f0c` pass in the CI layout, and keep passing under load and parallel runs.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `eab5215f0c`.
- Reported by CI run 50906057151, four tests panicked with `Os { code: 2, kind: NotFound }` at
  `crates/goat2-mobile-transport/src/pen/direct_hints_tests.rs` lines 180:76, 251:76 (twice) and 340:49.
- Inferred from reading code at `eab5215f0c`, each of those lines is the test's own `fs::write` of a seed hint
  file into `CARGO_MANIFEST_DIR/../../target/pen-hint-*.json` (lines 174, 237-238 and 338-339). The store code
  under test was not reached.
- Observed in the CI log, the Rust test jobs set `CARGO_TARGET_DIR` to a cache folder outside the checkout,
  so a fresh checkout has no `target/` folder and the write fails with ENOENT.
- Observed now, with the checkout's `target/` moved aside, the unit test binary built at `eab5215f0c` fails
  exactly these four tests at the same line and column (7 passed, 4 failed).
- The fixed names were also shared by every run of the binary, so two parallel runs could overwrite each other's file.

## Decisions
- Each of the four tests now creates its seed file in its own `tempfile::tempdir()` (`hint_file()` in the test
  file). `tempfile` was already a dev-dependency. Production code is unchanged because the app passes a path inside its
  own data folder (`crates/goat2-client-ffi/src/pen_direct_hints_ffi.rs`).
- Other crates that reference `../../target` in tests (`goat2-engine-acp`, `goat2-engine-codex`,
  `goat2-host-mcp-dispatch`) were not reported failing and are left as they are.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/fullci-direct-hints-enoent` | full CI fix thread | test-only fix in `goat2-mobile-transport` | see branch tip (2026-12-21) |

## Verification Proofs
- CI layout reproduction (checkout `target/` moved aside), `pen::direct_hints::tests`: before the fix 7 passed,
  4 failed at 180:76, 251:76, 251:76, 340:49. After the fix 11 passed, 0 failed.
- 50 runs of `pen::direct_hints::tests` with `RUST_TEST_THREADS=4`, a busy loop on every core of a 4-core Linux
  VM and the checkout `target/` moved aside: 50/50 passed.
- `cargo test --locked -p goat2-mobile-transport`: all suites passed (173 unit tests, 0 failed).
- `cargo clippy --locked -p goat2-mobile-transport --all-targets -- -D warnings`: exit 0.
- `cargo fmt --all -- --check`: exit 0.
- NOT RUN: the macOS run of these tests and the CI `Rust tests (core)` job on the branch head.

## Open Gaps
- Confirm `Rust tests (core)` is green on the next full CI run of `goat2` after this lands.
