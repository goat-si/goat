# Mobile Warm-Resume Freeze (React Tree, State Stores, App.tsx & Feed Foreground Storm)

## Goal
Eliminate the React-layer, state-store, `App.tsx`, and screen/feed lifecycle storms triggered when mobile returns from background or screen unlock (`AppState -> active`) so Frame 0 of warm resume stays unblocked (0 synchronous offscreen tab re-renders, 0 continuous animation restarts during the catch-up commit, 1 consolidated `AppState` listener across owned scope, 0 redundant hot-shell/workspace/thread-detail storms) with zero regression to cold launch, `#5932` Muse dock instant UI-thread pill, or `#5947` screen transitions.

## Baseline & Audit Evidence
- **Baseline commit:** `ee3d6f25e56d0a0e408ecd6c4c62235187f77718` (`origin/goat2`, 2026-12-14).
- **Work class:** C3 (crosses module boundaries across `App.tsx`, `state/**`, `features/workspace/**`, `features/home/**`, `features/threads/**`, `features/goat-bot/**`).
- **Reported symptom (user/coordinator, 2026-12-14):** Cold launch is fast; warm resume (switching away and returning, or lock/unlock) freezes the UI for 10–15 seconds. (Parallel lanes L1 and L2 audit native/modules and connection/persistence; L3 owns the React tree, state stores, `App.tsx`, and screen/feed layers.)
- **Strict owned scope:**
  - `apps/mobile/src/App.tsx`, `apps/mobile/src/AppProviders.tsx`
  - `apps/mobile/src/state/**`
  - `apps/mobile/src/features/workspace/**`
  - `apps/mobile/src/features/threads/**`, `apps/mobile/src/features/goat-bot/**`, `apps/mobile/src/features/home/**`
- **Absence checks (observed via `rg` at `ee3d6f25e5`):**
  - `react-native-skia` is NOT installed or imported in `apps/mobile`.
  - `enableFreeze(true)` is NOT enabled anywhere (`createWorkspaceStackNavigator.android.tsx:54` explicitly sets `freezeOnBlur: false`).

### Concrete Root-Cause Inventory (inferred from code inspection at `ee3d6f25e5`)

1. **Uncoordinated `AppState.addEventListener("change", ...)` Thundering Herd (12 callsites in owned scope):**
   - `apps/mobile/src/App.tsx:279-282` (Android nav bar style sync on `active`)
   - `apps/mobile/src/state/use-composer-drafts.ts:1007-1032` (`installComposerDraftBackgroundFlush`)
   - `apps/mobile/src/features/workspace/workspace-selection-store.ts:74-76` (`save()` on `status !== "active"`)
   - `apps/mobile/src/features/goat-bot/keptSummaryPersistence.ts:214-216` (`store.maintain(Date.now())` on tick 0 of `active`)
   - `apps/mobile/src/features/threads/ThreadDetailScreen.tsx:314-318` (Android `setKeyboardStateSuspect` on `active` even when unfocused)
   - `apps/mobile/src/features/threads/useThreadWorkspaceStatusRefresh.ts:47-51` (`onRefresh()` on `active` even when unfocused)
   - `apps/mobile/src/features/threads/useMessageTimeFormatter.ts:16-18` & `CustomSnoozeSheet.android.tsx:68-70` (N per-mount synchronous `GoatNativeControls.is24HourFormat()` calls on `active`)
   - `apps/mobile/src/features/threads/HumanHandoffCard.tsx:477-485` (raw `AppState.addEventListener` per mounted `SshHandoffProgress` card)
   - `apps/mobile/src/features/threads/useThreadFeedReturnLanding.ts:138-141` (`tracker.return("app")` → `landAtLatest()` synchronously on tick 0 of `active`)
   - `apps/mobile/src/features/threads/widgetWebViewLru.ts:328-330` (synchronous `setAppState("active")` → immediate `WKWebView`/Android `WebView` re-creation on tick 0)
   - `apps/mobile/src/features/threads/ThreadInlineFilePreview.tsx:96-101` (per-preview audio pause listener)
