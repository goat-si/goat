# Reorder the workspace rail

## Goal and baseline

On 2026-12-10, working tree on `ingw/goat2-native-titlebar` at `def37a42ed3c1632db5c97104cb2d8b177e4a346`. Observed in `apps/web/src/app/Workspace.tsx` that the main bot, pinned bots, Threads and More occupied fixed Paper slots. The More menu could already reorder middle destinations. The account and runtime status actions occupied a separate pinned footer.

## [Decision Log]

- **Purpose.** Let a person move any navigation icon directly to the position of another, including across the divider, and retain that choice across launches.
- **Constraint.** Older local profiles store middle destinations in `railPrefs.order`, bot membership in `railBots`, and visibility in `shown` and `hidden`. More also supports one-step movement and reset.
- **Alternatives considered.** The provider list uses dnd-kit with separate grips. The bot sidebar already uses the browser’s native drag events. A second order setting would require synchronizing two persisted sequences on each move and reset.
- **Choice.** Reuse native drag-and-drop and `UiStore`. `ui-state/workspaceRailOrder.ts` expands legacy orders and records one mixed `railPrefs.order`. `app/Workspace.tsx` supplies visible buttons to `shell/SortableWorkspaceRail.tsx`. The renderer writes through a functional store update on a valid drop or Alt+Shift+Up/Down on a focused icon. The existing menu reorders destinations within their slots.
- **Reason.** The browser distinguishes a click from a drag, and the original button owns navigation and tooltips. The Account menu handles a completed click so pressing the avatar can start a drag. Namespaced ids distinguish bot shortcuts from destinations and allow the store to retain hidden, host-gated and foreign ids.
- **Impact.** The existing Paper layout and divider remain. Account starts docked below status controls. Moving Account into the icon order records its id. Returning it to the bottom drop target removes that id, so upgraded profiles also retain the original dock. The drop target appears only during an account drag to avoid reserving space in the footer. Moving an icon across sections reparents it, so keyboard moves restore focus to the matching button. Both More and Settings use the existing reset path. Preferences are local to the client.

## Verification

Observed on the working tree above:

- `pnpm --filter @goat2/web exec vitest run --project unit src/ui-state/workspaceRailOrder.test.ts src/ui-state/shellPolish.test.tsx src/bot-home/RailMoreBotSearch.test.tsx src/app/rail.test.tsx src/shell/RailThreadsButton.test.tsx src/v1/seam/goat2/RailAccountMenu.test.tsx src/v1/seam/goat2/RailAccountMenu.owner.test.tsx` passed 38 tests covering migration, retained ids, pinning, More, reset and existing button behavior.
- `pnpm --filter @goat2/web exec playwright test e2e/workspace-rail-order.spec.ts e2e/fleet-update-rail.spec.ts --grep 'drag and keyboard|Account starts|fleet update stays'` passed all three scenarios in Chromium against the workspace Vite server. The empty fake scene uses normal local storage. Checks covered a legacy saved order, ignored outside and external drops, navigation moves across the divider, reload, focus, Enter, click and reset. Account moved from its default dock to the top, persisted after reload, opened its menu, and returned to the bottom with both mouse and keyboard. Dropping a different icon on docked Account moved that icon to the end of navigation. The existing fleet-update scenario confirmed the update control stayed in the footer.
- `git diff --check` passed.
- NOT RUN: packaged desktop restart or a live-host run. Browser reload reconstructs the same persisted UI store.
