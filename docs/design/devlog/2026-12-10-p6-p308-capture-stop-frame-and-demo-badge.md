# P6 P3-08 capture stop frame drop and demo needs-you count

## Goal
Close two items without touching other lanes: the `notificationSettings.test.tsx` dock badge case that fails on
`origin/goat2`, and the remaining part of P3-08 (a CUA screenshot must never hand back a frame taken after the person
stopped computer use).

## Baseline & Audit Evidence
Baseline `origin/goat2` at `355f33b511` (2026-12-10).

- Dock badge: `shows dock badge only for desktop-notification modes` fails (`expected 0 to be greater than 0`). Since
  #5055 (`b433a1713b`) a loaded host person inbox decides local needs-you counts
  (`apps/web/src/requests/needsYouCount.ts`). The demo host answers `subscribe_inbox` with a loaded empty list
  (`apps/web/src/host/fake-host/dispatch.ts`), so in demo mode the bell, dock badge and tray read 0 while threads wait.
  `InboxBridge` already ignores the inbox for demo clients; the count reader (`inboxCountFeed.ts`) did not. The test
  was right; the product was wrong.
- P3-08: `7d45068e3d` fenced the overlay around capture and cancellation (`engine/guards.rs` `CaptureOverlayGuard`,
  `engine/tests/capture_fence_tests.rs`). One gap remained in `engine/observe.rs`: the call gate checks emergency
  stop, screen lock and the enable switch only at entry. `emergency_stop_all` sets the stop flag before it waits for
  the engine lock the screenshot holds, so a reply that arrives after the stop still reached the agent:
  `capture_restore_blocker` kept the overlay hidden but the image was returned. Two existing tests asserted that
  outcome (`capture_fence_tests.rs` modes `emergency`/`emergency_resume`, `cursor_sync_tests.rs`
  `screenshot_safety_blocker_during_capture_keeps_driver_cursor_hidden`).
- Coordinates: `packages/agent-cursor/src/canvas/paintAgentCursor.ts` and `apps/web/src/v1/browser/recordingCompositor.ts`
  agree: positions go video px -> canvas px through `fit`, `scale` is video px per CSS px times `fit`, and canvas
  shadow blur/offset ignore the transform (so scaling them by `scale` is correct). No bug found.

## Decisions
- `inboxCountReaderFor` returns the empty reader for a demo client (`snapshot.demo` is fixed at construction), as
  `InboxBridge` does. The fake host keeps its empty inbox answer.
- `capture_stop_refusal` (`engine/settings_overlay.rs`) runs as the last synchronous check before the frame leaves
  `observe`: an emergency stop (current, or counted by the new `ScreenPause::emergency_stop_count` so a stop resumed
  during the capture still counts), screen lock, computer use turned off, or an unconfirmed driver stop drops the frame,
  suppresses the overlay and returns the same error the gate would. Ordinary person input stays with the window-yield
  board, so screenshots keep working while a person moves the mouse.
- Review R1 (Codex terra xhigh) found two P1s, both fixed red-first: a lock or turn-off reversed before the frame came
  back passed the check, and a refused frame stayed croppable through cached zoom. Now `capture_stop_mark` also takes
  a `hard_stop_epoch` (bumped by `on_session_lock(true)` and `set_enabled(false)`) and a seen copy of the settings
  watch; a changed epoch, or any settings change during the capture (the watch keeps only its newest value, so a quick
  off/on is invisible otherwise), drops the frame with `user_intervened`. Every refusal after the driver answered
  (stop, privacy, redaction) calls `retire_refused_capture`, which clears `latest_screenshot`, its region and the
  snapshot id, so cached zoom answers `screenshot_required` until a fresh screenshot. The FIFO test's pipe ends run on
  detached threads so a failed barrier times out instead of hanging runtime shutdown (R1 P2).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p6-p308-capture-cancel-race-notif-fix` | P6-P308-And-NotifFix | apps/web needs-you reader, goat2-host-cua observe | see READY report (2026-12-10) |

## Verification Proofs
- Web: `pnpm exec vitest run src/requests/needsYouCount.test.ts src/v1/seam/goat2/notificationSettings.test.tsx
  src/desktop/trayMenuFeed.test.ts` (apps/web): 32 passed. With `inboxCountFeed.ts` stashed: 2 failed (the new demo
  case and the dock badge case).
- CUA: `cargo test -p goat2-host-cua --lib hard_stop_signalled_mid_capture_drops_the_frame` failed before the fix
  (`mode=emergency: frame leaked`, `image: Some`), passes after. The test meets the fake driver at two named pipes
  (blocking open/read on both sides, no sleeps or polling) and covers none/emergency/emergency_resume/screen_locked/disabled.
  After R1 it also covers lock_unlock and disable_enable and probes cached zoom after each refusal. Mutation proofs:
  an empty `retire_refused_capture` fails the cached zoom probe (the zoom reached the driver); `reversed` forced
  false fails `lock_unlock` (`image: Some`). `lock_and_turn_off_bump_the_hard_stop_epoch` pins the epoch bumps.
- `cargo test -p goat2-host-cua --no-fail-fast` (after R1): 754 passed, 2 failed, 10 ignored. The 2 failures
  (`d017_bring_to_front_foreground_lease_*`, `d017_unconfirmed_bring_to_front_*`) fail identically with this change
  stashed on Linux (pre-existing).
- `cargo clippy -p goat2-host-cua --all-targets -- -D warnings` clean; `cargo fmt -p goat2-host-cua -- --check` clean.
- Load (4-core Linux VM, 4 busy loops, one test process at a time, 50 runs of the new test plus the two changed capture
  tests): the new test passed 50/50; after R1 the new tests passed 50/50 again. `screenshot_safety_blocker_during_capture_keeps_driver_cursor_hidden` failed once
  with `downstream_failure` ("The driver's answer did not describe the window"), raised by `run_observe` before the
  new check; the same test at the baseline failed 3/50 the same way (panic at its old `expect("screenshot settles")`).
- NOT RUN: macOS host run of the CUA suite (real helper), Electron dev app pass, Playwright browser project.

## Open Gaps
- P2: the `d017` foreground-lease tests fail on Linux at `origin/goat2` `355f33b511`; owner of `cua_issues_tests.rs` to triage.
- P2: `screenshot_safety_blocker_during_capture_keeps_driver_cursor_hidden` flakes under CPU load at the baseline
  (3/50): its fake driver's `get_window_state` reply sometimes fails to parse as a window. Pre-existing; next step is to
  log the raw reply in that fake and find which field is missing.
