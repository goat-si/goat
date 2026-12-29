# Web CPU, RAM, and Renderer Performance Sweep

## Goal
Eliminate high-frequency CPU, React re-render, DOM observer, timer, and cache-retention hotspots across the web UI (`apps/web/src/{components,timeline,sidebar,threads,composer,bot-home}`) with zero visual regressions, especially at 4,200+ sidebar threads and during 60fps live streaming.

## Baseline & Audit Evidence
Base: `origin/goat2` @ `d3a821103c` (2026-12-29). Two independent read-only audit workers plus direct source verification identified 14 concrete hotspots (all inferred from source and verified with targeted regression tests):

1. **Incremental sidebar card projection falloff (`apps/web/src/threads/listCards.ts:127-143`, `apps/web/src/threads/botCodingFold.ts:62-75`)**: `createListCardsProjector` required `live === cards` and `last.threadId === ui.threadId`, silently falling back to a full 4,200-card `rebuildList` (plus 4,200 `new Set()` allocations in `botWorkOwnerOf`) on every quiet streaming tick or thread switch and skipping `publishCardRevision`.
2. **Synchronous layout-effect project cache pruning (`apps/web/src/sidebar/ThreadSidebarList.tsx:180-183`, `apps/web/src/sidebar/sidebarProjectCache.ts:30-33`)**: `pruneProjectCache` enumerated all 4,200 cards via `Object.values(cards).map(...)` synchronously inside `useLayoutEffect` on every `cards` commit even when `projectCache.size === 0` or on in-place `shellsData.delta` commits.
3. **3x O(N) fleet card equality scans (`apps/web/src/threads/threadScopedCards.ts:24-49`, `apps/web/src/threads/ThreadMode.tsx:160-163`)**: `ThreadMode` subscribed to 60Hz `useHostSelector` instead of `useCardsSelector`, and `threadScopedCardsEqual` ran 3 full `for..in` scans over 4,200+ cards instead of checking `changedCardKeys(prev, next)`.
4. **60Hz full-map bot coding fold scans (`apps/web/src/threads/useBotCodingFoldKeys.ts:45-82`)**: Subscribed to 60Hz `client.subscribe` instead of `cardsSubscribeOf(client)` and ran `runningBotCodingKeys(cards)` over all cards even when `cards === lastCards` or a single card changed.
5. **O(N) delta scans and `Object.values(cards)` in `shellsDelta` (`apps/web/src/sidebar/sidebarPartitionCache.ts:175-209`)**: Scanned both `cards` and `before` maps and allocated `Object.values(cards)` (solely for `.length`) on every single-card delta.
6. **O(N) `Object.values(cards)` scan per card change in `useChildCardsForThread` (`apps/web/src/timeline/childSubagentRows.ts:331-428`)**: Re-scanned all cards via `Object.values(cards)` on every unrelated card delta in the fleet.
7. **Duplicate unfiltered `MutationObserver` on timeline `scrollNode` (`apps/web/src/components/chat/timelineScrollTarget.ts:90-104`)**: Both `timelineViewport.ts` and `useTimelineEndPin.ts` attached separate `subtree: true, attributes: true` (unfiltered) observers directly on `scrollNode`, forcing 2x synchronous layout reads on every streaming token, `data-timeline-scrolling`, `data-goat-reveal-settled`, and `data-row-laid-out` mutation.
8. **O(M x L) user-message turn memory log scans (`apps/web/src/components/chat/TurnMemoryDetails.tsx:338-365`)**: Every mounted `UserMessageTurnMemory` row subscribed to 60Hz `client.subscribe` returning `threads[threadId].lines` and the entire `receipts` Map, re-rendering all historical user rows and re-scanning all log lines whenever a later turn appended any completed item (and subscribing even on `steer` messages).
9. **O(N_links x N_cards) markdown link scans and full-cards subscriptions (`apps/web/src/components/chat/MarkdownThreadLink.tsx:61-295`, `apps/web/src/timeline/conversationLinks.ts:47-55`)**: `MarkdownConversationLink` subscribed to the full `cards` object (re-rendering on every unrelated card update and allocating `Object.values(cards)`), while `MarkdownStandardThreadLink` and `MarkdownCodexThreadLink` ran full card scans and `JSON.stringify` per mounted link.
10. **Streaming `TimelineRowCtx` and forked-thread context invalidation (`apps/web/src/timeline/V1ThreadTimeline.tsx:400-450`, `apps/web/src/timeline/replyCaptionRows.tsx:41-47`, `apps/web/src/timeline/forkHistoryProjection.ts:19-60`)**: `renderCuaOrHtmlRow` inside `useRenderPhase` and uncached `withReplyCaptionRows` created fresh function references every streaming delta when CUA receipts, outbox items, or bot `replyCaptions` existed; forked threads rebuilt `images` and `decorations` context maps on every streaming text delta.
11. **Inline `client.subscribe` closures and completed-card subscriptions in `WorkflowTimelineCard` (`apps/web/src/timeline/workflow/WorkflowTimelineCard.tsx:27-43`)**: Passed fresh inline `(changed) => client.subscribe(changed)` closures (resubscribing every render), allocated a fresh `Map` per render, and subscribed even on completed workflows.
12. **Perpetual 30s `setInterval` ignoring `hasRetries()` (`apps/web/src/threads/useRemoteReadSync.ts:51-59`)**: Subscribed to 60Hz `client.subscribe` and ran an unconditional 30s `setInterval` forever even when `remoteReads.hasRetries()` was false.
13. **60Hz subscriptions on card-only/conditional panels (`apps/web/src/composer/V1ThreadComposer.tsx:91`, `apps/web/src/composer/useComposerTriggerSources.ts:165,195`, `apps/web/src/composer/useActiveSkillHarness.ts:47`, `apps/web/src/components/chat/ThreadAutomationsPanel.tsx:429`, `apps/web/src/components/chat/ComputerUseHistorySection.tsx:180`)**: Subscribed to 60Hz `client.subscribe` where `cardsSubscribeOf(client)` or conditional subscriptions suffice.
14. **Unbounded caches and hidden-tab playback (`apps/web/src/components/chat/MermaidDiagram.tsx:53-91`, `apps/web/src/components/chat/markdownRenderer.ts:36`, `apps/web/src/timeline/proofTimelineStore.ts:378`)**: Bounded `MermaidDiagram` KaTeX math cache with `LRUCache` + `registerIdleReclaimer` and cleared `probe.innerHTML` after measure; registered `markdownRenderer` unmounted cache with `registerIdleReclaimer`; paused `proofTimelineStore` playback ticks when `document.visibilityState === "hidden"`.

