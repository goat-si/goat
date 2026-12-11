# Perf-R9: web streaming and typing re-renders, effect and manual-memo diet

## Goal
While a thread streams an answer, only the timeline redraws: the composer, its banners and the history control stay as
they are. While a person types, only the composer redraws: the timeline (and a large diff open beside it) stays as it
is. The `react-effect-hooks` and `manual-memo-hooks` ceilings go down by what this slice removes, with no new React
Compiler bailout and no new `useRenderPhase` call. TS-only; no change under `apps/web/src/sidebar/` or
`apps/web/src/files/FileMarkdownWysiwyg.tsx`.

## Baseline & Audit Evidence
- Baseline `origin/goat2` ed6cc456f96 (2026-12-12). `pnpm check:ratchets` (observed): react-effect-hooks 141 / 141,
  manual-memo-hooks 37 / 37, use-render-phase-calls 35 / 35, react-compiler-bailouts 0 / 0.
- In the four hot folders (`timeline/`, `changes/`, `bot-home/`, `composer/`) the ratchet counted 18 effects and
  21 manual memo hooks (observed, `measureRepoRatchets`).
- Render counts on the threads screen at the profiled load (140 cards, 11 running), Chromium with React Compiler as the
  app ships, `apps/web/src/perf/timelineStreamingRenders.browser.test.tsx` run on the baseline sources (observed):

  | Step | Before (ed6cc456f96) | After |
  |---|---|---|
  | 10 streamed deltas into the open thread | 632 renders, composer subtree 10x each | 382, composer 0 |
  | 5 typed characters | 143 renders, V1ThreadTimeline 5 | 69, timeline 0 |
  | 10 deltas with a 3,600-line diff open | 693 | 443, diff subtree 0 |
  | 5 typed characters with the diff open | 135, V1ThreadTimeline 5 | 69, diff and timeline 0 |

- Why (read from the compiled output, `oxc-transform-react` as apps/web ships it, and from per-render identity probes):
  - `useComposerAttachmentUploads` builds `items` in `useRenderPhase`, so `uploads` was a new value on every
    render of the thread column; it fed `useV1ThreadComposerState` and every composer prop.
  - `useProviderUsage` computed its reading from a value passed to `selectUsage` across the clock's hooks, so the
    compiler could not cache it: a new reading (and a new store subscribe function) per render, which rebuilt the
    status banners.
  - In `ThreadColumn`, `run`, the setup actions and `submit` sit between hooks and were new closures per render;
    they reached `useThreadRunControls` (the stop button), the send button and the editor's handlers.
  - The timeline element's cache scope in `ThreadColumn` read `dock` (new on every key), and inline `history`,
    `onOpenAgentsPanel` and `onCancelSetup` closures were rebuilt with it; the banner stack's scope read the whole
    `view` (new on every delta) for `view.lines` and `view.running`.
  - `WorkerPanel`'s private one-second interval re-rendered the panel, but the compiled panel cached `now()` on
    inputs the tick did not change, so the elapsed time only moved when the thread changed (inferred from the compiled
    output; the tick was a wasted render).

## Decisions
- `useComposerAttachmentUploads.ts`: a per-composer items sharer returns the previous array while every item keeps the
  same fields (the render-phase read stays; no new `useRenderPhase`).
- `agents/useProviderUsage.ts`: the source lookup moved into its own hook (`useUsageSource`), so the reading after the
  clock is cached on source, model and the clock value.
- `threads/thread-mode/ThreadColumn.tsx`: `run`, `retryPreparation`, `skipSetup`, `approveSetup`, the timeline's
  set-draft, agents-panel, cancel-setup and load-older handlers, and the composer's change and submit handlers use
  `useStableCallback` (they run from handlers only); the history control value and the banner stack's lines and running
  items are read into locals before the JSX. New hooks sit next to existing hook calls so no cache scope is split.
