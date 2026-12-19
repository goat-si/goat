# 2026-12-19 — Android lane A13: Usage, Account, Widget & Theme Palettes

## Goal

Bring native Android (`apps/mobile-android`) to full React Native parity (`origin/goat2:apps/mobile/src/**`, Android variant) for the Usage feature (`SettingsUsage` and `SettingsUsageAccount`), Android home-screen subscription usage widget (`U4-29`), and theme palettes + Material You (`U1-40`), following the iOS PR #6557 look reference (`origin/pr6557`) while keeping Android platform behavior (edge-to-edge, insets, predictive back, TalkBack, zero new dependencies, every file <= 600 lines).

## Baseline

- Base & PR target: `origin/goat2_native_android_trunk` (started at `5454b173fc`, merged latest trunk `77e359b447`).
- Branch: `goat2_nt_android_a13_usage`.
- RN truth: `origin/goat2` (`apps/mobile/src/features/usage/**`, `apps/mobile/src/widgets/**`, `apps/mobile/src/lib/mobileTheme.ts`, `apps/mobile/src/Stack.tsx:484-513`).
- iOS look reference: PR #6557 (`origin/pr6557` at `4fcfb7ba7c`, `apps/mobile-ios/Sources/Features/Usage/**`).
- Scope rows: `U4-26`, `U4-27`, `U4-28`, `U4-29`, `U1-40`, plus destinations behind `U1-16` / `U4-25` (`SettingsUsage` and `SettingsUsageAccount`).

## Plan Table

| # | Slice | Files | Closes / Purpose | Status |
|---|---|---|---|---|
| 1 | Core usage contracts, preview fixtures & U1-40 theme hook | `core/UsageModels.kt`, `core/PreviewUsageFixtures.kt`, `core/GoatCoreClient.kt`, `core/PairingAndSettingsModels.kt`, `core/PreviewGoatCoreClient.kt`, `core/UnboundGoatCoreClient.kt`, `MainActivity.kt` | Not-attached defaults + Preview demo data for Usage; `themeId` (`stock`, `goat-chat`, `grove`, `ocean`, `ember`, `iris`, `material-you`) wired to `GoatNativeTheme` (Stock / Material You) and `GoatPaletteTheme` (5 non-stock curated palettes) without editing `ui/theme/` (`U1-40`) | Done |
| 2 | Usage math, formatting, tabs, series & ViewModel | `features/usage/UsageRangeMath.kt`, `UsageFormatting.kt`, `UsageTabsAndSeries.kt`, `UsageViewModel.kt` + unit tests | 1D/7D/30D/All clock-aware ranges (DST-safe & midnight re-read), bar/line/heatmap math, tab visibility & default resolution, environment filtering, scoped fleet/machine ledger, pull-to-refresh (`refreshUsageLimits` on Remaining), reset credits, Cursor keychain (`U4-26`, `U4-27`, `U4-28`) | Done |
| 3 | Usage UI, charts, Account screen & route wiring | `features/usage/UsageSegmentedControl.kt`, `UsageChartViews.kt`, `UsageTokensPane.kt`, `UsageLimitsPane.kt`, `UsageAccountScreen.kt`, `UsageFleetPane.kt`, `UsageScreen.kt`, `UsageDestinations.kt`, `ui/workspace/WorkspaceDestinations.kt` (deleted obsolete `UsageState.kt` / `UsageComponents.kt`) | Fleet / Remaining / Tokens & cost tabs, interactive Bar / Line / Heatmap tap-to-inspect charts, providers, totals, cost by type & speed, by model, limits & reset credits, RN empty/error/not-attached copy, `SettingsUsageAccount`, 1-line route registration (`U4-26`, `U4-27`, `U4-28`, `U1-16`/`U4-25` destinations) | Done |
| 4 | Android home-screen Subscription Usage widget | `features/usage/widget/*`, `res/values/widget_strings.xml`, `res/values/widget_colors.xml`, `res/values-night/widget_colors.xml`, `res/xml/subscription_usage_widget_info.xml`, `res/layout/widget_subscription_usage*.xml`, `res/drawable/widget_*.xml`, `AndroidManifest.xml` + unit tests | Native `AppWidgetProvider` + `AlarmManager` expiry receiver matching RN `SubscriptionUsage.android.tsx` (Codex/Claude rows, `<=10%` danger, weekly-spent capping session, 15m stale expiry, unpaired copy, night-qualified dark mode on API 24–35, cold-start deep link `settings/usage?tab=limits`) (`U4-29`) | Done |
| 5 | Verification, headless renders & independent review | `testPreviewDebug/.../contactsheet/UsageHeadlessRenderTest.kt`, `Wave8CUsagePalettesHapticsTest.kt`, `ThemePaletteU140Test.kt`, `UsageTabsAndRangesTest.kt`, `UsageChartMathTest.kt`, `UsageViewModelTest.kt`, `SubscriptionUsageWidgetTest.kt` | `:app:testDebugUnitTest :app:assemblePreviewDebug`, `scripts/check-discipline.ts`, 18 Light & Dark headless renders, `codex / anthropic/claude-opus-5-5` (high) independent review | Done |

