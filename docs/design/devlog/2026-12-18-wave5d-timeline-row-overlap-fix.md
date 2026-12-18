# Wave 5D — Timeline Stale ~90px Row Overlap & Thread-Switch Overlap Flash

- **Base SHA (`origin/goat2`)**: `f1705a93bbe`
- **Class**: C3 (virtualized timeline layout + `content-visibility: auto` + `@legendapp/list` web patch)
- **Goal**: Permanently eliminate two user-reported P1 timeline rendering defects in `apps/web`:
  1. Permanent / stale row overlap where an assistant markdown message is clipped/overlapped around ~90–110px by the following `thread-cards` / `artifact-cards` rows.
  2. 1–3 frame text-overlap / wrong-scroll flash when switching between threads before rows snap to their real positions.

## Root-Cause Investigation (Empirical Chromium Findings)

1. **Permanent ~90px overlap (`@legendapp/list` web + `ResizeObserver` quiescence — proven red after 30 frames with zero user input)**:
   - Repro (`P1-3a`, unpatched `origin/goat2` `f1705a93bbe`): when `ResizeObserver` has already reported `422px` for a row (`a1`), and a subsequent pre-paint `measureContainersInLayoutEffect` reads a transient `90–92px` height (pre-paint collapse / fallback read) and writes `sizesKnown.set("a1", 92)` before the element returns to `422px` prior to Chromium's rendering update, `ResizeObserver` compares `currentSize (422)` against `lastReportedSize (422)`, sees no change, and emits **zero** callbacks. After 30 frames with zero input: `domH(a1) = 422, leg(a1) = 92, a1.bot = 484, tc.top = 154, OVERLAP = 330px` permanently.
   - Related persistence vectors in `apps/web/node_modules/@legendapp/list/react.mjs`:
     - `useOnLayoutSync` (`:5385-5391`) advances `prevRect = rectObserved` unconditionally before `emit()` / `updateItemSizesBatch`'s container ownership check (`:4831`), and even on `0x0` rects.
     - `measureContainersInLayoutEffect` (`:4979`) and `scheduleWebShrinkMeasurement` (`:5447-5456`) do not skip `0x0` boxes (and `measureContainersInLayoutEffect` can overwrite an existing `sizesKnown` entry with a `content-visibility: auto` skipped height).
     - `applyItemSize` (`:4853-4880`) does not bail early when `index === undefined` (when `getFixedItemSize` is unset).

2. **Pre-paint / Frame-1 overlap on append & `LIVE -> FINAL` (`rowVisibility.ts` + `runOrScheduleMVCPRecalculate`)**:
   - `apps/web/src/timeline/rowVisibility.ts:21-26` stamps `data-row-laid-out=""` on the very first `IntersectionObserver` callback even when `height <= 0` or while `data-row-live=""` (streaming) is active. When a streaming message finalizes (`data-row-live` removed) in the same commit that expands markdown and mounts `thread-cards` + `artifact-cards`, `content-visibility: auto` newly arms on that commit; Chromium treats newly armed `content-visibility: auto` elements as skipped until the next rendering update, collapsing `offsetHeight` to the stale streaming height / `90px` fallback during `measureContainersInLayoutEffect`.
   - `runOrScheduleMVCPRecalculate` (`react.mjs:4758-4763`): when `state.mvcpAnchorLock` is active (after `onLoad`, `MessagesTimeline.tsx:1519` turns `initialScrollAtEnd` off, and `dataChanged` sets `mvcpAnchorLock`), `updateItemSizesBatch` defers `calculateItemsInView` to `requestAnimationFrame` instead of recomputing `containerPosition` synchronously before paint. Proven in Chromium (`R1-vis`): appending `assistant-tall` (422px), `thread-cards` (66px), `artifact-cards` (66px) paints `thread-cards` at `top: 156` (370px overlap) and `artifact-cards` at `top: 208` (318px overlap) on the committed frame before the next rAF.