2. **Hot-Shell Resume Burst & Unnecessary Atom Churn (`state/shell.ts`, `state/workspace.ts`, `state/use-composer-drafts.ts`, `WorkspaceConnectionTitle.tsx`):**
   - `apps/mobile/src/state/shell.ts:554,650-665,791-802`: `installHotShellPersistence` sees `elapsed >= throttleMs` after >5s away and schedules `setTimeout(flushAsync, 0)` on the first reconnect tick, running `buildHotShellSnapshotFromRegistry` (up to 30 `readPersistedShellWireCursorSync` KV reads + `JSON.parse`) and calling `registry.set(hotShellSnapshotAtom, cached)` even when content (excluding `savedAt`) is unchanged.
   - `apps/mobile/src/state/workspace.ts:74-117`: `useWorkspaceState()` subscribes to 7 separate `useAtomValue` atoms without structural equality on the combined view, multiplying reconnect renders across `WorkspaceConnectionStatusProvider`, `HomeRouteScreen`, `BotsTabScreen`, `LibraryTabScreen`, `InboxTabScreen`, `ThreadNavigationSidebar`, and `AccountMenuPopover`.
   - `apps/mobile/src/features/home/WorkspaceConnectionTitle.tsx:101`: calls `readStoredHubEnvironmentIdSync()` (2 `JSON.parse` calls) on every render instead of subscribing to `storedHubIdAtom` (`state/storedHubId.ts:14`).
   - `apps/mobile/src/state/use-composer-drafts.ts:1587-1613`: `subscribeComposerDraftModelReconciliation` subscribes to `threadKeysAtom` (rebuilding `new Set(refs.map(...))` on every `threadRefsAtom` tick) even when zero drafts carry a `modelSelection`.
3. **Offscreen / Covered Screens & Background Subscriptions Re-Rendering Synchronously:**
   - `apps/mobile/src/features/home/home-route-visibility.ts:51-62`: `useAtomValueWhileVisible` ignores app background state, caches `{ value }` without tracking `atom` identity, and unsubscribes completely when hidden (which can schedule removal of non-`keepAlive` atoms!).
   - `apps/mobile/src/features/home/HomeRouteScreen.tsx:68,83` & `HomeScreen.tsx:423-475`: `useProjects()`, `useWorkspaceState()`, and `useAtomValue(threadListEnvironmentsAtom)` stay ungated when hidden; `HomeScreen` calls `useAppActive()` directly inside its 1069-line body and passes millisecond `isoNow` to `useLiveClock`, synchronously forcing a new `now` ISO string and a full `useThreadListV2` (`buildThreadListV2Items` + move availability) rebuild on frame 0 of every resume!
   - `apps/mobile/src/features/workspace/BotsTabScreen.tsx:350-368`: zero visibility/tab-activity gating on `decisionInbox.itemsAtom`, `useWorkspaceState()`, `useNowMinuteMs`, and per-bot `useThreadShell` (while mounted in retained split slots or `<Activity>` / beneath pushed routes).
   - `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:112-125`: `useWorkspaceState()` stays ungated when `!onScreen`.
4. **`ThreadDetailBody` Unconditional `useAppActive()` Storm:**
   - `apps/mobile/src/features/threads/ThreadDetailScreen.tsx:578`: calls `useAppActive()` directly inside `ThreadDetailBody` (contradicting the isolation comment at `:193`) solely for `snoozedUntil !== null`, forcing 3 full synchronous re-renders of the 1943-line `ThreadDetailBody` across `active -> inactive -> background -> active`.
5. **Continuous Reanimated & `NativeAnimated.loop` Animations Restarting on Frame 0 of Warm Resume (Fabric `ShadowTree::commit` Contention):**
   - `MobileBotActiveWorkPill.tsx:60,89`, `MobileBotLiveStatusFooter.tsx:95,115`, `GoatBotConnectionSweep.tsx:30,36`, `GoatBotShimmerText.tsx:22,28`, `useMobileGoatBotFace.ts:126,133`, `thread-work-log.tsx:312,324` all restart continuous loops synchronously on tick 0 of `AppState -> active`.

## Dual A-Gate R1 Findings & Revisions (2026-12-14)

Both R1 reviewers (`codex / anthropic/claude-opus-5-5` and `antigravity / gemini-4-neon`) audited the initial plan and surfaced critical P0/P1 issues, ALL resolved in the revised design below:

| Finding | Source | Resolution in Revised Design |
|---|---|---|
| **P0: `InteractionManager` removed in RN 0.88** (throws invariant in dev / `TypeError` in release; also risks starvation) | Opus P0-1, Neon P0-3 | **Removed `InteractionManager` completely.** Use `requestIdleCallback(cb, { timeout: 600 })` (matching `deferred-route-screens.ts:481` / `coldPairingLink.ts:111`) with bounded `setTimeout` fallback in Node/jsdom tests. Named imports `{ AppState, Platform }` only (Hermes-safe). |
| **P0/P1: `FrameAwareRegistry.setPaused` breaks write ordering & leaks via `immediateDepth`** | Opus P1-6, Neon P0-1 | **Dropped `FrameAwareRegistry` pause completely.** `requestAnimationFrameFlush` already pauses natively in background and coalesces into 1 flush on frame 1; leaving `frame-aware-registry.ts` untouched preserves write-ordering invariants 100%. |
| **P0/P1: `useSyncExternalStore` is always synchronous even inside `startTransition`** | Opus P1-4, Neon P0-2 | Use **`useState` + `useEffect` calling `startTransition(() => setState(...))`** (or `useDeferredValue`) wherever transition semantics are desired (`useResumeSafeAnimationActive`, deferred catch-up clocks). Keep `useSyncExternalStore` ONLY for synchronous reveals (e.g., `useAtomValueWhileVisible` active foreground tab switch). |
| **P0/P1: Unsubscribing non-`keepAlive` atoms vs eager recompute (`registry.mount`); unmounting `BotsTabScreen`/`LibraryTabScreen`** | Opus P1-5 & P1-R2-1, Neon P0-2 | 1) Keep `useAtomValueWhileVisible`'s **unsubscribe-when-hidden** default for lazy derived atoms (NO `registry.mount`, which in Effect 4.1.3 marks nodes observed and triggers eager recomputation on every stream tick); store `{ atom, value }` in `held` ref and prove 0 recomputations while hidden/backgrounded. 2) **Never unmount `BotsTabScreen` or `LibraryTabScreen` bodies** — compute `onScreen` via `NativePrimaryColumnContext` + `NativeWorkspaceTabActivityContext` + `useHomeRouteVisibility` and freeze store subscriptions in place (`workspaceViewAtom`, `decisionInbox.itemsAtom`, `useNowMinuteMs`, per-bot `useThreadShell`), keeping `useMobileBotRoster` / `syncMobileGoatBotMembers` alive. |
| **P1: `hotShellSnapshotAtom` stale-atom & lost-write risks** | Opus P1-2 | Keep `hotShellSnapshotAtom` updated from `readHotShellSnapshotSync()` (in-memory L0 cache in `hot-shell-store.ts:412`, 0 disk I/O), skipping `registry.set` ONLY when structural content (excluding `savedAt`) is unchanged. In `installHotShellPersistence`, keep `pendingTimer` armed with a resume-settle floor delay (`1_000ms`) so background flush hook still sees `pendingTimer !== null` and NEVER drops a write. |
| **P1: `inactive`/Android `blur` vs real `background` + `lib/appState.ts` mock compatibility** | Opus P1-3 | Separate real `"background"` (arms `resumePending`, cancels prior resume timers, pauses continuous animations across wake) from `"inactive"` / Android `"blur"` (pauses in-flight resume timers without dropping `resumePending`; still fires `onLeaveForeground` immediately on first leave for swipe-kill draft safety). `useResumeSafeAnimationActive()` composes `useAppActive()` from `lib/appState.ts` so all existing test mocks keep working unchanged. |
| **P1: Unmeasured real-device baseline** | Opus P1-1 | Documented honestly as `NOT RUN: real-device Hermes sampling profile` (no physical device attached to this lane; L1/L2 run in parallel). Add deterministic render-count, listener-count, and frame-0 work tests proving every L3 claim. |
| **P2 polish items** | Opus P2 | 1) `HomeScreen` passes minute-rounded `isoNowMinute` to `useLiveClock` (React `Object.is` skips same-minute resume rebuilds). 2) `ThreadSnoozeClockEffect` lifts only boolean/timestamp changes via `startTransition` and mounts only when `snoozedUntil !== null`. 3) `WorkspaceConnectionTitle.tsx` uses `storedHubIdAtom` instead of `readStoredHubEnvironmentIdSync()`. 4) `widgetWebViewLru.ts` staggers foreground WebView restoration 1 slot per frame/idle tick. 5) `WorkspaceMuseDock` keeps `decisionInbox.summaryAtom` live during active foreground (no stale dot on tab switch), pausing only in background. 6) Prove `subscribeComposerDraftModelReconciliation` re-activates when a draft gains `modelSelection`. |