## Results

- **Commits**:
  - `9a27f303d1` — Initial A13 Usage, Account, Widget (U4-29), and Theme Palettes (U1-40) implementation
  - `ad155ea575` — Merge `origin/goat2_native_android_trunk` (`77e359b447`) and extract `UsageDestinations.kt` (1-line hook in `WorkspaceDestinations.kt`)
  - Final polish commit on top of `ad155ea575` addressing Round 1 P2/P3 review items
- **Independent Code Review**: `codex / anthropic/claude-opus-5-5` (`reasoningEffort: high`), Round 1 **PASS** (0 P0, 0 P1). Also addressed the P2/P3 items raised: preserved `GoatNativeTheme(dynamicColor = false)` for default Stock, switched widget text colors to night-qualified `R.color.widget_ink_*` resources (fixing Android 10/11 dark mode), added `?tab=limits` and unpaired publish on the widget, capped session remaining to 0% when weekly is 100% used, wired `refreshUsageLimits` on Remaining pull-to-refresh, separated pull spinner from range switches, aligned RN empty-state copy, and added regression tests.
- **Verification (fresh, `--no-daemon`, shared lock `/tmp/goat2-android-gradle.lock`)**:
  - `:app:testDebugUnitTest :app:assemblePreviewDebug` — exit 0
    - `testPreviewDebugUnitTest`: **683 tests, 0 failures, 0 errors, 1 skipped** (87 suites)
    - `contactSheetPreviewDebug`: **5 tests, 0 failures, 0 errors, 0 skipped** (5 suites, including 18 Light/Dark headless renders in `UsageHeadlessRenderTest`)
    - `testDevDebugUnitTest`: **683 tests, 0 failures, 0 errors, 1 skipped** (87 suites)
    - `testProductionDebugUnitTest`: **683 tests, 0 failures, 0 errors, 1 skipped** (87 suites)
    - `:app:assemblePreviewDebug`: passed
  - `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: **0 finding(s)**
  - Largest touched file: `PreviewGoatCoreClient.kt` (589 lines <= 600); zero edits to `WorkspaceShell`, tab bodies, `ThreadDetailScreen`, `ui/theme/`, `values/strings.xml`, or Gradle dependencies.
- **Hooks added in non-owned files**:
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/ui/workspace/WorkspaceDestinations.kt` (`registerUsageDestinations(coreClient)`)
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/core/GoatCoreClient.kt` (6 usage calls with not-attached defaults + `setThemeId` default)
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/core/PairingAndSettingsModels.kt` (`AppPreferences.themeId`, `isMaterialYouActive`, `normalizeThemeId`)
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/core/PreviewGoatCoreClient.kt` (delegates 6 usage calls to `PreviewUsageStore` + `setThemeId`)
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/core/UnboundGoatCoreClient.kt` (`setThemeId` + `dynamicColorEnabled` sync)
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/MainActivity.kt` (U1-40 dispatch between `GoatNativeTheme` and `GoatPaletteTheme`)
  - `apps/mobile-android/app/src/main/AndroidManifest.xml` (`RECEIVE_BOOT_COMPLETED`, `SubscriptionUsageWidgetProvider`, `SubscriptionUsageExpiryReceiver`)
- **Missing host calls (added with not-attached defaults on `GoatCoreClient`, live client wired by M3-INT)**:
  1. `loadUsageSummary(window, environmentIds, refresh)` — RN `server.getUsageSummary` (`apps/mobile/src/state/usage.ts:60-68`) + `server.refreshUsageRates` (`UsageRouteScreen.tsx:388`)
  2. `loadScopedUsageLedger(target, refresh)` — RN `goat2.scopedUsageLedger` (`features/usage/ledger/useScopedUsageLedger.ts:55-58`)
  3. `refreshUsageLimits(environmentIds)` — RN `server.refreshProviders` (`features/usage/UsageLimitsSection.tsx:334,345`, `UsageRouteScreen.tsx:525`)
  4. `consumeUsageResetCredit(environmentId, accountId, creditId)` — RN `provider.consumeResetCredit` (`features/usage/UsageLimitsPooled.tsx:501`, `UsageLimitsSection.tsx:247-265`)
  5. `enableCursorKeychainUsage(environmentId)` — RN `server.updateSettings({ patch: { cursorKeychainUsageEnabled: true } })` (`features/usage/UsageRouteSections.tsx:106-117`)
  6. `loadFleetUsageSnapshot()` — RN `remoteLaunches.list` / `cloudMachines.list` / `cloudAgents.listRuns` + `getMobileFleetSnapshots()` + `goat2.subscribeFleetUsage` (`features/usage/fleet/UsageFleetSection.tsx:52-53`, `UsageRouteScreen.tsx:111,177`)
- **NOT RUN**:
  - `NOT RUN: Android emulator / live device verification` (no Android emulator installed on lidge; UI and widget verified via headless Robolectric renders and unit tests).
  - `NOT RUN: Usage on a live GOAT 2 host` (live UniFFI usage client calls do not exist yet; routes are registered and show the standard not-attached state on `UnboundGoatCoreClient` and demo data on `PreviewGoatCoreClient`).
  - `NOT RUN: Live widget tap routing from launcher` (requires lane A1 `ACTION_VIEW` deep-link intake in `MainActivity`/`WorkspaceShell` which lane A1 owns; `SubscriptionUsageWidgetProvider` emits the sanitized `settings/usage?tab=limits` intent).

## Pass-5 Follow-up (`goat2_nt_android_a13_usage_pass5`)

- **Base & PR target**: `origin/goat2_native_android_trunk` (cut from `b592a305e5`, checked clean against `d8123ac490`).
- **Scope**: Pass-5 rows owned by A13 (`N6-101`, `N6-104`, `N6-105` A13 half, `N6-106`, `N6-107`). `N6-114` (Material You neutral primary/focus/switch-track ink) left untouched pending owner decision.
- **Red-first commits (one per row + verification/devlog)**:
  1. `2d64931b78` — `N6-101`: gate `UsageFleetPane` actions (`Open Connections`, `Scan new QR`, `New thread`, thread rows, disconnected machine rows) on `navigator.canOpen`/`canDraw` via `resolveUsageFleetNavigationActions`, route `Scan new QR` to `SettingsEnvironmentNew` (`routeFor`/`preferRoute`), hide controls whose callback is `null`.
  2. `654f18bf56` — `N6-106`: in `Fleet`/`Machine` scoped mode on `UsageTab.USAGE`, pull-to-refresh calls only `loadScopedUsageLedger` and binds `isRefreshing` to that active request; disable `PullToRefreshBox` and `refresh()` on `UsageTab.LIMITS` when no direct environment is visible (`hasVisibleDirectEnvironment == false`).
  3. `540e12c06b` — `N6-107`: surface `state.isNotAttached` and `state.errorMessage` (with `Retry`) in `UsageAccountScreen` / `UsageAccountContent` via `resolveUsageAccountDisplayState` instead of conflating them with missing account copy.
  4. `2b15ec0ee6` — `N6-105` (A13 half): add per-appearance `lightThemeId` and `darkThemeId` + `activeThemeId(darkTheme)` + `isMaterialYouActive(darkTheme, sdkInt)` on `AppPreferences`, `setThemeIdForAppearance` on `GoatCoreClient`, `SharedPreferencesAppPreferencesStore` persistence wired into `UnboundGoatCoreClient` from `GoatNativeApplication`, and per-appearance resolution in `MainActivity`. (12F half: wire `Settings -> Appearance` in `SettingsSuiteViewModel` / `SettingsPagesInterface`, row `N6-302`, to `GoatCoreClient.updateAppTheme` / `setThemeIdForAppearance`.)
  5. `19879bb820` (+ `lifecycleScope` coordinator refinement) — `N6-104`: move widget publishing out of `UsageScreen`-only into Activity-lifecycle-scoped `attachSubscriptionUsageWidgetCoordinator` in `MainActivity` (immediate start/resume publish, workspace/preference reactive, 5-min foreground cadence, unpaired snapshot publication), carry active palette / Material You colors (`SubscriptionUsageWidgetTheme`) in `SubscriptionUsageWidgetSnapshot`, and apply them in `SubscriptionUsageWidgetProvider.buildRemoteViews`.
- **Widget scheme hook**: `SubscriptionUsageWidgetProvider.defaultWidgetAppScheme()` centralizes the per-flavor scheme (`preview` -> `goat2-native`, `dev` -> `goat2-native-dev`, `production` -> `goat2`); lane A1's BuildConfig scheme field is not on `origin/goat2_native_android_trunk` yet (`d8123ac490`), so the hook comment marks the single line to swap once A1 lands it.
- **Verification (fresh, `--no-daemon --max-workers=3`, shared lock `/tmp/goat2-android-gradle.lock`)**:
  - `:app:testDebugUnitTest :app:assemblePreviewDebug` — exit 0
    - `testPreviewDebugUnitTest`: **772 tests, 0 failures, 0 errors, 1 skipped** (112 suites)
    - `contactSheetPreviewDebug`: **15 tests, 0 failures, 0 errors, 0 skipped** (15 suites; `UsageHeadlessRenderTest` generates 22 Light/Dark renders including `usage-account-not-attached-{light,dark}` and `usage-widget-grove-{light,dark}`)
    - `testDevDebugUnitTest`: **772 tests, 0 failures, 0 errors, 1 skipped** (112 suites)
    - `testProductionDebugUnitTest`: **772 tests, 0 failures, 0 errors, 1 skipped** (112 suites)
    - `:app:assemblePreviewDebug`: passed
  - `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: **0 finding(s)**
  - Largest touched file: `UsageViewModel.kt` (599 lines <= 600); zero edits to `WorkspaceShell`, tab bodies, `ThreadDetailScreen`, `ui/theme/`, `features/settingssuite/`, `values/strings.xml`, or Gradle dependencies.