3. **Thread-switch overlap & jump flash (both keyed `ThreadMode` remount and in-place switch)**:
   - Normal thread switching in `apps/web/src/threads/ThreadMode.tsx:742` keys `<V1StartedThreadCanvas key={canvasKey}>`, remounting `MessagesTimeline` and `LegendList` fresh.
   - Keyed at-end open (`rememberedPosition?.atEnd !== false`) already hides via `LegendList`'s `readyToRender === false` (`f1: opacity 0, scrollTop 7577 -> f2: opacity 1, scrollTop 7577`). However, post-`onLoad` data changes (e.g. `openingFirstEntryId` releasing older pages or newly appended rows) hit `mvcpAnchorLock` deferral unless `measureContainersInLayoutEffect` recalculates synchronously.
   - Keyed middle-restored switch (`rememberedPosition?.atEnd === false`) sets `initialScrollAtEnd = false`, so `LegendList` sets `readyToRender = true` (`opacity: 1`) immediately at `scrollTop = 0`, while `startTimelinePositionRestore` calls `list.scrollToIndex(...)` which waits in `runWhenReady` (`react.mjs:7368-7386`) for >= 2 stable frames. Proven in Chromium (`ThreadMode` real audit): `f0..f2: opacity=1, scrollTop=0 -> f3: opacity=1, scrollTop=2324`.
   - In-place switches (`displayThreadKey` changes without unmounting `MessagesTimeline`) keep `LegendList` mounted with `readyToRender = true` (`opacity: 1`) while `startTimelinePositionRestore` waits in `runWhenReady` AND `mvcpAnchorLock` defers container repositioning.

## Finalized 4-Layer Plan (A-Gate R2 Cleared — Opus P1-R2-1 + All P2/P3 Incorporated)

1. **Core Virtualizer (`patches/@legendapp__list@3.3.5.patch` web bundles `react.mjs`, `react.js`, `react-native.web.mjs`, `react-native.web.js` + `pnpm-lock.yaml`; mobile `react-native.*` untouched)**:
   - Add `isContentVisibilityAutoSkipped(element)`: guarded by `typeof element.checkVisibility === "function"` (safe for jsdom/unit tests; non-`content-visibility` LegendList users fall through as not skipped). Fast path checks `checkVisibility({ contentVisibilityAuto: true })` on `element`, `frame = element.firstElementChild`, and `content = frame.firstElementChild` (zero `getComputedStyle` on visible rows); only checks `getComputedStyle(frame).contentVisibility === "auto"` when `content` reports not visible.
   - In `measureContainersInLayoutEffect(ctx, targetContainerIds)`:
     - Skip `0x0` measurements (`rect.height === 0 && rect.width === 0`).
     - If `isContentVisibilityAutoSkipped(element)` and `ctx.state.sizesKnown.has(itemKey)` is already true, skip overwriting the existing known size and mark `sawSkipped = true`.
     - Pass `immediate = true` to `updateItemSizesBatch(ctx, measurements, true)`.
     - Schedule ONE deduplicated `"reconcileContainerSizes"` rAF (guarding `!state.scheduledWork.has("reconcileContainerSizes")` because `scheduledWork.frame` replaces existing entries) when `measurements.length > 0 || sawSkipped`.
   - In `scheduleWebShrinkMeasurement` (`react.mjs:5447-5456`, **Opus P1-R2-1 fix**):
     - Drop the deferred shrink update **ONLY** when `!element.isConnected` or measured `width === 0 && height === 0`.
     - When `isContentVisibilityAutoSkipped(element)` is `true`, **do NOT drop the update** — apply the `rectangle` (`layout`) already reported by `ResizeObserver` instead of re-reading a skipped fallback, so a shrinking row that arms `content-visibility: auto` never leaves a permanent oversized gap.
   - Bail early in `applyItemSize` when `index === undefined`.
   - In `useOnLayoutSync`, do not advance `prevRect` on `0x0` observations; also attach a capture-phase `contentvisibilityautostatechange` listener on `element` (cleaned up on unmount) that triggers `scheduleContainerSizeReconcile(ctx)` when `!event.skipped` (direct trigger when any skipped row un-skips).
   - In `runOrScheduleMVCPRecalculate(ctx, immediate = false)`: preserve `userScrollAnchorReset`; when `immediate` is true (passed ONLY from `measureContainersInLayoutEffect` and `reconcileContainerSizes`, NOT ordinary `ResizeObserver` callbacks), cancel pending `"mvcpRecalculate"` and run `calculateItemsInView(ctx, { doMVCP: true })` synchronously before paint.
   - Out-of-RO post-layout self-repair `reconcileContainerSizes(ctx, retryCount = 0)`:
     - Scheduled via `ctx.state.scheduledWork.frame(..., "reconcileContainerSizes")` (auto-cancelled on unmount, guarded by `has("reconcileContainerSizes")`) from `measureContainersInLayoutEffect`, `!ownsMeasuredItem` drops in `updateItemSizesBatch`, and capture-phase `contentvisibilityautostatechange` (`!event.skipped`).
     - Iterates mounted `ctx.viewRefs` (`O(mounted)`), verifies ownership (`containerItemKey`), `indexByKey`, `element.isConnected`, non-`0x0`, and `!isContentVisibilityAutoSkipped(element)`. Applies mismatches (`knownSize === undefined || Math.abs(actualSize - knownSize) > 1`) via `updateItemSizesBatch(ctx, corrections, true)` after updating `setContainerLayoutBaseline`.
     - Allows at most 1 bounded retry rAF (`retryCount === 0 && sawSkipped`) if a mounted row was still auto-skipped on the first rAF; otherwise strictly quiescent at rest (zero polling).
   - **Documented residual limits (Opus P3)**:
     - Past `ContainerLayoutCoordinator`'s 8-pass synchronous cap (`react.mjs:5011-5021`), remaining newly mounted rows still defer measurement by one frame; `reconcileContainerSizes` likewise repairs transient RO-quiescent mismatches on the following animation frame.

