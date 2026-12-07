# Thread details: Remove worktree as a quiet row action

## Goal
In the details card of a thread on another machine, removing its worktree is a trailing trash icon in the
"Worktree · <machine>" row, shown on row hover or keyboard focus (always on touch), never a standalone outline
"Remove" button on its own line (owner request 2026-12-07, relayed by the coordinator).

## Baseline & Audit Evidence
- Baseline `origin/goat2` 53999655ae. Observed (Chromium render of the real details card): an always visible outline
  "Remove" button on its own line under the row.
- Inferred from code: `apps/web/src/v1/seam/goat2/details/V1ThreadDetailsPopover.tsx` rendered `RemoteWorktreeRemove`
  as a separate child after `RemoteRunContextRow`.
- GOAT 1 @ 916b5ccc1b2 has no worktree removal in thread details (`removeWorktree` only in `hooks/useThreadActions.ts`,
  the thread delete flow); the local thread's worktree row (BranchToolbar panel row) has no row actions, only a
  right-click copy-path menu. So the design is new; it follows v1's hover-revealed row icons (`opacity-0`, group hover,
  `pointer-coarse:opacity-100`, as `ProjectPinButton.tsx`).

## Decisions
- `RemoteRunContextRow` takes `action` (rendered after its folder icon) and `notice` (a line under the row).
- `RemoteWorktreeRemove` renders a ghost icon-xs trash button with tooltip and aria-label from the new web key
  `details.removeWorktree` (9 locales), hidden until row hover or focus-visible, visible on coarse pointers and while
  its dialog is open or the removal runs; its refusal is the notice. The confirmation dialog is unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_remote_worktree_remove_hover | lane FC | details row action + tests | see the PR (2026-12-07) |

## Verification Proofs
- `RemoteWorktreeRow.browser.test.tsx`: fails on 53999655ae (no "Remove worktree" control), passes after: the icon is in
  the row on the folder icon's line, opacity 0 until hover, reached by Tab and shown on focus, Enter opens the confirm
  dialog, Cancel sends nothing, a refusal shows under the row, and no button reads "Remove" outside the dialog.
- `RemoteWorktreeRemove.browser.test.tsx` updated to the new trigger; details browser and unit tests pass.
- NOT RUN: full CI lanes (manual batch only); packaged-app visual check.

## Open Gaps
None.
