# Worktree handoff in the thread details

Base: `f4a94725ecf135419d8781d26cb91d9eac325091` (`origin/goat2`).

The owner reported (2026-12-12) that "Create worktree for this thread" sat in an odd place: `apps/web/src/threads/thread-mode/ThreadColumn.tsx` drew `WorktreeHandoff` as a full-width `<details>` bar between the status banners and the composer, while the thread details card already holds the workspace rows.

Change:

- `apps/web/src/threads/WorktreeHandoff.tsx`: the handoff is a thread details row (`ThreadDetailsControl`, branch icon, chevron) whose branch form opens under it; Escape folds the form and keeps the key from the details popover. `threadOffersWorktreeHandoff` keeps the column's guard (a workspace without a worktree, not archived, no active run; a fenced or failed-preparation thread runs nothing). The result moved to a small store (`useWorktreeHandoffFeedback`), since the form leaves once the thread has its worktree; `WorktreeHandoffResult` uses the panel's tokens and a drawn close icon.
- `apps/web/src/details/V1ThreadDetailsPopover.tsx`: the row is the last item of the workspace section (below Open in and the project scripts), at full and compact density, local and remote threads.
- `ThreadColumn.tsx`: no handoff form; the result shows above the composer in the status banners' column (672px, centred in the lane) until dismissed.
- Fake host: scene `?fake=worktree-handoff` (billing thread idle in a local workspace) and a `handoff_worktree` answer in that scene only, with a failed setup script.

Split panes and side chats drew the old bar too; they have no thread details card, so the handoff is offered where the thread is open with its details.

Verification:

- `apps/web/e2e/worktree-handoff.spec.ts` (Playwright, fake host): light and dark at 1440x900 (row in the inline details, none in the composer area, form, submit, result centred and at most 672px, dismiss) and a narrow window (row in the details popover, Escape folds the form and leaves the popover open). 3 passed; with the three changed UI files reverted to the base, all 3 failed.
- `vitest run` of `WorktreeHandoff.test.tsx`, `remoteWorkspace.screen.test.tsx`, `V1ThreadDetailsPopover.controls.test.tsx`, `V1ThreadDetailsPopover.browser.test.tsx`, `demoPresets.test.ts`: 6 files, 48 tests passed.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` (0 problems; no strings changed) and `node scripts/check-discipline.ts origin/goat2 HEAD`.
