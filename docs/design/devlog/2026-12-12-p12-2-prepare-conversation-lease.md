# P12-2: shared prepareConversation lease, GOAT Bot route preload, cached thread reveal

Lane: P12-2 (PRD Part 12 Wave B, NAV-02 / NAV-04), mac-studio. Branch `perf/p12-2-prepare-conversation-lease` from `origin/goat2` @ e4e4d597d2.
Class: C3 (mobile state + navigation warmup + feed reveal; no wire/contract change).

## Problem (origin/goat2 e4e4d597d2)

1. `apps/mobile/src/features/workspace/useSelectWorkspaceDetail.ts` `startOpeningDetail` returns early for every detail except `Thread`, so selecting GOAT Bot (main or a member) prewarms nothing.
2. `apps/mobile/src/deferred-route-screens.ts` evaluates `GoatBotRouteScreen` (and `ThreadRouteScreen`) with a synchronous `require()` on the first render of the route, i.e. on the first tap.
3. `apps/mobile/src/state/threads.ts` `startOpeningEnvironmentThread` mounts `environmentThreads.stateAtom` and releases it after a fixed 3 s timer: duplicate taps stack mounts, nothing bounds how many conversations are held, and a slow first route render can outlive the hold.
4. `apps/mobile/src/features/threads/ThreadFeed.tsx` hides the list (opacity 0) until `feedHasLanded` confirms the end within 8 px, else until a 500 ms timer after `onLoad` (or 650 ms after mount). LegendList already holds its rows hidden until its own end landing settles (`readyToRender`, patched `insetEndRevealHold`), so for a feed whose rows were resident at first render the extra 500 ms is pure blank.

## Plan

### P1 lease (new `apps/mobile/src/state/prepare-conversation.ts`, pure, no app imports)
- `createConversationLeases({ open, maxLeases = 2, holdMs, setTimer, clearTimer })` -> `{ prepare(input), nextGeneration(), active(), cancelAll() }`.
- `PrepareConversationInput = { destination: "thread" | "bot"; environmentId; threadId?; botId?; chatThreadId?; taskId?; generation? }`.
- Key = destination|environmentId|threadId|botId|chatThreadId|taskId. Conversation thread = threadId for "thread", chatThreadId for "bot"; missing -> null, nothing opened (a bot with no resolved chat thread never borrows another).
- Generation: omitted -> next counter value. A generation lower than the newest accepted is stale -> null, nothing opened.
- Same key while held -> coalesced: same lease, generation bumped, hold re-armed, `open` not called again.
- `open(target)` returns a release or null (null = guard refused, e.g. queued creation) -> no lease recorded, so a later prepare after delivery opens.
- More than `maxLeases` -> the lowest generation is released. Hold expiry releases. `lease.cancel()` idempotent.

### P2 wiring in `state/threads.ts`
- `conversationLeases` with `open` = queued-creation guard (`selectThreadCreationDetail`, unchanged semantics) + `appAtomRegistry.mount(environmentThreads.stateAtom(detailRef...))`; hold 10 s (replaces fixed 3 s; bounded by max 2).
- `prepareConversation(input)`: stale check first; then thread destination keeps `recordMachineFocus`; both destinations start `hydrateEnvironmentThreadTailCache`; then `conversationLeases.prepare`.
- `startOpeningEnvironmentThread(env, thread)` stays exported as `prepareConversation({destination:"thread", ...})` (callers: useSelectWorkspaceDetail, workspace-selection-store launch).
- Prewarming only mounts state atoms; it never calls `threadEnvironment.visit` / writes local reads.

### P3 GOAT Bot selection (`useSelectWorkspaceDetail.ts`)
- `startOpeningDetail`: Thread unchanged behaviour via prepareConversation; GoatBot -> `preloadConversationRoute("GoatBot")` + `goatBotConversationTarget(params, reads)`:
  - taskId set -> null (task conversation is resolved by its screen; module preload only).
  - no botId -> main bot: saved `botRef` from `mobilePreferencesAtom` (`loadedMobileGoatBotSelection`), the same ref GoatBotRouteScreen's main chat reads.
  - botId -> member from `keptAtom("bots", mobileGoatBotHomeEnvironmentIdAtom)` with role "member", same botId, state != "deleted", and goatBotMembers capability; else null. Never the main bot's conversation.