- Manual memos removed (12), each checked in the compiled output to land in a cache block keyed on the old deps or a
  finer set: `useThreadComposerState` (`setDraft`, `setLargePastes`, `setDraftWithPastes`, `handleLargePaste`,
  `removeLargePaste`, `expandLargePaste`), `useComposerTriggers` (`selectItem`, `dismiss`, `onTriggerEvent`,
  `onEditorKeyDown`), `V1ThreadTimeline` (`openTurnDiff`, `steerSources`).
- Effects removed (2): `ThreadFind`'s close reset of the load attempt joins the load effect (both follow `open`);
  `WorkerPanel`'s interval becomes the shared visibility-aware `secondTick` through `useSyncExternalStore`, and the
  second is an argument of the clock read so the compiled panel reads the clock each second.
- Kept, with the reason: `V1ThreadTimeline` `projectedItemsById` (`checkpointRollback.test.tsx`, in the plain unit project, holds its
  consumers at one render across deltas; tried and put back), `projectedLines` (hidden `webLocale` input), `childProjected` and
  `optimisticMessages` (cross later hooks; without a memo `useIncrementalTimelineEntries` would set state on every
  plain render); `steerOrder.ts` facts and order (merging them would recompute the facts on every delta);
  `ComposerPromptEditor` `extensions` (TipTap editor identity); `useComposerTriggerSources` port and items. The
  remaining counted effects in these folders are external sync: TipTap attribute and value sync, window listeners
  (paste-as-text, outside pointer, Escape), menu anchor measurement and aria mirroring, debounced workspace search,
  CUA target refresh, the reply-target registration, the timeline host install and the review host install.
- Ceilings: react-effect-hooks 141 -> 139, manual-memo-hooks 37 -> 25 (`scripts/ratchets.json`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_perf-r9-web-streaming-effects-diet | Perf-R9 lane | this slice | see PR (2026-12-12) |

## Verification Proofs
On the branch, rebased on `origin/goat2` 5f0bf3c5672 (2026-12-12, observed):
- `vitest --project browser src/perf/timelineStreamingRenders.browser.test.tsx`: 3 passed; on the baseline sources the
  same file fails all 3 (counts in the table above).
- `vitest --project unit --project unit-compiled` (all of apps/web): 1086 files, 7477 passed, 1 skipped, 3 failed. The 3
  (`src/remainingHexTokens.test.ts`, `src/paper/parts.test.ts` x2) fail the same way on 5f0bf3c5672 without this slice.
- `vitest --project browser` on `src/timeline src/changes src/bot-home src/composer`, `threadsScreenRenders` and the new
  file: 39 files, 120 passed, 2 failed (`BotChatGrokRhythm` dark bubbles, `ComposerPrimaryActionPolish` pinned bot
  tile); both fail the same way on 5f0bf3c5672 without this slice.
- `pnpm -r typecheck`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0.
  `pnpm check:ratchets`: exit 0 (react-effect-hooks 139 / 139, manual-memo-hooks 25 / 25, use-render-phase-calls
  35 / 35, react-compiler-bailouts 0 / 0).
- `node scripts/react-compiler-bailouts.ts` on every touched file: CLEAN.
- Independent review (Codex gpt-6.1-terra, high): round 1 BLOCK (P1: `WorkerPanel.test.tsx` still spied on
  `clearInterval`; P2: the diff test's stream waited for words the first test had drawn), both fixed; round 2 APPROVE,
  no P0-P3.
- NOT RUN: Electron dev build, a manual pass in the packaged app, the `browser-perf` project (frame-rate gates).

## Open Gaps
- `V1ChangesSurface` still renders once per streamed delta (`useThread` / `useThreadView` for the log revision); what
  it draws does not. A narrower thread subscription would take it to 0.
- Inside the timeline, `ThreadFind`, `TimelineMinimap` and `MessagesTimeline`'s fork and rollback handlers still change
  per delta (they read the projected items, which streaming changes).