## Decisions (Finalized After Dual A-Gate R2)

1. **Single Foreground-Resume Coordinator (`apps/mobile/src/state/foreground-resume-coordinator.ts`)**:
   - Static `import * as ReactNative from "react-native"` + `readOptionalExport` (Hermes-safe — `hermesRuntimeSafety.test.ts:358-369` only forbids dynamic `import("react-native")` — AND safe against partial Vitest `react-native` mocks; zero `InteractionManager`).
   - Owns ONE native `AppState.addEventListener("change", ...)` (plus Android `"blur"`/`"focus"`), installed in `App.tsx`'s `appServiceDisposers` with lazy auto-attach for tests and `resetForegroundResumeCoordinatorForTests()`.
   - Distinct phases:
     - `onLeaveForeground`: fires ONCE per leave cycle on first `active -> inactive`, `active -> background`, or Android `blur` (so swipe-kill draft flush & workspace selection save stay immediate and deduplicated). Draft flush also retries on `"background"` if `persistRetryNeeded` is still true (Opus R2 P2).
     - `onBackground`: fires on real `"background"` (cancels prior resume timers, arms `wasBackgrounded`, flips `resumeSettled = false`).
     - On `"inactive"` / Android `"blur"` (without `"background"`): pauses any in-flight `afterPaint`/`deferred` timers without discarding `resumePending`, and resumes them on next `"active"`.
     - On `"active"` after `"background"`:
       1. `urgent`: synchronous lightweight notifications.
       2. `afterPaint`: 1 `requestAnimationFrame` with bounded `<= 100ms` `setTimeout` safety fallback → notifies `afterPaint` callbacks (feed return landing, 24h clock check, background-unfreeze of `useAtomValueWhileVisible`).
       3. `deferred`: `requestIdleCallback(cb, { timeout: 600 })` (fallback `setTimeout(..., 64)` in Node tests) → marks `resumeSettled = true`, notifies `deferred` callbacks (`keptSummaryPersistence.maintain`, Android nav bar style sync, `useThreadWorkspaceStatusRefresh`).
   - Exposes `useResumeSafeAnimationActive()`: composes `useAppActive()` from `lib/appState.ts` + `useState` + `useEffect` subscribing to `resumeSettled` (updating via `startTransition(() => setSettled(true))`). Starts `true` when app launches `"active"`; stays `false` while inactive/backgrounded AND through the post-background catch-up window (bounded `<= 600ms`).
   - Exposes `useSharedAndroid24HourClock()` (one coordinator-driven `afterPaint` + `startTransition` reader shared by `useMessageTimeFormatter.ts` and `CustomSnoozeSheet.android.tsx`).
2. **State Store Coalescing & Hot-Shell Hygiene (`state/workspace.ts`, `state/shell.ts`, `state/use-composer-drafts.ts`, `WorkspaceConnectionTitle.tsx`)**:
   - `state/workspace.ts`: add equality-checked `workspaceViewAtom` (`Atom.withEquality(sameWorkspaceView)`) backing `useWorkspaceState()`, cutting 7 separate `useAtomValue` subscriptions per consumer down to 1 structurally deduplicated subscription.
   - `state/shell.ts`: compare hot-shell content (ignoring `savedAt`) before `registry.set(hotShellSnapshotAtom, cached)` in `persistHotShellSnapshotAsync`; prefer `previous?.cursors[environmentId]` before `readPersistedShellWireCursorSync(environmentId)` in `buildHotShellSnapshotFromRegistry`; read `storedHubIdAtom` in `syncHomeEnvironment`; in `installHotShellPersistence`, apply a `HOT_SHELL_RESUME_SETTLE_DELAY_MS` (1000ms) floor to `pendingTimer` during foreground resume settle while keeping `pendingTimer` armed so `registerAppBackgroundFlushHook` never drops a write.
   - `state/use-composer-drafts.ts`: short-circuit `subscribeComposerDraftModelReconciliation`'s `matchesAtom` after reading `draftsAtom` when zero eligible drafts have `modelSelection` (verified to re-trigger when a draft gains `modelSelection`); route `installComposerDraftBackgroundFlush` through the coordinator when called with native `AppState` (preserving retry on `"background"` when `persistRetryNeeded` is true, and keeping injectable `appState` for tests).
   - `features/home/WorkspaceConnectionTitle.tsx`: replace `readStoredHubEnvironmentIdSync()` with `useAtomValue(storedHubIdAtom)`.
