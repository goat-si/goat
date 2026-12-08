# Mobile ThreadFeed structural split

## Goal

Split `apps/mobile/src/features/threads/ThreadFeed.tsx` (3,896 lines, the longest production file in
`apps/mobile`) into cohesive modules under `apps/mobile/src/features/threads/thread-feed/`, with no
behavior, visual or performance change. `ThreadFeed.tsx` stays the entry point with the same exports.

## Baseline & Audit Evidence

- Baseline `origin/goat2` at `ce998517d2` (2026-12-08). Observed: `ThreadFeed.tsx` 3,896 lines; the
  `ThreadFeed` component alone ran about 1,690 lines and `renderFeedEntry` 845.
- Perf invariants read from `docs/lanes/goat2_mobile_perf_long_threads.md`: `IsolatedFeedEntry`
  comparator, `listAppearanceData` / `listExtraData` keys, `recycleItems={false}`,
  `rowTracksWidgetSizeVisible` narrowing, `TurnThreadTargetsContext` cache.
- `src/reactCompilerCoverage.test.ts` pins `deriveThreadFeedPresentation` as cached inside
  `ThreadFeed.tsx`, so `useThreadFeedPresentation` stays in the entry file.

## Decisions

- Moved code is copied verbatim by line range; only imports and hook/function wrappers are new.
- Component-body extractions are contiguous blocks called at the same position, so effect,
  layout-effect, focus-effect and imperative-handle order is unchanged. Only `useState`/`useRef`
  calls without effects changed position.
- The user/assistant message branch of `renderFeedEntry` became `renderMessageEntry`, a plain
  function (no extra component layer); `renderItem` became `renderThreadFeedRow` with the same
  wrapper tree.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ts_r2_split_mobile_thread_feed` | ts r2 split lane | ThreadFeed split | `947d97586d` (2026-12-08), held for the .2 release freeze |

## Verification Proofs

On `947d97586d` unless noted:

- `pnpm --filter @goat/mobile typecheck` -> clean.
- `vp test run --project unit --project react src/features/threads src/reactCompilerCoverage.test.ts src/lib/filePreview.test.ts`
  -> 172 files / 2,732 tests passed (baseline `ce998517d2`: 172 / 2,709; the 23 new cases are the
  compiler-coverage compile check for each new file, all with zero bailouts).
- `pnpm run check:ratchets` -> pass; `node scripts/check-discipline.ts` -> 0 findings.
- Line counts: `ThreadFeed.tsx` 935; largest new module `renderMessageEntry.tsx` 573.

NOT RUN: `GOAT Dev iPhone` simulator before/after benchmark (pure move; the long-thread JS harness does
not render `ThreadFeed`).

## Open Gaps

- Land after the .2 release freeze lifts (coordinator opens the PR).