- **Independent Code Review**: `antigravity / gemini-4-neon` (`thought_level: xhigh`, 2 rounds):
  - Round 1: flagged 1 P0 (`UsageDestinations.kt` calling `openAddEnvironment(GoatRouteParams)` after trunk commit `aa4e99cd09` changed signature to `ConnectHubIntent?`), 2 P1s (transient widget failure overwriting cached snapshot/alarms; shared `isRefreshing` cross-talk between summary and scoped jobs), plus non-blocking P2s. Merged `origin/goat2_native_android_trunk` (`d8123ac490`) and fixed all 3 blockers + surgical P2s in `bce9fde8bc`.
  - Round 2: confirmed all 3 Round 1 blockers resolved; caught 1 P1 regression on API 24–30 widget text colors when theme mode overrides system appearance without API 31+ `setBackgroundTintList`. Fixed red-first by gating `snapshot.theme?.resolvePalette(isDarkSurface)` to `Build.VERSION.SDK_INT >= Build.VERSION_CODES.S` with `@Config(sdk = [30])` regression test.
- **NOT RUN**:
  - `NOT RUN: Android emulator / live device verification` (no Android emulator installed on lidge; UI, account error/not-attached states, and themed widgets verified via Robolectric unit tests and 22 headless Light/Dark renders).
  - `NOT RUN: Usage on a live GOAT 2 host` (live UniFFI usage client calls are wired by M3-INT; `UnboundGoatCoreClient` exposes the standard not-attached state).
  - `NOT RUN: Live widget tap routing from launcher and Settings -> Appearance picker` (owned by lanes A1 `N6-103` and 12F `N6-302` respectively).

