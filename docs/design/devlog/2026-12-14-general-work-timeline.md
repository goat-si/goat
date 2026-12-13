# General background task progress

## Scope and audit

Desktop and web share the worker inspector. At 02c9b890c6efc22a572b8b80541950448c49681c, apps/web/src/app/Workspace.tsx:582 opens WorkerPanel, and apps/mobile/src/features/goat-bot/MobileBotWork.tsx:923 opens Home peek. GOAT 1 at bd37d35b333b used a separate activity stream and thread link in apps/mobile/src/features/goat-bot/MobileBotPeek.tsx:113–147. The new vertical timeline is specific to general work.

Astra and Grok plan audits identified the task versus thread distinction, mixed siblings, stale run state and unsupported task mutations. Use an explicit worker kind, the scoped worker thread, its own run and the existing thread actions. A report provides a milestone. Only a successful run can close with a result. The owner requested Ready with no CI labels and coordinator-owned iOS evidence before merge.

## Regression baseline

- Chromium in both themes exposed a raw document command in the main view. Both assertions in GeneralWorkTimeline.browser.test.tsx failed.
- WorkerPanel.test.tsx failed its new start-state assertion (11 existing tests passed). MobileBotWork.offline.test.tsx failed the same assertion on a paired chore row (16 existing tests passed).
- The shared suite could not import the new projector before implementation.

## Implementation and verification

- 2211727570 pinned the reproductions. At 4fc76c9dd4 the clients share the runtime entry point. The implementation lives in packages/shared/src/generalWorkTimeline.ts because the Part 13 ratchet prohibits new non-shim files in client-runtime. The native sheet uses the threadEnvironment commands directly to avoid a feature import cycle. No ratchet ceilings changed.
- Astra C review caught a stale task list masking a finished worker and a retained web answer leaking into an empty retry. Both regressions failed at 4fc76c9dd4. At 5ffd6e8a05 the worker completion time and run ID scope the result. Web discards the unscoped excerpt, and the projector recognizes saved artifact metadata. Astra rechecked both fixes and passed them.
- At 5ffd6e8a05 the runtime projector, bot channel and thread projection suites passed 61 tests. The inspector, presentation and seam suites passed 45. MobileBotWork and peek suites passed 171, including scoped thread actions, empty start, live completion, disclosure and back navigation. Three Chromium tests passed, including preview dismissal with focus restoration.
- NOT RUN: Release Hermes simulator proof belongs to the coordinator on the final PR head.
- At 5ffd6e8a05, pnpm -r --workspace-concurrency=2 typecheck completed all 21 packages. pnpm check:ratchets passed with zero React compiler bailouts and zero frontend layer violations. Oxlint --deny-warnings passed on all 15 changed TS/TSX files. pnpm check:i18n found 0 missing keys across 9 languages. The shared tests check the translated timeline key set independently.
- A final CSS specificity correction restored button outlines while preserving Stop. The Chromium rerun passed 3/3 with both themes inspected. Before and after use the same synthetic worker and simulated host clock.
- Grok C review at 4fc76c9dd4 independently found both attempt issues and a third loss of disclosure when all planned items were pending. At 18029a1859 the new completed, failed and stopped cases all lost both command phases. Retaining phases unless a visible started step can own the details passed all nine projector cases.
