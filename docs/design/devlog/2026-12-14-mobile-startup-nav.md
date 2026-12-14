# Mobile Startup & Navigation Optimization (iOS & Android)

## Goal

Eliminate measurable wasted eager module evaluation, redundant React Navigation state/descriptor work, and unnecessary cross-platform render/hook work on mobile cold launch and navigation transitions for both iOS and Android, without altering architecture, splash gates, deep-link behavior, cold initialization, or visible UI/loading UX.

## Baseline & Audit Evidence

- **Baseline commit:** `32cec457f673e4979bbc1871c3198297ca1f6c5f` (`origin/goat2`, 2026-12-14)
- **Branch:** `goat2_speed1214_start`
- **Owned scope:** `apps/mobile/src/App.tsx`, `apps/mobile/src/Stack.tsx`, `apps/mobile/src/deferred*`, `apps/mobile/src/root-stack-locations.ts`, `apps/mobile/src/features/workspace/**`, `apps/mobile/src/features/layout/**`, related startup tests (`apps/mobile/src/startupModuleGraph.test.ts` and new startup/nav regression tests), and this devlog. Excluded: `threads/**`, `native/**`, `perf/**`, `features/home/**`, `index.ts`, `scripts/**`.

### Observed Baseline Findings (at `32cec457f673e4979bbc1871c3198297ca1f6c5f`)

1. **Static startup module graph (observed via Metro-style static graph walker mirroring `apps/mobile/src/startupModuleGraph.test.ts`):**
   - **iOS baseline:** `2,175` workspace files, `14,533.4 KB` source bytes, `62` external npm packages (`apps/mobile/index.ts` Frame-0 alone: `205` files, `1,723.3 KB`).
   - **Android baseline:** `1,906` workspace files, `50` external npm packages (`apps/mobile/index.ts` Frame-0 alone: `205` files, `1,723.3 KB`).
   - Large reachable cold-startup leaks inside owned entry files:
     - `apps/mobile/src/App.tsx`: eager static imports of post-paint/conditional services and hosts (`threadOutboxDelivery`, `composer-attachment-uploads`, `composerCameraRecovery`, `permissionUpdateNotice`, `ProjectChipIconImages`, `ThreadArrangementHost`, `scheduled-task-editor-state`, `new-task-branch-checkout-store`).
     - `apps/mobile/src/Stack.tsx`: eager static imports of post-paint leaf coordinators (`AgentNotificationCoordinator`, `AppShortcutsCoordinator`, `NotesOutboxWorker`, `MobileGoatBotHomeWorker`, `ArtifactNotice`, `ShowcaseCaptureCoordinator`, `SettingsLegalDocumentHeaderButtons`) and eager `buildNavigationPathConfig()` at module init.
     - `apps/mobile/src/features/workspace/WorkspaceRootScreen.tsx`, `WorkspaceRootScreen.android.tsx`, `WorkspaceNativeTabs.ios.tsx`, `BotsTabScreen.tsx`: eager static imports of non-default tabs/sheets/sidebar components (`SettingsRouteScreen`, `InboxTabScreen`, `LibraryTabScreen`, `ThreadsTabDemoView`, `WorkspaceSidebarTabs`, `AndroidScreenHeader`, `BotsTabScreen` on Android where default tab is `"threads"`, `FleetSwitcherSheet`).
