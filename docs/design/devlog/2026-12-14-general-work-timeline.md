# General background task progress

## Scope and audit

Desktop and web share the worker inspector. At 02c9b890c6efc22a572b8b80541950448c49681c, apps/web/src/app/Workspace.tsx:582 opens WorkerPanel, and apps/mobile/src/features/goat-bot/MobileBotWork.tsx:923 opens Home peek. GOAT 1 at bd37d35b333b used a separate activity stream and thread link in apps/mobile/src/features/goat-bot/MobileBotPeek.tsx:113–147. The new vertical timeline is specific to general work.

Astra and Grok plan audits identified the task versus thread distinction, mixed siblings, stale run state and unsupported task mutations. Use an explicit worker kind, the scoped worker thread, its own run and the existing thread actions. A report provides a milestone. Only a successful run can close with a result. The owner requested Ready with no CI labels and coordinator-owned iOS evidence before merge.

## Regression baseline

- Chromium in both themes exposed a raw document command in the main view. Both assertions in GeneralWorkTimeline.browser.test.tsx failed.
- WorkerPanel.test.tsx failed its new start-state assertion (11 existing tests passed). MobileBotWork.offline.test.tsx failed the same assertion on a paired chore row (16 existing tests passed).
- The shared suite could not import the new projector before implementation.
