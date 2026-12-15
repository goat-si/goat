# Boot and restart screen (Desktop + Web)

- **Date:** 2026-12-16
- **Base:** `origin/goat2` @ `7127eab00ac8b4e7265f450161e6ce2bed3c48d8`
- **Owner report:** "재시작할때나 시작할때 로딩화면이 너무 짜치는데 완전 백지화면" (the launch and update-restart screens are blank or cheap).

## What a launch showed, frame by frame

| Phase | Before | Cause |
|---|---|---|
| Electron window, frame 0 | `#F5F5F5` / `#0E1117` (correct) | `getInitialWindowBackgroundColor` already matches `--goat2-bg`; unchanged |
| HTML parsed, bundle loading (up to `FIRST_FRAME_WAIT_MS` = 3 s more for route chunks) | Browser default canvas: white in Light, `#121212` in Dark | `index.html` had no background and an empty `#root`; `theme-boot.js` paints a colour only for a kept custom palette |
| React mounted, account not answered (`InitialAccount`) | "Loading…" pinned to the top edge | `RouteSuspenseFallback` uses `flex: 1` inside a block parent |
| Host closed before the first answer | The in-workspace `Disconnected` text, top-left of a blank page | Same parent |
| Desktop update restart (`RestartProgressOverlay`) | Small card over a 72% black, blurred workspace | Its own visual language, unlike the relaunched window |

## Change

One boot surface, drawn in three places with the same CSS:

- `apps/web/index.html`: a 2.6 KB inline `<style>` (allowed by `style-src 'unsafe-inline'` in the web, hosted and Electron CSPs; no inline script) paints `--goat2-bg` for both looks through zero-specificity `:where(html)` rules, so `app.css`, a kept palette and the dark-brightness lift (`--dark-lift`) still win. `#root` holds the GOAT mark (`@goat2/shared/goatMark` geometry) and a 56 px hairline with an indeterminate sweep; `prefers-reduced-motion` stops the sweep. React's first commit replaces it. If the bundle
  never takes over, a "GOAT did not finish loading." line and a plain `<a href="">Reload</a>` appear after 15 s (CSS
  delay, English: nothing can localize before the bundle; GOAT 1 had the same recovery in `apps/web/src/lib/bootError.ts`).
- `apps/web/src/shell/BootScreen.tsx`: the React copy with the same classes. `useBootClock` sets `--goat-boot-t` to minus `performance.now()`, so the fade-ins continue on the page's timeline, and the motion controller (`motion/motionClock.ts`) puts the infinite sweep on start time 0 like every ambient loop; everything but the mark sits in `BootBelow` (absolutely placed under the centre), so the mark keeps its pixel. A phase line ("Starting GOAT…" / "Connecting to the GOAT host…") appears after 1.2 s; after 15 s a "This is taking longer than usual." line and a "Try again" button appear (CSS delay, no timers). The column under the mark scrolls on short windows. Try again reloads a desktop page (its preload hands the token back) and reconnects a `?host=` page in place (`bootRetry`; a reload there would lose the token `hostHttpBase.ts` scrubbed from the address).
- `InitialAccount` (HostProvider) shows `BootScreen phase="starting"`; the boot-time offline element is `BootDisconnected` (connecting with the hairline; without it, the host-down diagnostic, a "GOAT's local host stopped." line with the retry hint for a reasonless down report, or the device-refused line). The popout's Suspense fallback is the bare mark.
- `RestartProgressOverlay` is an opaque `goat-boot` surface: mark, hairline, the step copy, then the existing elapsed counter, Cancel and escape hatch. All `data-restart-*` hooks stay; the overlay takes focus when it appears, keeps Tab inside and gives focus back when it goes.
- Copy: five `app.boot.*` keys in all 9 locales.

## Review

Independent review (codex `gpt-6.3-astra`, high) of `5f03d7dfc8`: APPROVE, 0 P0 / 0 P1. Its three P2s (reload losing
a `?host=` token, "Connecting" forever on a reasonless host-down, the recovery column cut off on short windows), two
P3s (double phase alignment of the sweep, no focus capture in the restart overlay) and the GOAT 1 parity note (recovery
when the entry module never loads) are fixed and covered by `bootScreen.test.tsx`.

Round 2 on `94a8d0c964`: APPROVE, 0 P0 / 0 P1. Its two P2s (Try again should also re-read a stalled account status:
`bootRetry` now calls `refreshCloudAccountStatus()` with `reconnectNow()`; the HTML `href=""` drops a `#token=`
fragment: `theme-boot.js` turns that click into `location.reload()`) and its P3 (focus left on the body when the focused
Cancel disappears: Tab containment now runs on the window and pulls focus back into the overlay) are fixed in the final
head, with the gate fixes it needed (`exactOptionalPropertyTypes`, no manual `useCallback`: `holdFocus` is a module
function).

## Proof

- Handoff probe (Chromium, bundle held 1.5 s, both looks): mark at (625, 375, 30 px) in the HTML copy and in all three React samples; `#root` never empty; the sweep transform advances in the React copy.
- `apps/web/src/app/bootScreen.test.tsx`: 7 tests RED on the base (7 failing assertions) and GREEN on the change; 3 more
  added for the review fixes (reasonless host-down, in-place retry for `?host=`, the HTML reload) and focus assertions;
  round 2 added the theme-boot reload and the account re-read. They pin the boot colours to `app.css` and the Electron constants, the mark to the shared geometry, the CSP/footprint limits, the account hold, both offline states and the restart overlay.
- With the neighbouring suites (restart coordinators, theme-boot, host diagnostics, favicon, boot cache): 51/51. Desktop `mainBootNoReload`, `mainPostPaint`, `startupImportGraph`, `DesktopWindowAppearance`, `appearanceSafeMode`, `ElectronProtocol`: 39/39.
- Gates: `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n` (11,400 keys, 0 missing), `check-web-flat`, `check-frontend-layers --changed`, `check-discipline` (0), `git diff --check`; build and entry bundle in the PR body.
- `$dev-design` ui-lint static on the three changed UI files: 0 findings; copy-lint on the EN/KO strings: 0 findings.
- NOT RUN: a packaged Electron launch and a real update restart (Chromium with a mocked desktop bridge stands in; the Electron frame-0 colour code is unchanged).
- NOT RUN: `apps/mobile` (out of scope; owned by the Mobile Wave 1B lane).