2. **Row Skipping (`apps/web/src/timeline/rowVisibility.ts`; `rowVisibility.css` unchanged for INV-10 ratchet)**:
   - Maintain a `WeakSet<Element>` (`armedRows`) so late IO/RO callbacks after `disarmTimelineRowSkipping` or React 19 ref cleanup are strictly ignored (Astra P3).
   - Only stamp `data-row-laid-out=""` once `entry.boundingClientRect.height > 0`; defer `height <= 0` rows via a shared `ResizeObserver` until `height > 0`, then re-observe with `IntersectionObserver`.
   - Export `disarmTimelineRowSkipping(row: HTMLElement | null): (() => void) | undefined` which removes `row` from `armedRows`, removes `data-row-laid-out`, unobserves from both observers, and returns a React 19 cleanup function.

3. **Timeline UI (`apps/web/src/components/chat/MessagesTimeline.tsx` + `apps/web/src/timeline/rowsFilter.test.ts`)**:
   - Single shared `isLiveRow` boolean in `renderItem` for both `data-row-live` and `ref={isLiveRow ? disarmTimelineRowSkipping : armTimelineRowSkipping}`.
   - No `dataKey={listIdentityKey}`.
   - Bounded, independently-gated visual restore mask separate from logical `restoringThreadPosition`:
     - Track previous row boundary (`firstRowId`, `lastRowId`) on identity changes so in-place identity key upgrades with unchanged rows (e.g. `BotChat.tsx:151` adding machine to `chatKey` while rows are identical — Opus P2-R2-1) do **not** flash `opacity-0`.
     - `needsRestoreMask = restoreReady && citationRequest === null && !sameTranscriptIdentityUpgrade && (rememberedPosition?.atEnd === false || listOpenedOn !== listIdentityKey)` (strictly excludes empty threads with `parentThreadLink` / `historyControls` / `footer` because `restoreReady` requires `rows.length > 0`).
     - Visual fail-open ceiling `RESTORE_MASK_MAX_MS = 250` (Opus P2-R2-2: safe on loaded CI while still bounding running-thread switches; does NOT mark positioning complete). `maskExpired` state resets on every `identityChanged` AND whenever `!needsRestoreMask` (handles `A -> B -> A` cleanly — Astra P2-2 & Opus P3).
     - Apply **only `opacity-0`** (NO `pointer-events-none`) + `aria-busy={maskingThreadRestore ? "true" : undefined}` on `<LegendList>` while `maskingThreadRestore` is true, so user wheel/pointerdown hits `viewport.scrollNode`, cancels restore, and reveals immediately.
   - Record exact verbatim adaptations in `apps/web/src/timeline/rowsFilter.test.ts`.

4. **Red-First Regression Tests & Proof (`apps/web/src/timeline/timelineRowOverlap.browser.test.tsx`, `apps/web/src/timeline/rowVisibility.browser.test.ts`)**:
   - Real assertions (effective ancestor opacity walking up to host, sorted visual geometry, target scroll position; zero placeholder assertions), verified RED on `f1705a93bbe` BEFORE production edits and GREEN after:
     1. 30-frame quiescent permanent-overlap regression (zero input after transient pre-paint collapse when RO already reported real height).
     2. Assistant markdown + `thread-cards` + `artifact-cards` frame-0 and post-settle overlap regression (including `LIVE -> FINAL` with `data-timeline-row-skip`).
     3. Shrinking row that arms `content-visibility: auto` during deferred shrink (Opus P1-R2-1 regression — no permanent oversized gap).
     4. Keyed `ThreadMode` switch (at-end + middle-restored `atEnd: false`) and in-place `MessagesTimeline` switch (zero visible overlapping rows, zero unmasked `scrollTop=0` flash before target lands).
     5. Empty thread with `historyControls` / `parentThreadLink` / `footer` stays visible (`effectiveOpacity === 1`) and clickable; in-place identity upgrade with same rows (BotChat pattern) stays visible; wheel during restore cancels and reveals immediately; running/streaming thread switch never stays hidden past the fail-open ceiling.
     6. `rowVisibility.browser.test.ts`: `0px -> >0px` deferred arming, `disarmTimelineRowSkipping` live->final, and late-callback guard after disarm.
     7. Streaming frame-time measurement (verifying A11 frame-cost goal still holds).