2. **Navigation & layout hot-path waste (observed via code inspection and RED-first regression tests on `32cec457f673e4979bbc1871c3198297ca1f6c5f`):**
   - `apps/mobile/src/features/layout/AdaptiveWorkspaceLayout.tsx`: iOS (`nativeWorkspace === true`) executed Android Reanimated pane animation hooks (`useWorkspacePaneAnimations`, `useAndroidContentStyles`, `listPaneSizing`, `contentAnchor`, `AndroidHingeObserver`) on every render; `AdaptiveWorkspaceContext` callback identities changed across compact route pushes; compact Android mounted `WorkspaceInspectorPane` even when `workspaceInspector === null`; Android sidebar-only hooks (`useOpenThreadPullRequests`, `usePendingTaskListActions`) subscribed at the layout root.
   - `apps/mobile/src/features/layout/createWorkspaceStackNavigator.ios.tsx`: `renderWorkspaceTab` recreated on `primaryVisible` flips, re-rendering `V5CardStackView` (`2` renders instead of `1`).
   - `apps/mobile/src/features/layout/createWorkspaceStackNavigator.android.tsx`: rebuilt `descriptors` via `Object.fromEntries` on every render even when no `formSheet` route existed.
   - `apps/mobile/src/Stack.tsx`: called `getPathFromState` twice per render even when no overlay route was presented, and evaluated `useThreadShell`/`knownEnvironmentsAtom` inside `RootStackLayout` via inline notification/shortcut wiring.
   - `apps/mobile/src/features/layout/deferredRouteScreen.tsx`: re-invoked `load()` on every render instead of caching the resolved component.
   - `apps/mobile/src/features/workspace/WorkspaceNativeTabs.ios.tsx`: initialized `warmed` eagerly via effect instead of lazy `useState` initializer, causing an extra mount-time render on compact iPhone.

### Independent Neon x Neon Audits & Reviews

- **Phase-A Design & Risk Audit:**
  - Caught that Android cold-launch default tab is `"threads"` (not `"bots"`), so `BotsTabScreen` is the non-initial tab on Android and requires idle warmup (`workspace-tab-preload.ts`).
  - Confirmed `HomeRouteScreen` must remain synchronous (no `AfterFirstPaint` wrapper) so `holdLaunchSplashForHomeRows` runs in `useLayoutEffect` on iPad/Duo/Android split-view before `ActiveSplashScreenCoordinator`.
  - Confirmed Android fold/unfold (`usesSplitView` toggle) must preserve JSX depth around `{children}`, and iOS `renderWorkspaceTab` must memoize on exact snapshot deps (not empty-dep refs) so retained UIKit stacks stay isolated.
  - Confirmed 1-frame rAF deferral preserves cold notification responses (`getLastNotificationResponseAsync`) and quick actions (`QuickActions.initial`).
- **Regression Review Round 1 — Verdict: FAIL (3 P0s):**
  - Caught `frontend-layer-violations` (`52/0`) from newly introduced cross-feature barrel files and `require(...) as typeof import(...)` double-counting import sites in `scripts/check-frontend-layers.py`.
  - Caught `mobile-file-lines-over-1000` (`27/26`) from `AdaptiveWorkspaceLayout.tsx` growing to 1,236 lines.
  - Caught `keptSummaryPersistence.test.tsx` failing/hanging due to CJS `require()` inside `deferred-layout-parts.ts` bypassing Vitest `vi.mock`.
- **Regression Review Round 2 — Verdict: PASS:**
  - Verified all 3 Round 1 P0 blockers resolved, zero out-of-scope edits, `frontend-layer-violations: 0/0`, `mobile-file-lines-over-1000: 26/26`, React Compiler `0` bailouts across all 13 modified/added production files, and all targeted suites green.

## Decisions

