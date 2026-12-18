# Recessed Precision Wave 4B — Android Phone, Tablet/Foldable & Older API (24–28) Compatibility

## Goal
Resolve the 4 Android-exclusive P1 defects and P2 older-API/tint gaps surfaced by Astra's Android audit on `origin/goat2` (`ac4529f02aa`) without touching any Wave 4A iOS/iPad or shared layout files:
1. Replace the native Android `sparkles` drawable (`goat_bots.xml`), hardcoded blue inbox badge, hardcoded English labels, and `< 12sp` font floor in `GoatWorkspaceNavigationModule.kt` + `AndroidWorkspaceNavigation.android.tsx` (`P1-4`).
2. Make the Android navigation rail destination list vertically scrollable when constrained (e.g. `< 320dp` / `292dp` horizontal fold band) so `Settings` is never clipped or unreachable (`P1-1`).
3. Fix narrow Android header action overflow, `< 48dp` compact button touch targets, and narrow `204dp` compact sidebar search text budget across `AndroidScreenHeader.tsx`, `headerMenu.android.ts`, `IconButton.android.tsx`, `AppBar.android.tsx`, `SearchField.android.tsx`, and `TerminalHeader.tsx` (`P1-3`).
4. Respect horizontal safe-area / display cutout insets on edge-touching Android app bars and apply explicit Recessed Precision focus tint on `AppBar.android.tsx` and `WorkspaceSearchField.tsx` (`P1-2` Android-exclusive slice).
5. Extend Android navigation bar theme synchronization in `GoatNativeControlsModule.kt` to API 24–28 so older Android versions synchronize light/dark bar surfaces and icon contrast with the app theme rather than staying locked to launch system theme (`P2`).

## Baseline & Audit Evidence
- Baseline commit: `ac4529f02aa` (`origin/goat2`, observed now via `git rev-parse HEAD`).
- Worktree branch: `goat/a523b39d` (branched directly from `origin/goat2`).
- Preflight: `bash scripts/disk-preflight.sh` -> exit 0 (observed now).
- **A-Gate (Parallel Full-Access Astra `gpt-6.3-astra` & Opus `anthropic/claude-opus-5-5`)**: zero P0s, zero forbidden-file conflicts; all P1/P2 refinements incorporated prior to Phase B.
- **C-Gate Round 1 & Round 2 (Parallel Full-Access Astra & Opus)**:
  - Opus Round 1: **APPROVE** (0 P0, 0 P1).
  - Astra Round 1 -> 3 P1 fixes applied & verified -> Astra Round 2: **APPROVE** (0 P0, 0 P1):
    - Replaced `size-12` (`42dp` under `14dp` rem) with explicit `size-[48px]` (`48dp`) on Android clear button in `WorkspaceSearchField.tsx`, and sized `AndroidScreenHeader` loading slot to `slotWidth`.
    - Hardened `androidHeaderInsets.android.ts` to bypass `measureInWindow` when inset-free (zero extra renders on `690 -> 720 -> 640`), store only resolved `{ left, right }` overlap, and remeasure on `windowWidth`/cutout changes with a generation guard rejecting stale callbacks.
    - Added Android-only `SearchField.android.tsx` + `SearchField.android.test.tsx`: below `148dp` width (`100dp` slot inside `204dp` compact sidebar at `22px` font scale), hides the decorative magnifier and tightens padding/gap (`6dp`/`4dp`), retaining `64dp` for text input and `>= 48dp` dynamic `clearHitSlop` across all `baseFontSize` values.
    - Removed unused `horizontalInsets` prop from `NativeAppBar.android.tsx`, tested real hex->ARGB contrast in `AndroidWorkspaceNavigation.android.test.tsx`, renamed `lightIcons` -> `lightNavigationBar`, and asserted real `WindowCompat.getInsetsController(...).isAppearanceLightNavigationBars` in `NavigationBarStyleSyncTest.kt`.