## Pass-7 / Pass-9 Follow-up (`goat2_nt_android_a13_usage_pass7`)

- **Base & PR target**: `origin/goat2_native_android_trunk` (`a29569620c`, after `#6646` merged via `af01a42eb5`).
- **Scope**: Pass-7 rows `N8-402` (P2) and `N8-507` (P1, A13 half; shared with 12F2), pass-9 row `N10-202` (P2), plus status & A13 half hardening for `N7-202` (P1, shared with A9) and `N6-105` (P1, shared with 12F2).
- **Red-first commits (one per row)**:
  1. `12d3710075` — `N8-402`: gate `UsageTab.USAGE` + `UsageScope.Connected` `canPullToRefresh` with `!isNotAttached && (selected.any { it.canReadDiagnostics } || snapshot == null)` in `UsageViewModel.kt`, matching `UsageTab.LIMITS` and RN `UsageRouteScreen.tsx:218-220,522`, while keeping explicit `Try again` and transient-error recovery intact.
  2. `593391e855` — `N8-507` (A13 half, also advances `N6-105`): deprecate legacy `GoatCoreClient.setThemeId` and `AppPreferences.withThemeId` in favor of `setThemeIdForAppearance` / `withThemeIdForAppearance`, route `withThemeId` only to the active appearance (`LIGHT` -> light, `DARK` -> dark, `SYSTEM` -> `systemDarkTheme` read from `Configuration.UI_MODE_NIGHT_MASK` in `SharedPreferencesAppPreferencesStore`), and keep `withDynamicColorEnabled(true)` updating both appearances directly so legacy callers cannot silently clobber Light and Dark themes.
  3. `2c42967a93` — `N10-202`: change `UsageDestinations.kt` `onOpenThread` from `navigator.navigate(target)` to `navigator.selectDetail(target)` (matching RN `UsageFleetSection.tsx:59-65`) so tapping a running thread / cloud run in `Usage > Fleet` selects it as the workspace detail instead of pushing `Thread` on top of Settings.
  4. `48386cbee9` — `N7-202` (A13 half): remove empty `GoatThreadDraft()` construction from `UsageDestinations.kt` and gate `onNewThread` on `GoatRoute.NewTaskProject(defaultMachine = true)` (RN `AdaptiveWorkspaceLayout.tsx:561-563` fallback) until A9's `startNewTask` helper lands on trunk.