3. **Visibility & Background Subscription Freezing Without Eager Recompute or Destructive Unmount (`home-route-visibility.ts`, `HomeRouteScreen.tsx`, `HomeScreen.tsx`, `ThreadNavigationSidebar.tsx`, `BotsTabScreen.tsx`, `LibraryTabScreen.tsx`, `WorkspaceRootScreen.tsx`, `AccountMenuPopover.tsx`, `WorkspaceMuseDock.tsx`)**:
   - `useAtomValueWhileVisible`: keeps unsubscribe-when-hidden default (NO `registry.mount`, proving 0 recomputations of lazy derived atoms while hidden or backgrounded); stores `{ atom, value }` in `held` ref; pauses subscriptions while `!visible` OR backgrounded; unfreezes on background return at coordinator's `afterPaint` phase while keeping foreground `visible: false -> true` synchronous.
   - `HomeRouteScreen.tsx`: gate `projects` and `workspaceViewAtom` with `useAtomValueWhileVisible(..., listVisible)`.
   - `HomeScreen.tsx` & `ThreadNavigationSidebar.tsx`: gate `threadListEnvironmentsAtom` with `useAtomValueWhileVisible(..., paneVisible)`; use minute-rounded `isoNowMinute` in `useLiveClock` + `useDeferredValue(now)` for `useThreadListV2` so same-minute resumes trigger 0 list rebuilds and cross-minute resumes stay interruptible.
   - `BotsTabScreen.tsx` & `LibraryTabScreen.tsx`: never unmount bodies; compute `onScreen` via `NativePrimaryColumnContext` + `NativeWorkspaceTabActivityContext` + `useHomeRouteVisibility`; freeze `workspaceViewAtom`, `decisionInbox.itemsAtom`, `useNowMinuteMs`, and per-bot `useThreadShell` via `useAtomValueWhileVisible(..., onScreen)`. Keep `useMobileBotRoster` / `syncMobileGoatBotMembers` intact.
   - `WorkspaceRootScreen.tsx`: extract `<ShowcaseScenePoller />` mounted only when `isMobilePreviewDemoAllowed()` so `WorkspaceRootBody` never calls `useAppActive()` in production.
   - `AccountMenuPopover.tsx`: split into outer gate + inner `<OpenAccountMenuPopover>` mounted only when `visible` so closed popovers in retained tab slots hold 0 `useWorkspaceState()` / `useFleetUiState()` subscriptions.
   - `WorkspaceMuseDock.tsx`: preserve `#5932` instant UI-thread pill untouched; gate `decisionInbox.summaryAtom` with `useAtomValueWhileVisible(decisionInbox.summaryAtom, true)` (pauses in background only, stays live across foreground tab switches).
4. **Thread Route / Detail & Remaining Owned-Scope Listeners (`ThreadRouteScreen.tsx`, `use-thread-composer-state.ts`, `ThreadDetailScreen.tsx`, `HumanHandoffCard.tsx`, `useMessageTimeFormatter.ts`, `CustomSnoozeSheet.android.tsx`, `useThreadWorkspaceStatusRefresh.ts`, `useThreadFeedReturnLanding.ts`, `widgetWebViewLru.ts`, `ThreadInlineFilePreview.tsx`, `workspace-selection-store.ts`, `keptSummaryPersistence.ts`, `App.tsx`)**:
   - Extract `<ThreadStatusAnnouncementsEffect>` sibling in `ThreadRouteScreen.tsx` and guard `use-thread-composer-state.ts:464` so `minuteTick` / `AppState` is NEVER subscribed when resume-compaction is disabled, eliminating parent `useAppActive()` re-renders of `ThreadDetailBody`.
   - Extract `<ThreadSnoozeClockEffect>` in `ThreadDetailScreen.tsx` (mounted only when `snoozedUntil !== null`, lifting only actual wake/minute transitions via `startTransition`) so `ThreadDetailBody` never calls `useAppActive()`.
   - Route Android `keyboardStateSuspect` through coordinator (focused guard + no-op when unchanged).
   - Replace `HumanHandoffCard.tsx` per-card `AppState` subscription with `useAppActive()`.
   - Route `useThreadWorkspaceStatusRefresh` (`useFocusEffect` focused guard, `urgent` only when `needsAttention`), `useThreadFeedReturnLanding` (`leave` sync, `return` in `urgent`, landing deferred to `afterPaint` when background-render-paused, `cancel()` clears `leftAt` + cancels pending `afterPaint` landing to prevent Frame-0 scroll race), `widgetWebViewLru` (`background` sync eviction, staggered 1-slot-per-frame foreground restore via `afterPaint` -> `stepForegroundRestore`, keeping direct `pool.setAppState` sync for tests), `ThreadInlineFilePreview` (`onLeaveForeground`), `workspace-selection-store` (`onLeaveForeground`), `keptSummaryPersistence` (`deferred`), and `App.tsx` Android nav bar sync (`deferred`) through the coordinator.
   - Extracted `sameHotShellSnapshotContent` into `apps/mobile/src/state/hot-shell-snapshot-equality.ts` so `apps/mobile/src/state/shell.ts` stays well under the 1,000-line ratchet.
