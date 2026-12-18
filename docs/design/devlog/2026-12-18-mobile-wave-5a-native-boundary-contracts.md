# 2026-12-18 — Mobile Wave 5A: Narrow-Host 44pt Guard, Native Boundary Contracts (`MNB-04`..`MNB-09`), Android Compose Insets (`F5`)

- **Base SHA (`origin/goat2`):** `f1705a93bbe3eeebbd3dab3bd824f0561d55f3f9`
- **Lane class:** C3 (`$cxc-loop` P→A→B→C→D, parallel Astra + Opus A-Gate & C-Gate)

## Scope & Wiring Summary

1. **iPad Narrow-Host `<318pt` `GoatSidebarTabBarView.swift` 44pt Touch-Target Guard (`MNB-05`)**
   - `apps/mobile/modules/goat-native-controls/ios/GoatSidebarTabBarView.swift`:
     - Extracted deterministic `SidebarTabBarLayoutMetrics.compute(...)` preserving exact layout at `>= 318pt` (5 tabs + Compose), compressing chrome smoothly (`horizontalMargin 12->4`, `pillInsetX 6->2`, `composeGap 10->4`, `composeSize 52->44`) down to `280pt` with zero scrolling and `>= 44x44pt` on every button, and activating a horizontally scrollable pill (`legacyScrollView`) below `280pt` (with selection-change + layout scroll sync and width-recovery Compose visibility) so no button ever shrinks below `44pt`.
     - Added dynamic narrow-host fallback on iOS 26+ Liquid Glass (`!usesLegacyRecessedBar`) when `floor(bounds.width) < liquidGlassMinimumWidth(...)`, plus bounded `layoutCompose(alongside:)` clamping and a single `resolvedGlassTrailingConstant()` applied before `super.layoutSubviews()`.
   - `apps/mobile/modules/goat-native-controls/tests/swift/run-sidebar-tabbar.sh` + `sidebar-tabbar-main.swift`:
     - macabi UIKit Swift harness verifying exact `>= 318pt` preservation, full narrow/wide width sweeps (`90pt..420pt`, 4 & 5 tabs, Compose on/off), real `UIButton` frames `>= 44x44pt`, scroll-to-selected sync & offset reset, degenerate-width Compose recovery, and iOS 26+ narrow-host fallback.

2. **Native Token & Icon Coverage Gate (`MNB-09`)**
   - `apps/mobile/src/colorClassCoverage.test.ts`:
     - Kept full `apps/mobile/modules/` Swift walk and expanded bans to `#007AFF` alongside `.systemBlue` and `"sparkles"`.
     - Added Kotlin production scan (`android/src/main/**/*.kt`) banning hardcoded accent blues (`0xFF007AFF`, `0xFF2563EB`, `0xFF3B82F6`, `0xFF1D4ED8`, `#007AFF`, `#2563EB`, `Color.Blue`, `Color.BLUE`) and `"sparkles"` / `AutoAwesome` while allowing `Color.blue(int)` channel extraction.
     - Added Android XML drawable scan (`android/src/main/res/drawable*/**/*.xml`) distinguishing monochrome tint masks (`#000`, `#000000`, `#FF000000`, `#FFF`, `#FFFFFF`, `#FFFFFFFF`) from hardcoded accent colors, blocking sparkles paths/strings, and asserting `goat_bots.xml` uses `GOAT_BOT_UNIFIED_CONTOUR`.
     - Added synthetic violation/allowlist fixture assertions for all three scanners.

3. **Tier 0 RN↔Native Boundary Contract Suite (`MNB-04`..`MNB-08`)**
   - `apps/mobile/src/features/workspace/workspace-tabs-state.ts`:
     - Exported React-Native-free production `resolveWorkspaceChrome(...)` alongside `workspaceUsesColumns` (preserving `AdaptiveWorkspaceLayout.tsx` at 999 lines and 0 new layer edges) and wired it directly into `useSystemWorkspaceTabBar.ts`, `WorkspaceRootScreen.tsx`, `WorkspaceRootScreen.android.tsx`, `WorkspaceNativeTabs.ios.tsx`, and `AdaptiveWorkspaceLayout.tsx`.
   - `apps/mobile/src/native/mobileNativeBoundaryContracts.test.ts`:
     - Fast zero-mock Node contract suite covering `MNB-04` (coordinate-frame separation & stale rotated fold rejection), `MNB-05` (exact single active primary chrome surface across 10 Phone/iPad/Android/Duo configurations), `MNB-06` (single-axis bottom clearance, zero double-counting), `MNB-07` (single-commit transitions, cancelled swipe = 0 pops, late duplicate = 0 pops, screen reconciliation & Android tab reset idempotency), and `MNB-08` (`composerEditorRevision` stale-revision / stale-`replaceRevision` rejection + `workspaceTabsReducer` search scroll-anchor preservation).