- `useSelectWorkspaceDetail` schedules `preloadConversationRouteScreens()` once per JS runtime via `requestIdleCallback` (timeout 2 s) after the workspace list mounts; runtimes without `requestIdleCallback` skip the preload (first render loads as today).

### P4 route preload (`deferred-route-screens.ts`)
- Export `preloadConversationRouteScreens()` (ThreadRouteScreen + GoatBotRouteScreen loaders) and `preloadConversationRoute(name)`; require stays inside functions so `startupModuleGraph.test.ts` keeps both modules off app start.

### P5 cached reveal (`ThreadFeed.tsx`)
- Remember whether this ThreadFeed's first render already had rows for the mounted list key (resident: cached L1/L2 rows, contentPresentation ready).
- Resident mount: at `onLoad` reveal when `feedHasLanded` passes (unchanged), else after two animation frames instead of 500 ms (LegendList already held rows hidden through its own end-landing settle). Mount cap 650 ms unchanged.
- Non-resident (list became filled while visible, i.e. uncached load): unchanged distance check + 500/650 ms fallbacks.

## Verification floor
- RED on base (final code; production files stashed, new tests kept): useSelectWorkspaceDetail "prepares the GOAT Bot conversation a selected bot row opens" (prepareGoatBotConversation never called) and the idle preload test fail; threads.test "loads a GOAT Bot conversation through the same lease and holds at most two" and "prepares a named member's own conversation and never the main bot's for an unknown one" fail; ThreadFeed.cached-reveal "shows a thread opened from cached rows once its list holds still" fails (still hidden at 100 ms); prepare-conversation.test cannot load (module absent). The regression guards (thread selection, uncached load, moving list, landed at load) pass on base and after.
- `pnpm --filter @goat/mobile typecheck`, targeted vitest incl. reactCompilerCoverage / colorClassCoverage / startupModuleGraph, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- NOT RUN in lane: Hermes simulator evidence (production .tsx changed: ThreadFeed.tsx) -> origin Mac thr_9e715430.


## A: pre-build audit (2026-12-12)