5. **Pause Continuous Animations Across Background + Foreground Catch-Up**:
   - Switch `MobileBotActiveWorkPill`, `MobileBotLiveStatusFooter`, `GoatBotConnectionSweep`, `GoatBotShimmerText`, `useMobileGoatBotFaceMotion`, and `thread-work-log.tsx`'s `ShimmeringWorkContent` to `useResumeSafeAnimationActive()` (`apps/mobile/src/state/use-resume-safe-animation.ts`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e7099854` | ResumeFreeze-L3 | React tree, state stores, `App.tsx`, workspace/home/threads/goat-bot | `ee3d6f25e56d0a0e408ecd6c4c62235187f77718` (baseline, 2026-12-14) |

## Verification Proofs
- **Phase P + Dual A-Gate (R1 & R2):** Both Opus 5.5 and Gemini 4 Neon audited the design; all P0/P1/P2 findings resolved (including removing RN 0.88-deleted `InteractionManager`, dropping `FrameAwareRegistry` pause, keeping `useAtomValueWhileVisible` unsubscribed while hidden/backgrounded with 0 lazy atom recomputations, separating `inactive`/Android `blur` from real `background`, extracting parent `useAppActive()` hooks in `ThreadRouteScreen`/`ThreadDetailScreen`/`WorkspaceRootScreen`/`AccountMenuPopover`).
- **Touched Mobile Test Suites + All 4 Guard Suites (fresh):**
  - `pnpm --filter @goat/mobile test src/state src/features/workspace src/features/home src/features/threads src/features/goat-bot src/reactCompilerCoverage.test.ts src/colorClassCoverage.test.ts src/startupModuleGraph.test.ts src/hermesRuntimeSafety.test.ts`
  - Result: **501 / 501 test files passed, 5,506 / 5,506 tests passed, 0 failures, 0 skips** (including `reactCompilerCoverage`: 1,986/1,986, `colorClassCoverage`, `startupModuleGraph`, `hermesRuntimeSafety`, plus new regression proofs in `foreground-resume-coordinator.test.tsx`, `use-visible-atom-value.test.tsx`, `resume-freeze-regression.test.tsx`).
- **Workspace Typecheck (fresh):** `pnpm -r typecheck` -> exit `0` across all 22 workspace packages; `pnpm --filter @goat/mobile typecheck` -> exit `0`.
- **Lint (fresh):** `pnpm lint:oxlint` -> `Found 0 warnings and 0 errors` across 12,339 files.
- **Ratchets (fresh):** `pnpm check:ratchets` -> exit `0` (`mobile-file-lines-over-1000: 26/26`, `non-null-assertions: 0/0`, `casts-to-any: 0/0`, `frontend-layer-violations: 0/0`).
- **Disk Preflight:** `scripts/disk-preflight.sh` -> ok (`154 GB free`, kache 2.4.0 ok).
- `NOT RUN:` real-device Hermes sampling profile / live iOS or Android device timing measurement (no physical device attached to this lane; deterministic render-count, recomputation-count, listener-count, and phase-ordering tests prove all L3 invariants).

## Open Gaps
- Discipline check (`node scripts/check-discipline.ts origin/goat2 HEAD`) on committed HEAD and Dual C-Gate review (2 independent `antigravity / gemini-4-neon` reviewers per owner directive).
