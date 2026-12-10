# P0 Performance & Cold-Start Quick Wins (Mobile Deferred Boot, ASCII Bundles + CSS Scrollbar Containment, Signed Feed Serial + AppTranslocation)

## Goal
Deliver three clean-room cold-start, rendering-performance, and desktop auto-updater hardening wins on `goat2`:
1. Defer heavy React Native `App` module graph evaluation in `apps/mobile/index.ts` behind a lightweight Frame-0 bootstrap root (`apps/mobile/src/deferredAppRoot.tsx`) while holding the native splash screen eagerly and keeping Hermes safety and Expo root registration intact.
2. Emit pure 1-byte ASCII minified bundles with preserved function names (`keepNames: true`, `charset: "ascii"`) for Electron main/preloads (`apps/desktop/scripts/bundle-main.ts`) and web production JS chunks (`apps/web/vite.config.ts`), and contain CSS `scrollbar-color` inheritance in `apps/web/src/app.css` so hover/scroll toggles never cascade inherited style recalculations across deep child subtrees or embedded `<iframe>` elements.
3. Add monotonic positive-integer `serial` anti-rollback/anti-replay enforcement to signed desktop update feeds (`scripts/release/desktop-feed.ts`, `scripts/release/verify-release-artifacts.ts`, `apps/desktop/src/updates/feedSerial.ts`, `apps/desktop/src/updates/ElectronUpdaterAdapter.ts`, `apps/desktop/src/updates/desktopUpdateBackend.ts`) and harden macOS `AppTranslocation` detection with short-circuit path detection, pre-download fail-fast (`DesktopUpdates.ts`), and locale-safe actionable native menu notices (`menuUpdateCheck.ts`, `desktopUpdatesHelpers.ts`).

## Baseline & Audit Evidence
- Baseline: `origin/goat2` @ `97315b2ae3d` (observed 2026-12-11).
- **Mobile entry (`apps/mobile/index.ts:13`, observed)**: statically imported `App` from `./src/App` before `registerRootComponent`, forcing synchronous evaluation of the entire mobile screen/provider graph before Frame-0 registration; `SplashScreen.preventAutoHideAsync()` only ran inside `apps/mobile/src/App.tsx:86`.
- **Desktop bundle (`apps/desktop/scripts/bundle-main.ts:33-37`, observed)**: `minify: false` and no `charset: "ascii"` left `dist/main.js` at `200,367` bytes (already 367 bytes over `BOOT_BUDGET_BYTES = 200_000` in `apps/desktop/src/bootBundle.test.ts:10`) with 122 non-ASCII characters across 4 main chunks plus 91 in `preview/guestPreload.cjs`, forcing V8 to promote whole chunks from 1-byte `SeqOneByteString` to 2-byte UTF-16.
- **Web CSS `scrollbar-color` (`apps/web/src/app.css`, observed)**: `iframe` elements inside GOAT 2 scroll containers inherited `transparent transparent` at rest and flipped to `auto` on hover because `:where(:not(iframe))` skipped `iframe` without pinning `iframe` at `auto`; `[data-v1] .chat-markdown pre` and `[data-v1] .scrollbar-on-hover` lacked explicit direct-child pins to stop inherited `scrollbar-color` propagation on hover/focus/scroll. `apps/web/src/v1/index.css` stays untouched to preserve `scripts/v1-lift.py --check`.
- **Desktop updater (`apps/desktop/src/updates/`, `scripts/release/desktop-feed.ts`, observed)**: signed manifests had `channel` + 365-day `expiresAt` but no monotonic `serial` floor to reject replayed older signed manifests; `detectDesktopUpdateInstallationReason` probed filesystem writability before checking `/AppTranslocation/` (case-sensitively); `DesktopUpdates.download()` and `menuUpdateCheck.ts` still offered and ran full downloads on translocated/read-only macOS installs before failing at staging.

