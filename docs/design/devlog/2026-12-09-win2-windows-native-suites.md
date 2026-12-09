# WIN-2: native Rust suites on real Windows 11

## Goal
Run `goat2-engine-api`, `goat2-host-terminal`, `goat2-host-cua` and `goat2-host-device` tests natively on a real
Windows 11 machine at `origin/goat2`, and fix every Windows-only failure found there (WIN-1 owns
`goat2-host-service`, `goat2-engine-acp` and `apps/desktop/src/updates/`).

## Baseline
- Base `7cc3109adb2` (`origin/goat2`, 2026-12-09), Windows 11 Pro build 26200, rustc/cargo 1.95.0, clean `target/`.
- The machine has only the Microsoft Store `python.exe`/`python3.exe` aliases on PATH (exit 9009); the `py` launcher
  runs Python 3.13 and 3.10. System Node is 22.14 (repo pins 26.12.1), so a portable Node 26.12.1 in the lane scratch
  folder ran the TypeScript checks; the system toolchain was not changed.

## Findings (all on the base, before any change)
| Suite | Result |
| --- | --- |
| `goat2-engine-api` | 84 lib + 3 `defaults` passed; the Linux/stress integration files compile to 0 tests on Windows |
| `goat2-host-terminal` | 28 passed |
| `goat2-host-cua` | 526 passed, 7 ignored |
| `goat2-host-device` | 237 passed, 1 ignored, **1 failed** |
| `pnpm check:ratchets` | **failed**: 3 subtests in `scripts/lib/asc-testflight.test.ts` |
| `node --test scripts/mobile-testflight.test.ts` (outside the ratchet glob) | **5 failed** |

1. `device::physical_ios_wiring_tests::physical_ios_wiring_sidecar_scrubs_inherited_host_environment` (from #4788)
   panicked with `expect("Python required")` inside its re-executed child, and the parent only reported
   "isolated environment-scrubbing probe failed". The sibling live sidecar tests return when no Python runs, and the
   sidecar installer itself tries `python` then `py` on Windows.
2. The TestFlight tests (from #4792) compared `NodePath.join` results with POSIX literals, isolated only `HOME`
   (`os.homedir()` reads `USERPROFILE` on Windows), and ran the upload `--dry-run`, which the script refuses off macOS.
3. `scripts/lib/ratchets.ts` ran `scripts/check-layers.py` as `python3`. A stock Windows Python has no
   `python3.exe` and the Store alias exits 9009, so `pnpm check:ratchets` failed before reaching any ratchet.

## Decisions
- Device test: probe Python in the parent with the installer's own candidate names (`python`, `py` on Windows;
  `python3`, `python` elsewhere), skip with a message when none runs, and pass the chosen name to the child. The scrub
  assertions are unchanged, and macOS/Linux probe the same names as before.
- TestFlight tests: expected paths through `NodePath.join`, `USERPROFILE` isolated beside `HOME`, and the upload
  `--dry-run` step only on macOS; `--distribute-only` returns before the macOS check and still runs everywhere.
  Product code is unchanged.
- Ratchets: `scripts/lib/layers-python.ts` keeps `python3` on macOS/Linux and on Windows takes the first of
  `python3`, `python`, `py` that runs. It is its own module because `ratchets.ts` sits at the 1000-line ratchet.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_win2-windows-native` | WIN-2 Windows native suites | `crates/goat2-host-device/src/device/physical_ios_wiring_tests.rs`, `scripts/lib/asc-testflight.test.ts`, `scripts/mobile-testflight.test.ts`, `scripts/lib/ratchets.ts`, `scripts/lib/layers-python.ts`, devlog | based on `7cc3109adb2` (2026-12-09) |

## Verification Proofs (Windows 11, after the fix)
- `cargo test -p goat2-engine-api -p goat2-host-terminal -p goat2-host-cua -p goat2-host-device --no-fail-fast`: all
  green; `goat2-host-device` 238 passed, 1 ignored. The fixed test ran the full probe through `py` (no skip line, child
  completion proof read).
- `cargo clippy -p goat2-host-device --all-targets -- -D warnings` and `cargo fmt --check -p goat2-host-device`: clean.
- Node 26.12.1: `node --test scripts/mobile-testflight.test.ts scripts/lib/asc-testflight.test.ts` 42/42;
  `pnpm check:ratchets` exit 0 with the stock PATH (no `python3` shim); strict `tsc --noEmit` on the changed files exit 0;
  `node scripts/check-discipline.ts origin/goat2` 0 findings.
- Reviews (Grok 4.7 xhigh, one round each, all no P0/P1): device test `b0c4d667529` (P3 only); TestFlight tests
  `2e3863d8c4` (P3 fixed forward: off macOS the upload dry-run now asserts the refusal); ratchet Python `bd00f1e4f1`
  (P2 fixed forward: the Windows probe requires Python 3 and has a 10 s timeout). Open P3: `expandHomePath` with a
  backslash `~` prefix or a drive-letter home stays untested.
- `NOT RUN:` the device test's skip branch on a Windows machine without `py` (Windows always searches its own folder,
  where `py.exe` lives); the TestFlight tests and `check:ratchets` on macOS/Linux after the change.