## Decisions
- Keep `android-workspace-navigation-colors.ts`, `App.tsx`, `AppBar.types.ts`, `colorClassCoverage.test.ts`, and `src/i18n/translations/*.json` untouched to honor Wave 4B's strict Android-exclusive write scope (zero overlap with Wave 4A or shared ratchets).
- Use semantic `--color-attention` + WCAG AA contrast foreground (`themeColorWithContrast(..., 4.5)`) for `attentionColor`/`attentionContentColor` matching the phone bottom dock (`WorkspaceMuseDock.tsx:289`), with Recessed Precision fallbacks in Kotlin (`0xFF9A4708` / `0xFFFCD34D`), zero hardcoded blue.
- Keep `GoatPenStartupPackage.kt:49` untouched in Wave 4B because it is an unrelated baseline Android startup regression from `#6258` outside Wave 4B deliverables; report it explicitly in Open Gaps.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a523b39d` | Wave 4B Android lane | Android-exclusive Recessed Precision & API 24–28 compat | branched from `ac4529f02aa` (2026-12-18) |

## Verification Proofs
- `bash scripts/disk-preflight.sh` -> exit 0 (observed now).
- `pnpm --filter @goat/mobile typecheck` -> exit 0 (observed now).
- Targeted Android Vitest suites (14 files: `AndroidScreenHeader.android.test.tsx`, `headerMenu.android.test.ts`, `IconButton.android.test.tsx`, `androidHeaderInsets.android.test.ts`, `AppBar.android.test.tsx`, `SearchField.android.test.tsx`, `androidButtonAccessibility.test.tsx`, `AndroidWorkspaceNavigation.android.test.tsx`, `androidNativeDrawables.android.test.ts`, `WorkspaceSearchField.android.test.tsx`, `TerminalHeader.close.test.tsx`, `colorClassCoverage.test.ts`, `i18n/catalogs.test.ts`, `freezeGuard.test.ts`) -> 14/14 files, 82/82 tests passed (observed now).
- Additional Android suites (`AndroidWorkspaceSidebar.android.test.tsx`, `android-workspace-navigation-colors.test.ts`, `android-workspace-navigation.test.ts`, `HomeHeader.android.test.tsx`, `ThreadsTabHeader.search.test.tsx`, `WorkspaceTabHeader.test.tsx`, `ThreadHeader.android.test.tsx`) -> 7/7 files passed (observed now).
- `pnpm --filter @goat/mobile exec vp test run src/reactCompilerCoverage.test.ts -t "AndroidScreenHeader|AppBar\.android|IconButton\.android|NativeAppBar\.android|AndroidWorkspaceNavigation|WorkspaceSearchField|TerminalHeader|androidHeaderInsets|headerMenu\.android|SearchField\.android"` -> 12/12 passed, 0 bailouts (observed now).
- `pnpm check:ratchets` -> exit 0, 0 regressions across 12,662 source files (observed now).
- `./gradlew --no-daemon :goat-native-controls:compileDebugKotlin :goat-native-controls:testDebugUnitTest` (JDK 21, Android SDK) -> BUILD SUCCESSFUL, 13 suites / 60 tests / 0 failures (incl. `GoatWorkspaceNavigationLayoutTest` 4/4 and Robolectric `NavigationBarStyleSyncTest` 4/4 with `WindowCompat.isAppearanceLightNavigationBars` assertions, observed now).
- `./gradlew --no-daemon -PreactNativeArchitectures=arm64-v8a :app:assembleDebug` (`PEN_CHANNEL=dev` `goatpen.aar`) -> BUILD SUCCESSFUL (observed now).
- Release Hermes iOS Simulator build (`GOAT2Dev.app` with `GoatClientCoreFFI.xcframework` + `GoatPen.xcframework` dev channel) booted on shared iOS Simulator, paired via isolated `scripts/mobile-paired-e2e.ts --platform ios --open-thread fix` against scratch Replay (dev) host, confirmed splash-to-live-UI with zero JS errors and captured populated Thread + Threads list screenshots via GOAT Phone Use (observed now).
- NOT RUN: Live Android Emulator UI screenshots (blocked by pre-existing baseline `origin/goat2` startup NPE in untouched `apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/GoatPenStartupPackage.kt:49` from `#6258`, where `activityContext.applicationContext` is read during `ReactActivity.<init>` before `attachBaseContext`); full `ci:mobile` GitHub workflow (will run on PR after `ci:mobile` label is applied).

## Open Gaps
- **P1 (pre-existing baseline on `origin/goat2`, outside Wave 4B scope)**: `apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/GoatPenStartupPackage.kt:49` throws `NullPointerException` (`ContextWrapper.getApplicationContext()` on unattached Activity during `ReactActivity.<init>`) when launching the Android Dev Debug APK on Android 15 emulator. Fix by moving the `applicationContext` read into `ReactActivityLifecycleListener.onCreate(activity, savedInstanceState)` in a dedicated Pen startup fix PR.
- **P2 (follow-up)**: Confirm with design owner whether Android rail/bar inbox badge should remain aligned with mobile's `bg-attention` convention (`WorkspaceMuseDock.tsx:289`) or switch to blue `--signal-needs` (`--color-focus`) across both phone and tablet.