- Opus 5.5 advisor (`aside exec -m opencodex/anthropic/claude-opus-5-5 --effort high`): GO-WITH-FIXES (blockers=1). P1: a blind two-frame reveal after onLoad reveals exactly the cached lists that are still moving (a landed list already reveals at once, ThreadFeed.tsx reportLanding). Proposed: reveal a cached list once its geometry holds still for consecutive frames, keep the 500/650 ms caps. P2: match readability and capability for members, one idle job per screen with a caught load error, guard both route screens in startupModuleGraph's DEFERRED_FROM_STARTUP, keep Thread selection on startOpeningEnvironmentThread.
- Grok 4.7 (task thr_8a4cab4c1970f19d59f58920e04ce604, serviceTier default): two High. (1) The two-frame force reveal shows an unlanded list (Android never engages LegendList's inset-end reveal hold since contentInsetStartAdjustment is 0). (2) The bot target must mount member.environmentId + sessionThreadId, require goatBotMembers, read the kept roster as `{ bots }`, lease nothing while preferences load, and skip a bot whose shown chat may be another chat tab (MobileBotChatSwitcher keeps the picked tab in a module-private map under goat-bot/, not editable here).
- Disposition (near-pass): (2) folded as written. (1) folded with the advisor's rule, which is not a forced reveal: a cached list shows when it lands or when contentLength, scrollLength and scroll stay identical for FEED_STEADY_REVEAL_FRAMES (3, the same count as LegendList's INSET_END_REVEAL_STABLE_FRAMES) frames in a row; any change resets the count, so rows still being measured (Android included) stay hidden until the unchanged 500 ms / 650 ms fallbacks. An :empty -> :filled remount is never "cached" (the flag is taken on the feed's first render). Test ThreadFeed.cached-reveal "keeps cached rows hidden while the list is still moving" pins that.

## B: what changed versus the plan

- GOAT Bot resolution lives in `state/prepare-conversation.ts` (`goatBotConversation`, pure) and `state/threads.ts` (`prepareGoatBotConversation` with the app reads). Importing preferences / kept-roster stores into useSelectWorkspaceDetail.ts pulled expo native modules into 1 unrelated test that mocks `expo` (src/lib/filePreview.test.ts failed, base passed); useSelectWorkspaceDetail now imports only state/threads and deferred-route-screens.
- `state/goatBotHomeEnvironment.ts` gains `mobileGoatBotSelectionAtom` (the selection its home atom already derived) so threads.ts needs no preferences import (that import loads expo in state tests).
- Member readability uses the keptPerComputerStore flags (catalog entry, connection not refused, no restart pending); a refused bot-list read clears the kept roster itself (useKeptPerComputer).
- Known limits: a task route (`taskId`) and a bot with other open chat tabs get the module preload only; selection does not call setFocusedEstablishmentEnvironment for a bot's computer (unchanged).
- `apps/mobile/vite.config.ts` registers the new jsdom test file in the react project list.

## C: verification (local, mac-studio)

- RED on base (production files stashed, new tests kept): 14 new tests failed, 11 existing passed; behavioural probe without the new reset export: "prepares the main bot's saved conversation" and "prepares a named member's own conversation" failed with prepareConversation never called; ThreadFeed.cached-reveal "shows a thread opened from cached rows once its list holds still" failed (still hidden at 100 ms).
- GREEN: `pnpm --filter @goat/mobile test` 1021 files, 9383 passed, 1 skipped (pre-existing); `pnpm --filter @goat/mobile typecheck` exit 0; reactCompilerCoverage + colorClassCoverage + startupModuleGraph + workspace-selection-store 1918 passed; `pnpm check:ratchets` exit 0.
- NOT RUN: Hermes simulator capture (production .tsx changed: ThreadFeed.tsx); handed to the origin Mac for PR evidence.
- NOT RUN: on-device measurement of which reveal path a cached feed takes today (landed / 500 ms / 650 ms).


## C: post-build review

- Opus 5.5 advisor, round 1 on fb9ab70811: GO-WITH-FIXES (blockers=1). P1: a stray `+` at the start of a threads.test.ts line (left over from building the patch; parsed as unary plus). Fixed. Also taken: the idle preload has no 2 s deadline (it waits for real idle time); the "no idle callbacks" test injects `null` instead of relying on the default parameter; a frame-cap test for the watcher; the lease comment says no caller passes a generation yet.
- Grok 4.7 (fresh reviewer, task thr_7fe3891593d7e8f3a47b7c5abec1dae2), round 1 on fb9ab70811: FAIL. P1: on a list where LegendList's inset-end hold does not run (Android; iOS without automatic insets), `getState().scroll` is optimistic: LegendList writes it before the native list moves (@legendapp/list react-native.js:2474), so "still geometry" alone can reveal a list that has not landed. P2: the resident flag survived a filled -> empty -> filled remount of the same list. P3: leases outliving a test's registry in threads.test.ts.
- Fix: the steady rule now also needs a native scroll event for the mounted list whose offset is within 2 pt of LegendList's (LegendList's `lastNativeScroll` is the same raw contentOffset, react-native.js:6602) and that holds still with the rest; without one the 500 ms fallback stands. The resident flag clears once the list key leaves `:filled`. threads.test.ts cancels held leases before disposing the registry (`cancelPreparedConversations`). The new ThreadFeed.cached-reveal cases "keeps cached rows hidden until the native list confirms LegendList's offset" and "keeps a cached list that emptied and filled again on the timed fallback" fail on fb9ab70811 and pass after.
- Lease key: computer + conversation thread (a bot chat and a direct tap on that thread share one lease), not the longer key in the plan; `held()` replaces the planned `active()`; selection does not call a tap-time module preload (idle preload only).

