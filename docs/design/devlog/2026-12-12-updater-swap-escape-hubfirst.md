# Update restart escape hatch and hub-first guard (2026-12-12)

Part of the auto-update flow sweep. Base `origin/goat2` `d00f54238d3`; branch `goat2_updater-swap-escape`.

## Defects fixed (red-first)

1. **Dead Force quit button during a hung swap (macOS, Linux).** The restart overlay
   (`apps/web/src/updates/RestartCoordinators.tsx`) reveals Force quit & reopen after 15 s in `restarting_swapping`, but
   the stall timer in `DesktopUpdates.performInstall` marked `restart.stalled` only in `restarting_stopping_work`, and
   `forceQuitAndRelaunch()` refuses without it. A `quitAndInstall` that never settled left a modal with a button that did
   nothing. The timer now also marks a hung swap stalled where no installer helper owns the relaunch
   (`swapEscapeHatch`, set by `desktopUpdateBackend.ts` for every platform except Windows; the POSIX swap lock keeps a
   normal boot out while the helper swaps).
2. **Windows installer handoff kept away from the escape hatch.** On Windows the NSIS helper owns the relaunch, so a
   force relaunch would race it. A stall marked while stopping work is cleared when the swap starts there, force quit
   checks the current status, and the overlay shows Force quit during a swap only when the app marked it stalled
   (the update log button stays) and then says the installer reopens GOAT when it finishes
   (`desktop.updates.swapTakingLong`, 9 locales). `apps/web/e2e/update-restart-ux.spec.ts` captures both swap states in
   Light and Dark.
3. **Hub-first guard ignored typed app errors.** `UpdateEverythingDialog` counted only `error` / `error_retryable` as the
   desktop app still needing its update, so `error_disk_space`, `error_permission`, `error_translocated_or_readonly` and
   `timeout_stalled` let Child servers update before the Hub app. It now uses the shared `isErrorDesktopUpdateStatus`.

## Verification

- Red: `DesktopUpdates.swapStall.test.ts` (hung swap never marked stalled; stalled stop carried into a Windows swap),
  `RestartCoordinators.test.tsx` (Force quit shown in a non-stalled swap), `UpdateEverythingDialog.tabScope.test.tsx`
  (4 typed statuses, guard missing). All pass on the head.
- `pnpm --dir apps/desktop test`: 1683 tests, 1677 pass, 0 fail, 6 skipped. `pnpm --dir apps/web exec vitest run
  src/updates src/desktop src/settings/AboutSettingsPage.test.tsx`: 194 pass. `pnpm -r typecheck`, `pnpm check:ratchets`,
  `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) pass.
- Independent review (Codex `gpt-6.1-terra`, high): round 1 one P1 (Windows NSIS race), round 2 one P1 (stall carried
  from the stop into the swap, also present on the base). Both fixed with red-first tests; the two-round cap was
  reached, so the last fix was verified by its regression and the suites only.

NOT RUN: packaged Windows NSIS handoff, packaged macOS/Linux hung swap; CI.