- **What remains on partial shared rows**:
  - `N6-105` / `N8-507`: A13 half closed (`lightThemeId`/`darkThemeId`, `activeThemeId(darkTheme)`, `isMaterialYouActive(darkTheme, sdkInt)`, `setThemeIdForAppearance`, `SharedPreferencesAppPreferencesStore`, deprecated active-appearance `setThemeId`); 12F2 half remains (`features/settingssuite/SettingsAppearanceBinding.kt` to read `activeThemeId(false/true)` and write `setThemeIdForAppearance`).
  - `N7-202`: A13 empty-draft hazard removed (`NewTaskProject(defaultMachine = true)` fallback); once A9 (`#6562`) lands `startNewTask` and `coreClient.newTaskCatalog` on trunk, switch `onNewThread` to `navigator.startNewTask(...)` so users with a default/last project jump directly to a pre-filled draft.
- **Verification (fresh on `48386cbee9`, `--no-daemon --max-workers=2`, shared lock `/tmp/goat2-android-gradle.lock`)**:
  - `testPreviewDebugUnitTest`: **1110 tests, 0 failures, 0 errors, 6 skipped** (175 suites)
  - `testDevDebugUnitTest`: **1110 tests, 0 failures, 0 errors, 6 skipped** (175 suites)
  - `testProductionDebugUnitTest`: **1110 tests, 0 failures, 0 errors, 6 skipped** (175 suites)
  - `contactSheetPreviewDebug` (`UsageHeadlessRenderTest`, `WorkspaceNavigationRobolectricTest`, `DemoContactSheetTest`): **3 tests, 0 failures, 0 errors, 0 skipped** (plus full 21/21 `contactSheetPreviewDebug` passed on `593391e855`)
  - `:app:assemblePreviewDebug`: passed
  - `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: **0 finding(s)**; all 10 touched Kotlin files <= 599 lines.
- **Independent Code Review**: `antigravity / gemini-4-neon` (`thought_level: xhigh`, 2 rounds: Round 1 PASS on `593391e855`, Round 2 PASS on `48386cbee9`, 0 P0/P1 findings).
- **NOT RUN**:
  - `NOT RUN: Android emulator / live device verification` (no Android emulator installed on lidge; verified via 3-flavor JVM/Robolectric unit tests and headless Light/Dark renders).
  - `NOT RUN: Usage on a live GOAT 2 host` (live UniFFI usage client calls are wired by M3-INT; `UnboundGoatCoreClient` exposes the standard not-attached state).
  - `NOT RUN: Settings -> Appearance picker end-to-end with separate Light/Dark pickers and A9 startNewTask direct-draft jump` (awaiting 12F2 `SettingsAppearanceBinding.kt` and A9 `#6562` landing on trunk).