4. **Android Compose `consumeWindowInsets` Explicit Guard & API <= 29 Compat Dispatch (`F5`)**
   - `apps/mobile/modules/goat-native-controls/android/src/main/java/expo/modules/goatnativecontrols/GoatWorkspaceNavigationModule.kt`:
     - Extracted `configureWorkspaceNavigationComposeView(composeView)` setting explicit `composeView.consumeWindowInsets = false` prior to `setContent` with edge-ownership documentation (React Native `SafeAreaProvider` owns system-bar insets; `NavigationBar` uses `WindowInsets(0)` and `rail()` consumes explicit JS safe-area props).
   - `apps/mobile/modules/goat-native-controls/android/build.gradle`:
     - Declared `androidx.core:core:1.17.0` and `androidx.compose.foundation:foundation-layout-android:1.10.6`.
   - `apps/mobile/plugins/withAndroidCompatInsetsDispatch.cjs` + `withAndroidCompatInsetsDispatch.test.mjs` + `apps/mobile/app.config.ts`:
     - Wired `if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) { ViewGroupCompat.installCompatInsetsDispatch(window.decorView) }` idempotently in `MainActivity.onCreate` alongside existing `MainActivity` plugins.
   - `apps/mobile/modules/goat-native-controls/android/src/test/java/expo/modules/goatnativecontrols/GoatWorkspaceNavigationInsetsTest.kt`:
     - Robolectric `@Config(sdk = [28])` tests verifying explicit `consumeWindowInsets == false` and API 28 control-vs-treatment sibling `WindowInsetsCompat` dispatch when a child returns `WindowInsetsCompat.CONSUMED`.

## Gate History

- **A-Gate Round 1 (Astra + Opus):** Both returned `REVISE` (Astra: 2 P1, 3 P2; Opus: 3 P1, 7 P2, 4 P3). All P1s and actionable P2/P3s were incorporated before Build.
- **C-Gate Round 1 (Astra + Opus):** Opus returned `APPROVE` (0 P0, 0 P1); Astra returned `REVISE` (0 P0, 1 P1: runtime UIKit button-size + Compose room guard in Liquid Glass `onContentLayout` + narrow→wide→narrow recovery test; 2 P2: Kotlin `0xFF007AFFL` suffix + XML whitespace/single-quote attributes). Fixed all findings plus `pnpm check:ratchets` regressions (`resolveWorkspaceChrome` moved into `workspace-tabs-state.ts`, keeping `AdaptiveWorkspaceLayout.tsx` at 999 lines and 0 new layer edges).
- **C-Gate Round 2 (Astra + Opus):** Astra returned `APPROVE` (0 P0, 0 P1, 1 P2: strict `< 44` check); Opus returned `REVISE` (0 P0, 1 P1: partial mock needed in `AdaptiveWorkspaceLayout.perf.test.tsx`). Fixed partial mock + strict `< 44` check + scroll-preservation relayout test.
- **C-Gate Round 3 (Astra + Opus):** Opus returned `APPROVE` (0 P0, 0 P1); Astra returned `REVISE` (0 P0, 1 P1: avoid masking individual button height with `max(..., row.height)`). Restored direct `buttons.map(\.bounds.height).min() ?? row.height` and added a `43.5pt` button height inside `48pt` row regression test.
- **C-Gate Round 4 (Astra + Opus):** **BOTH Astra and Opus returned `APPROVE` (0 P0, 0 P1).**

## Verification Proofs (Final HEAD)

- `apps/mobile/modules/goat-native-controls/tests/swift/run-sidebar-tabbar.sh`: PASS
- `pnpm --filter @goat/mobile typecheck`: PASS
- `pnpm --filter @goat/mobile exec vp test run src/native/mobileNativeBoundaryContracts.test.ts src/colorClassCoverage.test.ts plugins/withAndroidCompatInsetsDispatch.test.mjs src/features/workspace/ src/features/layout/`: PASS
- `pnpm check:ratchets`: PASS (`exit 0`, 0 regressions across all ratchets including `mobile-file-lines-over-1000: 26/26` and `frontend-layer-violations: 0/0`)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS
- **Local iOS Simulator Release Hermes Proof (paired to isolated seeded GOAT Dev host via `scripts/mobile-paired-e2e.ts` + GOAT Phone Use):**
  - `GOAT Dev iPhone` (iOS 27.0): booted past splash with zero JS errors, paired to seeded host, verified populated Priority list + single floating MuseDock (`MNB-05`), zero duplicate tab chrome.
  - `iPad mini (A17 Pro)` (iOS 27.0, `744x1133pt` portrait -> `280pt` narrow split sidebar): booted & paired cleanly, verified Liquid Glass `GoatSidebarTabBarView` stays active with `>= 44pt` buttons inside the `280pt` column alongside populated detail pane.
  - `iPad mini (A17 Pro)` (`--legacy-ios25-preview` JS Split): verified centered Recessed Precision capsule bar with `legacyScrollView` + `SidebarTabBarLayoutMetrics`, zero clipping/overlap.
  - All simulators shut down (`xcrun simctl shutdown all`) and scratch PNGs removed after PR evidence upload.
- `NOT RUN:` Android Gradle Robolectric unit tests (`./gradlew :goat-native-controls:testDebugUnitTest`) and Android emulator run — local macOS host has no Android SDK/Gradle; verified by `ci:mobile` on `lidge`.
