# User message Edit, Fork and Copy (v2)

## Goal

On a user message the hover bar offers three quiet actions: Edit, Fork and Copy. Edit turns the bubble into an inline
editor that resends as a new in-thread branch (`< 1 / 2 >`). File restore lives only inside that editor: an opt-in
checkbox (default off) previews and applies the checkpoint plan with the resend, and "Restore files only" restores files
and keeps the conversation. Fork forks the conversation before the message into a new thread whose draft is the prompt.
The old "Edit from here" popover (four rows with colliding copy), the separate Rewind and Revert buttons and the copy to
composer button are gone. Owner spec v2 (2026-12-16), lane msg-edit-fork-ux-v2.

## Baseline & Audit Evidence

Baseline `054e7b82d2` (goat2). Observed by reading code at that commit:

- `apps/web/src/components/chat/TimelineUserMessageRow.tsx` rendered `RewindUserMessageButton` (pencil, opened the
  `RewindBranchDialog` modal) and `RevertUserMessageButton` (aria-label "Edit from here", opened `EditFromHereMenu`)
  side by side, plus `CopyToComposerButton` in non-git threads.
- `apps/web/src/timeline/EditFromHereMenu.tsx` offered "Restore files in this thread" with a pencil and the subtitle
  "Load this prompt for editing" next to "Revert to here" ("Rewrites files only; keeps conversation"), "Fork & edit from
  here" and "Copy prompt to composer".
- Rewind, preview and apply already existed: `branchActions.ts` (`rewind_branch` with `restoreCheckpointTurn` and
  `expectedPlanHash`), `state/checkpointPlanRestore.ts` (dry-run preview, exact-plan apply, one Undo strip),
  `CheckpointRestorePreview.tsx`, `CheckpointRollbackDialog.tsx` and `TurnForkMenu.tsx`.

## Decisions

- Reuse the branch controller as the editor's state: `openRewind` now opens the inline editor on the row whose local
  run id matches, and the controller gains `restoreFilesOnly`. No new host command or contract.
- The file box shows only when `resolveRewindCheckpointTurn` finds a ready checkpoint paired with the message (needs
  the host's checkpoint plan restore). While checkpoints load or failed, the editor says so instead of offering restore.
- "Restore files only" applies the plan the editor previewed (checkbox on). Without a preview it opens the existing
  `CheckpointRollbackDialog`, which re-checks external edits and previews before anything is written.
- Fork forks at the previous visible run (the conversation before the message) and puts the prompt in the new thread's
  draft; `TurnForkMenu` asks same folder or new worktree where a worktree fork applies. The first message and steered
  messages have no run before them: Fork is disabled with a tooltip on the first message and hidden on steer rows.
- Remote threads keep Fork and Copy; in-thread branching is off for remote threads, so they get no Edit. Their files
  still restore from the checkpoint item and the Changes panel.
- The inline editor is its own chunk (`DeferredUserMessageInlineEditor`), preloaded on hover or focus of Edit.
- `MessagesTimeline.tsx` is a hashed v1 lift (`rowsFilter.test.ts`), so its `onRevertToTurnCount` prop stays and
  `V1ThreadTimeline` passes `noop`; no row reads it now.

## Wiring (UI -> context -> controller -> host)

| Step | UI (row / editor) | Context | Controller / handler | Host |
|---|---|---|---|---|
| Edit | `EditUserMessageButton` | `TimelineBranchContext.onOpenRewind` | `useTimelineBranchController.openRewind` | none |
| Editor shown | `DeferredUserMessageInlineEditor` | `TimelineBranchContext.editing` | controller `dialog` state | none |
| Resend | editor `[data-user-message-resend]` | `onConfirmEdit` | `confirmRewind` -> `executeRewindBranch` | `rewind_branch` |
| Files on | `[data-restore-files-toggle]` | none | `previewCheckpointRestore` | `checkpoint_restore` dryRun |
| Restore & resend | resend with plan | `onConfirmEdit` | `rewind_branch` + `restoreCheckpointTurn`, `expectedPlanHash` | `rewind_branch` |
| Files only, previewed | `[data-restore-files-only]` | `onRestoreFilesOnly(planHash)` | `applyCheckpointPlan` | `checkpoint_restore` apply |
| Files only, no preview | `[data-restore-files-only]` | `onRestoreFilesOnly()` | `onConfirmRestoreFiles` -> rollback dialog | `checkpoint_restore` |
| Undo strip | timeline footer | checkpoint store | `setUndoAvailable` (one strip) | `checkpoint_redo` |
| Stale plan | editor re-preview | outcome `{ stale }` | `settle` | `stalePlan` refusal |
| Cancel / Escape | editor | `onCancelEdit` | `cancelEdit` | none |
| Fork | `ForkUserMessageButton` | `TimelineMessageForkContext.onFork` | `useMessageForkContext` | none |
| Fork target | none | `forkable` set | `deriveMessageForkTargets` | none |
| Fork menu | `TurnForkMenu` | none | `setForkMenu` with `initialDraft` | none |
| Fork run | menu item or direct | none | `executeFork` -> `forkOperation` | `fork_thread` |
| Copy | `MessageCopyButton` (unchanged) | none | clipboard | none |

## Proofs

- Red first: `apps/web/src/timeline/userMessageEditFork.browser.test.tsx` committed at `5df3ea1b30` failed 6/6 on the
  old head (no Edit or Fork on the hover bar); green after `4075e0c995`.
- Older Edit-from-here tests moved to the editor and standalone Fork at `7b0166da5f`; locales at `bfd44c5b5d`.

## Review

Round 1 (codex gpt-6.3-astra, `054e7b82d2..9d962fc020`): FAIL with two P1s, fixed at `a8a6df9520`.

1. P1, fixed: one run can carry several queued user messages, so keying the edit by run opened two editors and resent
   the first message's text from the second row. The edit is now keyed by message id (`branchActions.ts` edit target,
   row match and editor `key`). Regression "edits the right message when one run carries two queued messages" failed
   before the fix (observed: 2 failed, 6 passed with only the fix reverted) and passes after.
2. P1, fixed: forking a remote child's inherited message sent the parent's raw id, so the fork opened and got its draft
   under an unscoped id. `executeFork` now gives raw source ids the card's machine key. Regression in
   `turnFork.test.tsx` (`d8ca69bc20`, direct and menu paths) failed 2/2 with only that line reverted and passes after.
3. P2, fixed: the checkpoint pairing was frozen when Edit opened. It is now derived on every render, a preview for
   another turn is dropped, leaving the thread closes the edit, and a settled request closes only itself. Regression
   "offers the file restore once checkpoints finish loading while the editor is open" failed before and passes after.
4. P2, kept: remote threads have no in-thread branching, so their rows no longer restore files from the message; the
   checkpoint item and the Changes panel still do. The owner spec puts file restore only inside Edit.
5. P3, fixed: trailing blank line in this entry.

## Open

- NOT RUN: full web suite, workspace suites, packaged app on a live host.
