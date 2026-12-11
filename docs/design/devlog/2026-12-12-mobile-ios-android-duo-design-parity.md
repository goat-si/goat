# Stage 3 Devlog — Cross-Platform Mobile Design Parity (iPhone, Android, Galaxy Z Fold & iPhone Duo)

## Goal
Unify adaptive layout geometry, Layered Neutral surface hierarchy, Android/iOS header overflow & title density,
composer chrome proportions, monospace typography, and 44pt/48dp accessibility touch floors across iPhone,
Android phones, Galaxy Z Fold (600–839dp), iPhone Duo (`669×951` / `951×669` / `466×678`), and large tablets
(`>= 840dp`), while preserving each OS's native primitives (UIKit Liquid Glass vs Jetpack Compose Material 3).

Related PRD: `docs/design/2026-12-12-mobile-ios-android-duo-design-parity-prd.md`.
Stacked on: PR #5330 (`perf/android-oneui-foldable-opt`, `137aaed8a2e`).

## Decisions
- **Single Android cutout coordinate basis & root-space hinge alignment**: `deriveLayout()` takes explicit
  `horizontalSafeArea` (sourced from `safeAreaInsets.left + safeAreaInsets.right` on Android) so split/rail
  breakpoints (`600dp` / `840dp`) and foldable keyboard sidebar collapse (`< 840dp` only) share one exact
  `usableWidth` frame. `alignListPaneToHinge()` keeps `hinge.x` and `listPaneWidth = hinge.x - leadingWidth`
  in the un-inset root coordinate system (matching `AndroidHingeObserver`) while applying `leftInset`/`rightInset`
  solely to usable-space eligibility checks.
- **iPhone Duo proportions**: Tightened `DUO_PORTRAIT_SIDEBAR_WIDTH` from `350` to `300` (matching the `280pt`
  `WorkspaceSidebarTabs` pill with symmetrical 10pt margins), sized landscape Duo from `usableWidth` under the
  vertical bar (preserving `.division` precedence), and raised `ANDROID_READING_MAX_WIDTH` from `640` to `760`.
- **Layered Neutral Dark hierarchy**: Android default/material-you fallback dark `--color-header` changed from
  `#262626` (inverted above `#181818` screen) to recessed `#141414` matching iOS dark `--color-drawer`, while
  preserving dynamic Material You system tonal roles (`surfaceContainerHigh`) when active. `WorkspaceEmptyDetail`
  uses `bg-screen` and unified `"new thread"` copy across platforms; Android sidebar list restored `6px`
  horizontal padding so selected pills never clip against card edges.
- **Single Android overflow menu & context-aware budget**: Replaced binary `600dp` split with a 3-tier budget
  accounting for width, `leadingSlotCount` (`onBack` + `leading`), `trailingSlotCount`, and `fontScale` (plus
  an `effectiveWidth < 180` cap even for `<=2` actions). `mergeAndroidHeaderOverflowMenu` remaps overflow
  (`o:<n>`) and caller items/groups (`m:<n>` / `g:<n>`) into disjoint generated IDs with disabled/loading
  dispatch guards, merging into the last `ellipsis` menu in `AppBar.android.tsx` to eliminate double `more_vert`.
- **Composer & Duo Bot parity**: Added `MOBILE_COMPOSER` tokens in `designTokens.ts`, fixed portrait Duo
  dictation-toolbar `size` omission in `ThreadComposer`, wired `useSidebarWorkspaceTabs() === "picker"` and
  `useDuoBottomBarInset()` into `GoatBotScreen`/`GoatBotComposer` via `goatBotComposerBottomPadding` without
  double-counting safe area, and added subtle Android L3 `elevation: 2` on `ComposerSurface`.
- **Monospace & touch floors**: Switched `THREAD_LIST_V2_MONO_FONT` to `Platform.select({ ios: "Menlo", default: "monospace" })`
  and enforced explicit `min-h-[44px] android:min-h-[48px]` (and `min-w` on Retry/EmergencyStop) across
  `ThreadListV2Section`, `ThreadListV2PendingRow`, `ThreadListBotsFold`, `WorkspaceMuseDock`, and
  `MobileComputerUseEmergencyStop`.

## Review Gates
- **A-Gate (`codex` / `gpt-6.1-terra` high)**: Round 1 `REQUEST_CHANGES` (1 P1 + 5 P2s), Round 2 `REQUEST_CHANGES`
  (1 P1 root-coordinate hinge alignment + 3 P2s), Round 3 **APPROVE**.
- **C-Gate (`codex` / `gpt-6.1-terra` high)**: Round 1 **APPROVE** at `13f4d482c88` (0 P0/P1 findings; 3 P2
  items — `AndroidScreenHeader` resize threshold comparison + `leadingSlotCount` + `ThreadListBotsFold` explicit
  `min-h-[44px] android:min-h-[48px]` — fixed immediately on this branch).

## Verification Proofs
- `pnpm --dir apps/mobile typecheck`: exit 0.
- Full Stage 3 suites: 14 vitest files, **1,954 / 1,954 passed** (`reactCompilerCoverage`: **1,830 / 1,830, 0 bailouts**;
  `colorClassCoverage`: 7/7; `platformExportsCoverage`: 1/1; `layout.test.ts`: 37/37; `headerMenu.android.test.ts`: 9/9;
  `AndroidScreenHeader.android.test.tsx`: 4/4; `mobileThemeVariables.test.ts`: 4/4; `goatBotComposerInsets.test.ts`: 5/5;
  `android-workspace-navigation-colors.test.ts`: 9/9; `mobileTheme.test.ts`: 26/26; `materialYouTheme.test.ts`: 2/2;
  `WorkspaceMuseDock.test.tsx`, `ThreadListBotsFold.test.tsx` 12/12, `MobileComputerUseEmergencyStop.test.tsx`) +
  re-verified targeted `typecheck`, 5 test suites (33/33), and React Compiler compilation of `AndroidScreenHeader.tsx`
  and `ThreadListBotsFold.tsx` after the 3 C-Gate P2 fixes.
- `pnpm run check:i18n`: exit 0; `pnpm run check:ratchets`: exit 0 (`mobile-file-lines-over-1000`: 26/26,
  `AdaptiveWorkspaceLayout.tsx` 991 lines, `ThreadNavigationSidebar.tsx` 996 lines); `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Live screenshots captured on physical unfolded Galaxy Z Fold4 (`1812×2176`, Android 16 / One UI 8.0) and paired
  `GOAT Dev iPhone` (`pairing.accepted: true`), confirming single merged `more_vert` button, 18sp headline title,
  6px sidebar pill margins, elevated composer pill, slim `52dp` rail, and iOS parity.

## NOT RUN
- Physical iPhone Duo hardware / iOS 27 Duo simulator runtime verification (verified via `layout.test.ts` and
  `goatBotComposerInsets.test.ts` unit coverage plus live `GOAT Dev iPhone` paired run).
- Full Android release R8 APK build on Linux CI host.