## Decisions
1. **Shrink-only perf-guard allowlist update**: Eliminating `Object.values(cards)` in `shellsDelta` and `useChildCardsForThread` plus removing the raw `setInterval` in `useRemoteReadSync` cleared 3 entries in `scripts/perf-guards-allowlist.json`; ran `node scripts/check-perf-guards.ts --shrink` to keep `pnpm check:ratchets` green and lock in the improvement.
2. **Preserve background retry for failed remote reads**: Per the existing allowlist rationale on `useRemoteReadSync.ts`, failed remote read marks still retry in the background when `remoteReads.hasRetries()` is true, while idle sessions keep 0 armed timers.
3. **Zero React Compiler bailouts and zero new effect/memo hooks**: All optimizations use module-level `WeakMap` / bounded `LRUCache` / `cacheLast` / `cardsSubscribeOf` so `node scripts/react-compiler-bailouts.ts` stays at 0 bailouts and `ThreadSidebarList.tsx` stays at 1,000 lines.
4. **Zero visual changes**: Pure CPU/RAM/render/observer/timer optimizations (`ui-screenshot-waived`).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip (2026-12-29) |
|---|---|---|---|
| `goat/bae8bc9f` | web perf audit & patch lane | `apps/web/src/{components,timeline,sidebar,threads,composer}` + `scripts/perf-guards-allowlist.json` | `6e9264e544` plus this devlog commit (delivered via `git bundle`, not pushed) |

## Verification Proofs
All observed fresh on `6e9264e544` (exact commit SHA before this devlog entry):

- Targeted web unit & regression suite (`pnpm --filter @goat2/web exec vitest run --project unit ...`, 38 files including 6 new perf-invariant test files): **38 passed, 321 tests passed, 0 failed**.
- React Compiler compiled tests (`pnpm --filter @goat2/web exec vitest run --project unit-compiled ...`, 5 files): **5 passed, 49 tests passed, 0 failed**.
- `pnpm --filter @goat2/web typecheck`: **PASS** (exit 0).
- `pnpm check:ratchets`: **PASS** (exit 0; `0` React Compiler bailouts across 7,315 files; `8/8` perf guards pass after shrinking 3 entries from `scripts/perf-guards-allowlist.json`; `450/450` unwired seams; `0` non-null assertions; `0` file-lines-over-1000; `0` recessed-precision-web-invariants).
- `pnpm check:parity`: **PASS** (exit 0; `surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 66 with shared golden vectors; 0 finding(s)`).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (`discipline: 0 finding(s)`).
- `git diff --stat origin/goat2..HEAD -- crates/`: **0 files changed (`crates/goat2-host-core/src` `+0L`)**.
- Independent Code C-Gate review (2 rounds, `antigravity-3` / `gemini-4-neon` high): Round 1 returned `REQUEST_CHANGES` (5 P1, 1 P2 — all fixed with regression tests); Round 2 returned **`APPROVE`**.
- UI evidence: `ui-screenshot-waived` (zero visual, layout, styling, or copy changes).

NOT RUN: full `apps/web` unit test suite, Playwright browser/E2E suites (including `timelineScrollClamp.browser.test.tsx`), `apps/desktop`, `packages/goat2-client`, and Rust suites (no changes outside `apps/web/src/`, `scripts/perf-guards-allowlist.json`, and `docs/design/devlog/`).

## Open Gaps
- P2: `BotTimelineOverlay.tsx` `MutationObserver` still coalesces via rAF on subtree mutations inside bot chat timelines (already rAF-throttled; left untouched to avoid risking slot-placement regressions).
- P2: `ThreadSidebarGroupedViews.tsx` and `ThreadSidebarProjectsView.tsx` still contain allowlisted `Date.parse()` inside `.sort()` comparators (tracked in `scripts/perf-guards-allowlist.json`).
