# W4-3 Escape stack and N-0 needs-you count split

## Goal
One Escape press is answered by exactly one layer (a popover closes without also stopping the running turn or
computer use), and the rail bell, desktop dock badge and system tray show the same needs-you total as the host's
person inbox, whether or not OS notification banners are on.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `5dbfa52bff` (2026-12-10). Observed by reading code at that commit:

- `apps/web/src/v1/seam/goat2/cua/escapeCoordinator.ts` (#4847) already orders the CUA layers in 9 tiers on a window
  capture listener; the emergency stop answers only Cmd/Ctrl+. and Cmd/Ctrl+Shift+Escape (#4688 removed bare Escape).
  Cmd+. from inside an editor already stops computer use (window capture runs first).
- Escape `stop_turn` (`apps/web/src/ui-state/shortcuts.ts`, window bubble) skips a prevented event and any overlay in a
  fixed selector list that missed Base UI `select-popup`, `combobox-popup` and `autocomplete-popup` (a `role="listbox"`
  without `aria-modal`): Escape that closed such a popup also stopped the turn.
- `useAssistantCitationTarget` dismissed a citation on Escape without consuming it: the same Escape stopped the turn.
- `ContextUsageRing` and `ModelChip` already kept their Escape from `stop_turn` (consumed, or `role="dialog"`).
- Every needs-you total summed `card.openAsks + openResends` (`apps/web/src/requests/needsYouCount.ts`), which includes
  a child's ask the host routed to its live parent; the host's inbox marks those `counted: false`
  (`crates/goat2-host-core/src/bot/decisions.rs:316`) and its push badge counts only counted items
  (`crates/goat2-host-core/src/push/doorbell.rs`).
- The tray (`apps/web/src/desktop/trayMenuFeed.ts`) already counted independently of the OS banner mode; only the dock
  badge follows `hasDesktopNotifications` (`apps/web/src/notifications/ThreadNotifications.tsx`).

## Decisions
- Kept the existing CUA coordinator and #4688's owner decision: bare Escape never stops computer use; tier 8
  (`stop_turn`) is the bottom of the stack. `apps/web/src/ui-state/escapeStack.ts` documents the 9 tiers and owns the
  tier 2/3 selectors (generic Base UI `*-popup`, minus tooltip, toast, sheet, preview card, closed and hidden), used by
  `stop_turn` and the preview stack collapse.
- The host person inbox (`client.watchInbox`) decides this machine's count once loaded; remote cards and threads the
  inbox could not read (`unreadable`) keep their card count (review P2s on `0c5c496991`); before it loads the card sum
  stands. One reader per client (`apps/web/src/requests/inboxCountFeed.ts`) feeds bell, dock badge and tray.
- The citation file is a GOAT 1 lift: recorded as an `adapted:` line in `scripts/v1-lift.d/timeline.txt`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4-3-escape-coordinator-badge-sync` | Lane P-4 | apps/web Escape stack + needs-you count | see READY report (2026-12-10) |

## Verification Proofs
- RED on baseline behaviour, GREEN with the fix: `pnpm exec vitest run --project unit` on
  `src/requests/needsYouCount.test.ts`, `src/desktop/trayMenuFeed.test.ts`, the Escape stack app test and
  `useAssistantCitationTarget.escape.test.tsx`: 6 failed with the production changes stashed, all pass with them.
- Gates on the branch tip: see the READY report.
- NOT RUN: Electron dev app manual pass, browser-project (Playwright) tests, Rust (no Rust changed).

## Open Gaps
- P2 (review): with an expanded preview card and an active citation highlight, Escape collapses the preview first
  (window capture) and leaves the highlight; tier 4 should win. Next step: register the citation dismissal as a
  coordinator layer above `overlayPanel`.
- OS notification banners still decide on card asks (`apps/web/src/notifications/cards.ts`); a parent-routed child ask
  can still raise a banner. Next step: gate attention banners on the inbox's counted items with a wake on inbox change.