## Decisions
- **Mobile deferred boot**: Keep `render-counter-entry`, `fatal-error-recorder-entry`, `simulator-notifications-entry`, `react-native-gesture-handler`, `featureFlags`, `LogBox`, and an eager `SplashScreen.preventAutoHideAsync()` in `apps/mobile/index.ts`. Use `createDeferredAppRoot` (`apps/mobile/src/deferredAppRoot.tsx`) with literal `require("./src/App")` in `index.ts` so Metro bundles `App` and `apps/mobile/src/hermesRuntimeSafety.test.ts` continues walking the full module graph. Propagate module-load errors directly to `fatal-error-recorder-entry` instead of swallowing them behind the splash screen.
- **Desktop & web ASCII bundles**: Enable `minify: { compress: true, mangle: { keepNames: true } }`, `charset: "ascii"`, `keepNames: true` in `apps/desktop/scripts/bundle-main.ts` (shrinking `main.js` from `200.4 KiB` to `126.4 KiB` and total main+lazy bytes from `1.84 MB` to `1.17 MB`, with 0 non-ASCII characters across all main and preload bundles) and `charset: "ascii"` in `apps/web/vite.config.ts`.
- **Signed feed monotonic `serial`**: Stamp epoch-seconds `desktopFeedSerial(builtAt)` in release feed assembly, covered by Ed25519 `canonicalDesktopFeedPayload`. Enforce `requireFeedSerial: options.isPackaged` in `desktopUpdateBackend.ts` and atomic check-and-advance (`admitFeedSerial`) in `apps/desktop/src/updates/feedSerial.ts` backed by Node/Electron built-in `node:sqlite` (`desktop-update-feed-serial.sqlite`, initialized via `0o600` temp file + atomic `link`, OS kernel `BEGIN IMMEDIATE` transactions with automatic crash release, `PRAGMA quick_check` + strict schema/row validation, fail-closed on symlink/0-byte/corrupt files, and process-wide same-path serialization). Broken manifests missing a required artifact signature or exceeding `maxDownloadBytes` do not advance the persisted floor.
- **macOS `AppTranslocation`**: Case-insensitive `isMacAppTranslocatedPath` short-circuits `detectDesktopUpdateInstallationReason` before FS probes, `DesktopUpdates.download()` fails fast pre-download with `error_translocated_or_readonly` (`canRetry: false`), and `menuUpdateCheck.ts` resolves installation notice IDs through the active translator (`resolveInstallationNoticeId`) so both English and localized installs show `[OK]` with the actionable notice (`Move GOAT to Applications and reopen it`) without offering a doomed download.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e5fea4a8` | local perf lane | P0 perf & cold-start quick wins (3 slices) | committed from base `97315b2ae3d` (2026-12-11) |

## Verification Proofs
- RED-first proofs run before implementation on baseline `97315b2ae3d` (all new assertions failed prior to fixes).
- `pnpm --filter @goat2/desktop build`: PASS (`boot: main.js 126.4 KiB, 53 modules; 12 lazy chunks`; 0 non-ASCII chars across all main & preload chunks).
- `pnpm --filter @goat2/desktop test`: PASS (`1469 passed, 0 failed, 5 Linux-only skipped` in 24s, including `feedSerial.test.ts` 8/8 with cross-process OS lock suspension + `SIGKILL` auto-release test, `bootBundle.test.ts` 8/8, `secretRedactionDist.test.ts` 1/1, `translocatedDownload.test.ts`, `detectUpdateEnvironment.test.ts`, `menuUpdateCheck.test.ts`, `desktopUpdateBackend.signedFeed.test.ts`).
- Electron runtime SQLite smoke (`ELECTRON_RUN_AS_NODE=1` importing `feedSerial.ts`): PASS (`v1: 100, rolledBack: true, v2: 100`).
- `pnpm --filter @goat/mobile exec vp test run src/deferredAppRoot.test.tsx src/hermesRuntimeSafety.test.ts src/features/home/splash-screen-coordinator.test.tsx`: PASS (3 files, 10/10 passed).
- `pnpm --filter @goat2/web exec vp test run src/shell/overlayScrollbars.browser.test.ts`: PASS (Chromium browser suite, 12/12 passed).
- `node --test scripts/release/desktop-feed.test.ts scripts/release/verify-release-artifacts.test.ts`: PASS (11/11 passed).
- `pnpm -r typecheck`: PASS (exit 0 across all workspace packages).
- `pnpm check:ratchets`: PASS (`file-lines-over-1000: 0 / 0`, all ratchets pass).
- `pnpm check:i18n`: PASS (9 locales, 0 missing, 0 layout issues).
- `pnpm check:parity`: PASS (0 findings).
- `python3 scripts/v1-lift.py --check`: PASS (0 problems).
- iOS Simulator Hermes E2E (`APP_VARIANT=development PEN_CHANNEL=dev`, Release `GOAT2Dev.app`, `Hermes JavaScript bytecode, version 99`, paired via `scripts/mobile-paired-e2e.ts --platform ios --open-thread fix` against isolated scratch GOAT Dev host, observed and captured via GOAT Phone Use, plus cold relaunch after terminate): PASS — booted past splash into live populated thread and paired Home UI with `0` React Native JS error/fault log entries; simulator shut down and temporary iOS build artifacts removed afterward.
- Independent review (`gpt-6.1-terra`, `xhigh`): Round 1 (2 P1, 3 P2 fixed), Round 2 (2 P1 fixed), Final clearance on `node:sqlite` OS-locked `feedSerial.ts`: **0 P0 / 0 P1**.
- `NOT RUN:` Rust workspace suites (no Rust files modified); Windows/Linux native execution of `node:sqlite` cross-process lock test (verified on macOS locally; cross-platform CI covers Linux/Windows).

## Open Gaps
- Signed feed serial bootstrap remains trust-on-first-use (TOFU) for the first packaged manifest serial; a future pinned minimum build serial can tighten initial bootstrap if desired.
- Validly signed manifests whose remote artifact payload fails signature/hash verification during download remain an operational release-recovery concern (already prevented from poisoning the floor when the manifest itself omits a required artifact signature or exceeds `maxDownloadBytes`).