## Audits

| Gate | Reviewer | Round | Verdict | Summary |
|---|---|---|---|---|
| A-Gate | Astra (`codex/gpt-6.3-astra`, `high`) | R1 | FAIL | 3 P1 — all resolved in R2 |
| A-Gate | Opus (`codex/anthropic/claude-opus-5-5`, `high`) | R1 | FAIL | 2 P1 + 3 P2 — all resolved in R2 |
| A-Gate | Astra (`codex/gpt-6.3-astra`, `high`) | R2 | **PASS** | 0 P0 / 0 P1; P2/P3 implementation notes incorporated |
| A-Gate | Opus (`codex/anthropic/claude-opus-5-5`, `high`) | R2 | **PASS (after P1-R2-1 devlog fix)** | 1 P1 (`scheduleWebShrinkMeasurement` apply RO rect when skipped instead of dropping) — fixed in plan above; Opus confirmed no R3 needed |
| C-Gate | Astra (`codex/gpt-6.3-astra`, `high`) | R1 | **PASS** | 0 P0 / 0 P1; P2/P3 test tightenings applied |
| C-Gate | Opus (`codex/anthropic/claude-opus-5-5`, `high`) | R1 | **PASS** | 0 P0 / 0 P1 / 0 P2; P3 test/devlog tightenings applied |

## Verification Proofs

### Red-First Proofs (Unpatched `origin/goat2` `f1705a93bbe`)
- `pnpm --filter @goat2/web exec vitest run --project browser src/timeline/timelineRowOverlap.browser.test.tsx` -> **4 failed / 1 passed (5)**:
  - RO-quiescent permanent overlap after 30 frames (zero input): **FAIL** (`expected 330 to be <= 1`)
  - Frame-0 assistant markdown + `Wave 5C` + `GOAT 2 Composer Controls` append under `mvcpAnchorLock`: **FAIL** (`frame-0 overlap 364px > 1`)
  - Keyed `ThreadMode` switch to middle-restored thread (`atEnd: false`): **FAIL** (`expected 0 to be > 500`, painted visible at `scrollTop = 0`)
  - In-place `MessagesTimeline` switch `A -> B`: **FAIL** (`A->B visible overlap 34px > 1`)

### Green Verification (Patched Tree)
- `pnpm --filter @goat2/web exec vitest run --project browser src/timeline/timelineRowOverlap.browser.test.tsx src/timeline/rowVisibility.browser.test.ts` -> **13/13 passed** (`timelineRowOverlap.browser.test.tsx` 7/7, `rowVisibility.browser.test.ts` 6/6)
- `pnpm --filter @goat2/web exec vitest run --project browser src/timeline/threadSwitchScroll.browser.test.tsx src/timeline/sendBottomScroll.browser.test.tsx src/timeline/ScrollToEndPosition.browser.test.tsx src/timeline/olderPagesKeepPosition.browser.test.tsx src/perf/timelineStreamingRenders.browser.test.tsx src/perf/threadsScreenSurfaces.browser.test.tsx` -> **20/20 passed** across 6 suites
- `pnpm --filter @goat2/web exec vitest run --project unit src/timeline/rowsFilter.test.ts` -> **4/4 passed** (SHA-256 adaptation pin verified)
- `pnpm --filter @goat2/web exec vitest run --project unit --testTimeout 20000 src/__tests__/recessedPrecisionGate.test.ts` -> **5/5 passed**
- `pnpm --filter @goat2/web typecheck` -> **0 errors**
- `pnpm check:ratchets` -> **0 regressions** (`recessed-precision-web-invariants: 0/0`, `raw-resize-observer: 0/0`)
- `pnpm lint:oxlint` on changed TS files (verified in Opus C-Gate) -> **0 findings**
- `@2x` Playwright visual evidence (`before-row-overlap.png`, `after-row-overlap-fixed.png`, `after-thread-switch-clean.png`): Before `overlapA1Tc = 179px`, After `overlapA1Tc = 0px, overlapTcAc = 0px, legA1 = 271px`

### NOT RUN
- `NOT RUN: cargo test --workspace / Rust checks` (zero Rust files touched)
- `NOT RUN: apps/mobile simulator / mobile tests` (zero `apps/mobile` or mobile `react-native.*` bundle changes)
- `NOT RUN: full workspace pnpm -r test` (scoped to `@goat2/web` timeline/perf/unit/typecheck/ratchet suites + `ci:web` opt-in CI label)
