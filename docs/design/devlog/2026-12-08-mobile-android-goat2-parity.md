# Mobile Android GOAT 2 Parity — Lane A1 (App Shell, Navigation, Edge-to-Edge & Predictive Back)

## Goal

Align `apps/mobile` Android 15 (API 35) app shell, edge-to-edge system bars, workspace navigation, bottom tab clearances, formSheet geometry, workspace modal translucency, permissions, hidden-pane theme updates, and hardware/predictive Back behavior cleanly with GOAT 2 mobile screens — strictly scoped to Lane A1's file ownership (`app.config.ts`, `plugins/`, `App.tsx`, `Stack.tsx`, `features/workspace/`, `features/layout/`, `lib/`), leaving A2–A4 and Lane 1 surfaces untouched.

## Baseline & Audit Evidence

- **Baseline commit:** `025fedd378bb5a1d07f8ce21e608b21ce6a609fb` (`origin/goat2`, 2026-12-08)
- **Branch:** `goat2_mobile_android_goat2_parity`
- **Observed baseline checks:**
  - `scripts/disk-preflight.sh` -> ok
  - `pnpm --filter @goat/mobile typecheck` -> exit 0
  - `APP_VARIANT=development EXPO_NO_GIT_STATUS=1 npx expo prebuild --clean --platform android` -> exit 0; inspected generated `AndroidManifest.xml`, `styles.xml`, `colors.xml`, `values-night/colors.xml`, `MainActivity.kt`, `gradle.properties`

### Lane A1 Audit Findings (`path:line` at `025fedd378b` + Live Android 15 Emulator)

1. **`RECORD_AUDIO` stripped from generated AndroidManifest (`apps/mobile/app.config.ts:315,356,370`):**
   - `expo-image-picker` with `microphonePermission: false` invoked `withBlockedPermissions(["android.permission.RECORD_AUDIO"])`, emitting `<uses-permission android:name="android.permission.RECORD_AUDIO" tools:node="remove"/>` in `AndroidManifest.xml`, overriding `android.permissions` and `expo-audio`'s `recordAudioAndroid: true`.
   - Fixed by passing the same microphone usage string as `expo-audio` so `expo-image-picker` no longer blocks `RECORD_AUDIO` on Android while keeping iOS `Info.plist` unchanged. Verified `android.permission.RECORD_AUDIO` is present in the installed debug APK via `dumpsys package`.
2. **Android 15 edge-to-edge `KeyboardProvider`, window background, and system bar contrast scrims (`apps/mobile/src/App.tsx:215-231`, generated `styles.xml`):**
   - `App.tsx:227` passed only `statusBarTranslucent` to `<KeyboardProvider>` (missing `navigationBarTranslucent`), even though `gradle.properties` enables `edgeToEdgeEnabled=true` and Android 15 enforces edge-to-edge.
   - `App.tsx:217` called `setNavigationBarStyle(...)` without catching startup rejection when the activity is not yet attached.
   - Added `apps/mobile/plugins/withAndroidEdgeToEdgeTheme.cjs` to set `android:windowBackground="@color/app_window_background"` (`#ffffff` light / `#181818` dark synced to `generated-uniwind-default-theme-variables.json`) and disable Android 10–15 contrast scrims (`android:enforceNavigationBarContrast="false"`, `android:enforceStatusBarContrast="false"`, `tools:targetApi="q"`).
3. **Workspace modal edge-to-edge & `Stack.tsx` Android sheet corners (`apps/mobile/src/features/workspace/AccountMenuPopover.tsx:134`, `apps/mobile/src/Stack.tsx`):**
   - `AccountMenuPopover.tsx` `<Modal>` set `statusBarTranslucent` without `navigationBarTranslucent`, leaving the navigation bar undimmed on Android. Added `navigationBarTranslucent`; visually verified edge-to-edge dimming on Android 15 emulator.
   - `Stack.tsx` applied `sheetCornerRadius: 28` on only 2 Android `formSheet` routes while leaving 14 other `HORIZONTAL_FORM_SHEET_OPTIONS` routes inconsistent; unified via `ANDROID_FORM_SHEET_OPTIONS` (`sheetCornerRadius: 28` on Android only, iOS unchanged).
4. **Workspace tab bottom clearance & touch target parity on Android (`apps/mobile/src/features/workspace/BotsTabScreen.tsx`, `InboxTabScreen.tsx`, `LibraryTabScreen.tsx`, `WorkspaceTabHeader.tsx`):**
   - Bots, Inbox, and Library tabs hardcoded iOS `museDockBottomClearance(...)` (98–148dp) even though Android docks `AndroidWorkspaceNavigation` below the tab pane, causing excess dead whitespace and off-center empty states. Fixed via `resolveWorkspaceTabBottomClearance(...)` (`16dp` above the docked bottom bar on Android, iOS unchanged).
   - Updated `WorkspaceTabHeaderButton` `Pressable` `hitSlop` to `Platform.OS === "android" ? 5 : 3` (keeping iOS `44pt`; see P2 follow-up below regarding `GlassSurface` parent bounds).
5. **Android hardware Back & split-view detail navigation (`apps/mobile/src/features/workspace/WorkspaceRootScreen.android.tsx`, `LibraryTabScreen.tsx`, `android-workspace-tabs.ts`, `src/lib/android-workspace-navigation.ts`):**
   - `WorkspaceRootScreen.android.tsx` now uses `androidFallbackBackTab(enabled, tab)` so hardware Back falls back to `enabled[0]` if `"bots"` is hidden, and exposes `bottomSafeArea: insets.bottom` in `WorkspaceTabsContext`.
   - `LibraryTabScreen` now registers `useHardwareBack(Platform.OS === "android" && searchOpen, ...)` using `androidInlineSearchBackAction` so Back dismisses the keyboard / closes inline search before leaving Library.
   - Added `"GoatBot"` to `WORKSPACE_ROUTES` in `android-workspace-tabs.ts` and `androidWorkspaceDestinationAnimation` in `android-workspace-navigation.ts`.
