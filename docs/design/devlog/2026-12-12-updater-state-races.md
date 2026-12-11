# Desktop updater state races (2026-12-12)

Part of the auto-update flow sweep. Base `origin/goat2` `d00f54238d3`; branch `goat2_updater-state-races`.

## Defects fixed (red-first)

1. **Channel switch not reserved.** `DesktopUpdates.setChannel` awaited `invalidatePreparedUpdate` and
   `writePendingUpdate(null)` before setting `action = "channel"`, so a download, install or check could start in
   between and act on the old channel's offer. The switch now reserves the updater before its first await and releases
   it in an outer `finally`, before the automatic download.
2. **Unlinked-app warning overwritten.** A feed check, a channel-switch check or a restore retry that settled after
   `markBundleUnlinked()` replaced `unlinked_bundle_restart_required` with `available`, `up-to-date` or an error, and
   `forceQuitAndRelaunch()` then refused. `set()` now latches the warning: until the status becomes `relaunching`,
   later states keep the unlinked patch (their other fields still apply).
3. **One failed startup restore disabled checks for the session.** `ready` stayed rejected after a transient storage
   read error, so every later `check()` returned `checked: false`. `check()` now reruns the restore once per failure,
   shared by concurrent callers.

The version-transition rule moved to `updateChannels.ts` (`isDesktopVersionTransitionAllowed`) and the running-work
refresh to `desktopUpdatesHelpers.ts` to keep `DesktopUpdates.ts` under the 1000-line ratchet.

## Verification

- Red: `apps/desktop/src/updates/DesktopUpdates.races.test.ts` 0/4 on the base implementation, then 2 more cases from
  review round 1 failed on the first fix (status became `up-to-date` / `error_retryable`); 6/6 on the head.
- `pnpm --dir apps/desktop test`: 1686 tests, 1680 pass, 0 fail, 6 skipped. `pnpm -r typecheck`, `pnpm check:ratchets`,
  `pnpm check:i18n` and `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) pass.
- Independent review (Codex `gpt-6.1-terra`, high): round 1 two P1 (unlinked guard incomplete), round 2 PASS.

## Follow-ups (P2)

- Channel persistence runs after the switch and only logs a write failure (`DesktopUpdaterIpc.ts`); GOAT 1 persists first
  and returns the error.
- An install already past its bundle-swap check when the app becomes unlinked is not cancelled; the production adapter
  re-checks the bundle before installing.
- Stable users switching to Nightly see "up to date" while Nightly shares the Stable base version
  (`0.1.0-nightly.*` < `0.1.0`); the release workflow should bump the Nightly base after a Stable promotion.

NOT RUN: packaged app on macOS, Windows and Linux; CI.