1. **Inline lazy `require(...)` with explicit structural types inside already-allowlisted owners:** Avoids creating new cross-feature barrel violations or touching `scripts/frontend-layer-allowlist.json`, keeps each cross-feature edge at count `1`, and preserves `0 new, 0 with more sites, 0 stale` in `scripts/check-frontend-layers.py`.
2. **Component wrappers (`Deferred*`) for deferred workspace tabs/parts:** Wrapping `load*()` in React function components ensures `<WorkspaceTabBody>` (`<AfterFirstPaint>`) actually defers `require()` until after first paint and keeps existing Vitest mocks working without per-test shims.
3. **Split `NativeAdaptiveWorkspaceLayout` vs `ColumnsAdaptiveWorkspaceLayout` strictly on `nativeWorkspace` (fixed per platform):** Eliminates all Android Reanimated hooks on iOS while keeping exact JSX tree depth around `{children}` across Android compact <-> split fold/unfold toggles, and brought `AdaptiveWorkspaceLayout.tsx` down from `991` to `919` lines.
4. **Pure scheduling & location helpers (`deferred-startup-coordinators.tsx`, `root-stack-locations.ts`, `workspace-tab-preload.ts`) with zero cross-feature imports:** Keeps layer boundaries clean and allows direct unit testing of rAF/timer deferral, cancellation, and idle preload deduplication.
5. **Keep `HomeRouteScreen` static & `SplashScreenCoordinator` untouched:** Guarantees zero regression to splash hold/hide gates or `#6029` header-before-body ordering.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_speed1214_start` | mobile startup/nav lane (base `32cec457f673e4979bbc1871c3198297ca1f6c5f`) | `apps/mobile/src` startup/route entry, `features/layout`, `features/workspace`, startup tests, devlog | Committed on branch tip after Neon R2 PASS (2026-12-14) |

## Measured Before vs After (Counts Separated from Latency)

### A. Structural Counts (Static Graph & Runtime Call/Render Counts — Observed)

| Metric | Before (`32cec457f67`) | After (this branch) | Delta |
|---|---:|---:|---:|
| iOS startup graph workspace files | `2,175` | `1,836` | `-339` (`-15.6%`) |
| iOS startup graph source bytes | `14,533.4 KB` | `12,842.8 KB` | `-1,690.6 KB` (`-11.6%`) |
| iOS startup graph external npm packages | `62` | `52` | `-10` |
| Android startup graph workspace files | `1,906` | `1,827` | `-79` (`-4.1%`) |
| Android startup graph source bytes | not recorded at baseline | `12,723.6 KB` | — |
| Android startup graph external npm packages | `50` | `48` | `-2` |
| `AdaptiveWorkspaceLayout` iOS Android-pane animation hook calls / render | `1` | `0` | `-100%` |
| `AdaptiveWorkspaceLayout` consumer re-renders on compact route push | `1` | `0` | `-100%` |
| `AdaptiveWorkspaceLayout` compact Android `WorkspaceInspectorPane` mounts (`null`) | `1` | `0` | `-100%` |
| `createWorkspaceStackNavigator.ios` `V5CardStackView` renders on `primaryVisible` flip | `2` | `1` | `-50%` |
| `deferredRouteScreen` `load()` calls across 2 renders | `2` | `1` | `-50%` |
| `RootStackLayout` `getPathFromState` calls (no overlay route) | `2` | `1` | `-50%` |
| `createWorkspaceStackNavigator.android` `descriptors` allocations (no `formSheet`) | `1` | `0` | `-100%` |
| `AdaptiveWorkspaceLayout.tsx` production line count | `991` | `919` | `-72` |

### B. Repeated Synthetic Microbenchmark Timings (Node/V8, median of 7 runs — NOT Hermes device wall-clock latency)

| Benchmark | Iterations | Before (median) | After (median) | Speedup |
|---|---:|---:|---:|---:|
| `resolveRootStackLocations` (`getPathFromState` 2x -> 1x) | `20,000` | `3.438 ms` (`0.172 us/call`) | `1.871 ms` (`0.094 us/call`) | `1.84x` |
| Android `descriptors` map (`Object.fromEntries` -> identity fast-path) | `50,000` | `8.900 ms` (`0.178 us/call`) | `0.407 ms` (`0.008 us/call`) | `21.87x` |
| `deferredScreen` bare closure wrapper (`200,000` calls, excludes Metro `require()`) | `200,000` | `0.523 ms` (`0.003 us/call`) | `0.649 ms` (`0.003 us/call`) | `0.81x` (gain is structural `2 -> 1` `require()` calls, not V8 closure overhead) |

## Verification Proofs

All commands run on the final working tree after Neon R1 fixes (and independently re-checked in Neon R2):

- `scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok`, `dev-machine-check: ok`)
- `python3 scripts/check-frontend-layers.py` -> exit `0` (`6506 files, 13758 cross-unit imports, 835 allowlisted, 0 new, 0 with more sites, 0 stale, 0 added to the allowlist`)
- `pnpm --filter @goat/mobile typecheck` -> exit `0` (`tsc --noEmit`, 0 errors)
- `pnpm lint:oxlint` -> exit `0` (`Found 0 warnings and 0 errors.` across `12,519` files)
- `pnpm check:ratchets` -> exit `0` (`mobile-file-lines-over-1000: 26/26`, `frontend-layer-violations: 0/0`, `frontend-layer-allowlist: 1926/1926`, `mobile-unsafe-dynamic-imports: 1/1`, `audit-unwired-seams`: PASS)
- `pnpm --filter @goat/mobile test --maxWorkers=3 src/features/goat-bot/keptSummaryPersistence.test.tsx src/features/home/ThreadsTabLive.test.tsx src/features/layout/ src/features/workspace/ src/startupModuleGraph.test.ts src/deferred-startup-coordinators.test.tsx src/deferredAppRoot.test.tsx src/AppProviders.test.tsx src/draft-route-flow.test.ts src/installDisplayCache.test.ts src/dependency-graph.test.ts src/reactCompilerCoverage.test.ts src/hermesRuntimeSafety.test.ts src/freezeGuard.test.ts src/lib/appLinking.test.ts src/lib/coldPairingLink.test.ts` -> exit `0` (`58 passed (58)` test files, `2541 passed (2541)` tests, `0` failures, `0` skips)
- Independent Neon R2 additionally ran:
  - `node scripts/react-compiler-bailouts.ts` on all 13 touched/added production files -> `CLEAN` (`0 bailout(s) in 13 file(s)`)
  - `vp test run --maxWorkers=2 src/features/agent-awareness/ src/features/shortcuts/ src/state/composerCameraRecovery.test.ts` -> `22 files / 180 tests passed`
  - `vp test run --maxWorkers=2 src/features/home/HomeRouteScreen.apk.test.tsx src/features/settings/scheduled-task-editor-state.test.ts src/splash-screen-coordinator.test.tsx` -> passed

### NOT RUN

- `NOT RUN:` Native iOS (`xcodebuild` / Simulator) and Android (`gradle` / Emulator) builds and Release Hermes startup/transition wall-clock measurements (explicitly excluded for this lane; owned by the integration lane).
- `NOT RUN:` Physical device or Simulator UI screenshots (`scripts/mobile-paired-e2e.ts`, Phone Use).
- `NOT RUN:` Full `apps/mobile` test suite outside the verified startup/layout/workspace/linking/compiler/regression suites above, and CPU load / multi-run flake tests.
- `NOT RUN:` CI workflows (`ci:mobile` / PR checks), PR creation, merge, or rebase.

## Open Gaps

1. **Out-of-scope Frame-0 leak (`apps/mobile/index.ts -> apps/mobile/src/components/ui/useSecretReveal.ts`, 191 files, ~1.7 MB):** Still dominates Frame-0 before `DeferredAppRoot` mounts. Left untouched because `index.ts` and `components/ui/**` are outside this lane's scope; recommended next startup slice.
2. **Release Hermes wall-clock proof (integration lane):** Cold-start TTI and tab/detail transition timings on iOS/Android Release Hermes builds must be measured by the integration lane before claiming end-to-end wall-clock speedups.
3. **Merge note against newer `origin/goat2`:** When integration merges `origin/goat2` (`22ac3c23eeb` / `#6027`), preserve `penTransportLaunch()` in `apps/mobile/src/App.tsx`.
4. **Non-blocking Neon R2 P2/P3 polish items (follow-up):**
   - P2: Conditional mount of `WorkspaceInspectorPane` in `apps/mobile/src/features/layout/AdaptiveWorkspaceLayout.tsx` starts `inspectorProgress` at `1`, skipping the initial `0 -> 1` opacity/translateX fade-in when opened (width still animates).
   - Integration removed the unused duplicate idle scheduler and its test. The Android workspace scheduler remains covered by `deferred-workspace-parts.test.ts`.
