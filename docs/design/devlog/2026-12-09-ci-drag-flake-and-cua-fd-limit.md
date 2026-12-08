# CI reliability: provider drag flake and macOS goat2-host-cua descriptor limit

## Goal
Stop two Full CI flakes without weakening a check: the Web browser job's
`ProvidersMode.drag.browser.test.tsx` failure (`Number of calls: 0`) and the macOS job's `goat2-host-cua`
failures (`helper hello timed out`, `shared helper service hello timed out`, `computer_use_helper_unreachable`).
Base: `origin/goat2` `7fc45fb11ca0`. Branch `goat2_ci_drag_flake_and_cua_test_stability`.

## Baseline & Audit Evidence
- Reported (Full CI run 48125878814, 2026-12-08): Web browser failed the drag test with `Number of calls: 0`; the
  macOS job failed 10/682 `goat2-host-cua --lib` tests. Of 12 Full CI runs on 2026-12-08 the drag test failed in 1
  Web browser job (another Web browser failure was a different test) and the cua failures in 1 macOS job.
- Observed: the drag test failed 9 of 10 local runs on the base. Timestamps logged in the test showed the frame's
  `resize` event arriving after the `pointerdown` (3812.3 ms press, 3813.7 ms resize).
- Inferred from dnd-kit 6.3.1 (`@dnd-kit/core` `core.esm.js`, `AbstractPointerSensor.attach`): a press registers
  `window` `resize` -> `handleCancel` while the 6 px distance constraint is pending, so a late resize drops the press.
  `page.viewport()` resolves before Chromium fires that event.
- Observed: the mac-studio runner's LaunchAgent sets no `SoftResourceLimits`; launchd `maxfiles` is 256 (soft).
  The host raises its own soft limit to `min(10240, kern.maxfilesperproc)` (`crates/goat2-host/src/server.rs:154`,
  called at `:393`), and the computer-use engine runs inside the host, so the tests ran with a stricter limit than
  production.
- Observed on an idle 10-core lane Mac, one `goat2-host-cua --lib` test binary built from `7fc45fb11ca0`:
  soft limit 256 failed 53, 47, 66, 78 and 96 of 682 tests (EMFILE `os error 24`, helper spawn failures and the same
  assertion sites as CI: `live_frames/tests.rs:907`, `:1177`, `helper/tests.rs:1994`, `:2084`,
  `bind_session_lock_tests.rs:84`, `fixtures_grants_pause_tests.rs:772`); the test process sat at 254 open
  descriptors. Soft limit 10240 passed the EMFILE-driven tests; 3 of 11 full runs (16 test threads) then failed one of
  two descriptor-inheritance tests instead.
- Inferred: those two tests (`driver/tests.rs`) looked for leaked descriptors by number or by "any socket", while
  other tests in the same binary make listeners, client and accepted sockets and failed connects, which macOS marks
  close-on-exec in a second call (see `crates/goat2-engine-api/src/spawn_guard.rs:1-13`).

## Decisions
- Drag test: wait for the `resize` event itself before pressing (`setViewport` in the test). No sleep, retry or timeout.
- macOS CI: the "Run macOS unit tests" step raises the soft limit to `min(10240, kern.maxfilesperproc, hard)`, the
  host's own cap, before `cargo test`. Production fail-closed behavior and its 5 s hello budgets are unchanged.
- Inheritance tests match CUA descriptors by identity: the sentinel by `(st_dev, st_ino)` at any descriptor number;
  the unrelated-spawn probe counts AF_UNIX socketpair ends (the overlay channel's shape) and CUA FIFOs. Negative
  controls: a leaked live or peer-closed socketpair end still fails; a leaked named listener failed the old probe and
  passes the new one.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ci_drag_flake_and_cua_test_stability` | CI reliability P1 lane | drag test, macOS CI step, cua inheritance tests | `ba4197c27a4f` (2026-12-09) |

## Verification Proofs
- `vitest run --project browser src/providers/ProvidersMode.drag.browser.test.tsx`, 20 consecutive runs: 20 pass, 0 fail
  (base: 1 pass, 9 fail of 10).
- `pnpm --filter @goat2/web typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts`: 0 findings.
- `cargo test -p goat2-host-cua --lib` on `ba4197c27a4f` (developer Mac): 682 passed, 0 failed.
- Same lane Mac as the baseline, `ba4197c27a4f`, `goat2-host-cua --lib` at soft limit 10240 and 16 test threads,
  10 consecutive full runs: 10 of 10 with 682 passed, 0 failed (base `7fc45fb11ca0`: 3 of 11 runs failed an
  inheritance test at 10240; every run failed 47-96 tests at 256).
- `actionlint .github/workflows/ci.yml`: no findings.
- NOT RUN: the macOS Full CI job itself on this branch (needs a `workflow_dispatch` on an integration tip).

## Open Gaps
- Production sockets made outside the spawn lock (`helper/service_manager.rs:446`, `driver/daemon.rs:276`) can still
  be inherited by children spawned meanwhile; this is the known backlog item the `unlocked-spawns-and-pipes` ratchet counts.
