# Mobile terminal screen, one-tap header terminal button, Home live heads order

## Goal

A chat thread on a phone shows only the chat: no `[chat | terminal]` segment under the header and no terminal drawn
inside the chat screen. The thread header's `>_` opens the thread's terminal on its own screen in one tap, on iPhone
and Android alike. The `+` sheet offers New chat (one tap) and New terminal (machine and folder already filled in). On
Home, Priority stays first and a peer's subagent never shows as a top-level "Other machines" row. On web, the sidebar's
New terminal keycap beside + New chat works on the New chat screen too.

## Baseline & Audit Evidence

Baseline `origin/goat2` `5436de3bf6` (2026-12-10).

- Reported (owner, 2026-12-10, phone screenshots): two `>_` controls stacked under the thread header; the top part of a
  chat's timeline blank under the segment; "Other machines (1)" with a "Review: ..." subagent above Priority on Home.
- Inferred from code: `ThreadTerminalLensHost` (added by #5080, `dddee6bdfc`) wrapped `ThreadScreenBinding` in
  `apps/mobile/src/features/threads/ThreadRouteScreen.tsx` and drew `ThreadLensSegment` over every phone thread.
  #5080 did not touch `ThreadFeed` or `ThreadDetailScreen`, and `ThreadTerminalRouteScreen.tsx` and
  `useTerminalExitNavigation.ts` had no commits after `dddee6bdfc`.
- Inferred from code: `fleetLiveHeadRows` (`packages/goat2-client/src/fleetLiveHeads.ts`) drops heads whose shell is
  loaded before it folds children under parents, so a running child whose parent is loaded becomes its own row; Home
  rendered `ThreadListLiveHeads` in the list header, above Priority.
- Observed now: `fleetLiveHeads.test.ts` "never lists a subagent as its own row" failed before the fix with
  `['t-ask', 't-child']`; `HomeSyncIndicator.test.tsx` "lists other machines' live rows after the threads" failed
  before the fix.

## Decisions

- Owner (2026-12-10): terminals are a separate screen, not an inline lens. The lens host, its segment/bar, store and
  hook, and the lens-only key bar are removed; `ThreadTerminalRouteScreen.tsx` and `useTerminalExitNavigation.ts` are
  restored to their `dddee6bdfc^` state. `openTerminalInThread` (now `apps/mobile/src/features/terminal/openThreadTerminal.ts`)
  always opens the `ThreadTerminal` route.
- Phones (`usesOneTapTerminalButton`): the header `>_` is one button to the terminal screen; its glyph fills
  (`terminal.fill`, selected on Android) while a terminal runs, and the label carries the count. The native iOS header
  bridge (`V5StackHeader`) forwards no badge or selected state, so the filled glyph is the indicator. Project scripts move
  to the thread's `...` menu as "Run {script}"; the terminal screen's own menu switches, opens and closes terminals. An
  iPad keeps the Terminal menu.
- Home: subagent heads (a head with a parent) never get a row of their own in the mobile wrapper
  (`apps/mobile/src/features/fleet/fleetLiveHeads.ts`); other machines' rows render in the list footer. The bots fold
  stays in the header (not reported).
- Web: the sidebar keycap and Cmd+Option+T start the open New chat with a terminal beside it (`resolveQuickTerminal`
  in `apps/web/src/mux/newChatTerminal.ts`); the Pane Switcher Strip was already limited to a narrow Space with more
  than one pane and gains a single-view test.
- `@goat2/client`'s lens, foldable and key-bar helpers stay in the package (library code, untouched here); no app uses
  them after this change.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-mobile-thread-header-terminal-lens-ux` | mobile terminal UX lane | mobile + web | see PR (2026-12-10) |

## Verification Proofs

Recorded in the PR body for the pushed head.

NOT RUN: iOS Simulator / Android emulator run and screenshot (lane machine is Linux; the coordinator verifies on the
iOS Simulator before TestFlight). NOT RUN: Chromium visual check of the sidebar keycap tooltip.

## Open Gaps

1. Mobile simulator evidence for the PR Evidence check: boot `GOAT Dev iPhone` on the PR head, open a thread with a
   terminal, upload the screenshot with `scripts/pr-evidence-upload.sh`.
2. Decide whether to delete the now-unused lens helpers from `@goat2/client`.