6. **Live Android 15 Emulator Discovery — Hidden `<Activity>` tab stale theme styles (`apps/mobile/src/features/workspace/WorkspaceTabPanes.tsx`, `WorkspaceRootScreen.android.tsx`, `AndroidWorkspaceSidebar.android.tsx`):**
   - Live testing Light → Dark theme switching (`cmd uimode night yes`) on the Android 15 emulator revealed that previously visited workspace tabs kept inside React 19 `<Activity mode="hidden">` retained stale light-mode Uniwind colors when revisited in Dark mode (invisible black headers/logos/segmented-control labels on `#181818`).
   - Fixed by adding an optional `resetKey` prop to `WorkspaceTabPanes` (fed `${themeAppearance}:${themeId}:${systemColorsActive ? "1" : "0"}` by `WorkspaceRootScreen.android.tsx` and `AndroidWorkspaceSidebar.android.tsx`) that preserves the currently visible tab while evicting hidden panes on theme change so they mount fresh with the new theme on next visit. Re-verified live on Android 15 emulator: all 4 tabs (`Bots`, `Threads`, `Inbox`, `Library`) and `Settings` render crisp Dark mode with zero JS errors.

## Decisions

- **Strict Lane A1 boundary:** All edits stay within `apps/mobile/app.config.ts`, `apps/mobile/plugins/`, `apps/mobile/src/App.tsx`, `apps/mobile/src/Stack.tsx`, `apps/mobile/src/features/workspace/`, and `apps/mobile/src/lib/`. Out-of-scope surfaces owned by lanes A2–A4 and Lane 1 are untouched.
- **No `expo` runtime imports in pure workspace state helpers:** Placed `resolveWorkspaceTabBottomClearance`, `androidFallbackBackTab`, and `androidInlineSearchBackAction` in `workspace-tabs-state.ts` (re-exported by `android-workspace-tabs.ts`) so existing Node/jsdom tests that mock `WorkspaceMuseDock` without defining `__DEV__` continue to pass unchanged.
- **RN 0.88 `StatusBar` API:** RN 0.88 removed `translucent`/`backgroundColor` props from `StatusBar` TypeScript types because edge-to-edge is native; kept `<StatusBar barStyle={...} />` and configured window background and contrast scrim disablement in `AppTheme` via `withAndroidEdgeToEdgeTheme.cjs`.

## Independent Review

- **Reviewer:** Codex `gpt-6.1-terra` (`reasoningEffort: "xhigh"`), read-only pre-PR review (Round 1)
- **Verdict:** `NO P0/P1 FINDINGS` (verified strict Lane A1 boundary, zero A2–A4 or iOS-only file edits).
- **Non-blocking P2 fix-forwards recorded:**
  - `WorkspaceTabPanes.tsx`: evicting hidden panes on theme change resets local tab state (e.g. Library search/segment) unlike GOAT 1's persistent `<Activity>` panes — intentional tradeoff until Uniwind propagates theme updates through hidden `<Activity>` subtrees on Android.
  - `WorkspaceTabHeader.tsx:112-118`: `Pressable` `hitSlop` inside a 38dp `<GlassSurface>` parent cannot expand touch hits past the parent bounds on Android; expanding the hit box requires coordinating with Lane A2 (`GlassSurface`).
  - `App.tsx:214-222`: `.catch(() => {})` prevents unhandled rejection if the Android Activity is not yet attached on startup, without retrying on resume/attach.

## Verification Proofs

- Red-first tests:
  - `plugins/withAndroidEdgeToEdgeTheme.test.mjs`, `src/lib/androidEdgeToEdge.test.ts`, `src/features/workspace/android-workspace-tabs.test.ts` (failed before implementation, passed after)
  - `src/features/workspace/WorkspaceTabPanes.test.tsx` (failed before `resetKey` eviction fix, passed after)
- `pnpm --filter @goat/mobile typecheck` -> exit 0
- `pnpm --filter @goat/mobile exec vp test run` on Lane A1 suites (`plugins/`, `src/features/workspace/`, `src/features/layout/`, `src/lib/android-workspace-navigation.test.ts`, `src/lib/androidEdgeToEdge.test.ts`, `app.config.test.ts`, `src/colorClassCoverage.test.ts`, `src/dependency-graph.test.ts`) -> all passed, 0 failures
- `pnpm --filter @goat/mobile exec vp test run src/reactCompilerCoverage.test.ts` -> 1685/1685 passed (0 bailouts)
- `pnpm check:ratchets` -> exit 0 (25/25 pass, 0 regressions)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings (verified on final commit HEAD)
- Live Android 15 (API 35) `arm64-v8a` dev-client APK build (`./gradlew :app:assembleDebug --max-workers=4 --no-daemon`) + emulator boot & visual screenshot audit across Light & Dark (`Bots`, `Threads`, `Inbox`, `Library`, `Settings`, `AccountMenuPopover`, hardware Back from Inbox -> Bots) -> verified 0 `ReactNativeJS:E` / `AndroidRuntime:E` errors and `RECORD_AUDIO` present in APK manifest.
- Exact-head iOS Simulator boot (`#4567`) -> verified on final commit HEAD (past splash screen into live UI with 0 JS errors).

NOT RUN: Full Rust workspace `cargo test --workspace` (no Rust files touched); full `apps/mobile` 400+ test suite (ran targeted workspace/layout/plugin/nav/app-config/coverage/ratchet suites); Android Release APK/AAB signing; iOS Release/TestFlight build.
