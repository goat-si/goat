# Web: Split in a terminal pane beside a chat

Branch base: `origin/goat2` `e7168acd8a`. Branch: `fix/terminal-pane-split`. Scope: `apps/web`. No Rust, no protocol change.

## Goal

Split in a terminal pane's own toolbar opens a visible pane beside it. No click leaves a shell running that no view shows.

## Baseline

Observed on the demo host at `e7168acd8a`: five Split clicks gave six host terminals and one visible terminal pane.

- `apps/web/src/mux/muxSeam.tsx:280` gives the pane's terminal view the made-up tab id `terminal:mux:<terminalId>`.
- `PersistentThreadTerminalPanel` (`apps/web/src/components/PersistentThreadTerminals.tsx:279-289`) started the shell and
  called `splitTerminal` of the right panel store with that id. The store has no such tab, so it kept the new terminal
  nowhere and only opened the empty right panel.
- New terminal in the same toolbar opens a right-panel tab of the terminal's chat. The panel shows the open chat only, so
  the tab was off screen while another chat of the Space was open.
- The pane layout's own split (`apps/web/src/mux/useMuxTerminals.tsx`) checked for room after the host had started the
  shell, and dropped a shell without a word when its view was gone by then.

## Decisions

1. The toolbar calls the layout's existing split (`splitPaneAt`), as the pane header and the shortcut do.
2. A split first counts the panes and the splits still opening. Without room it starts nothing and says why.
3. A shell whose pane cannot be shown is ended. If the host cannot end it, its chat's drawer holds it.
4. New terminal stays a right-panel tab while the terminal's chat is open. Otherwise it opens a pane to the right.
5. At eight Spaces a split of a standalone terminal starts nothing and says so. It no longer offers "Dissolve oldest
   Space and split", because that offer needs a shell that already runs.
6. The room rule stays the layout's pane count (six at most, by stage size), so panes can get narrow as before.

## Verification

- `terminalPaneSplit.browser.test.tsx` and `useThreadMux.test.tsx` on the old source: 10 failed, 17 passed. With the fix: 27 passed.
- Terminal, pane, right-panel and thread-mode suites: unit and compiled 679 passed, browser 93 passed.
- Playwright on a bundled demo build: all `mux-spaces` and `pane-chrome` tests pass.

## Open

- 12 tests of `e2e/terminal-drawer.spec.ts` and `e2e/terminal-panel.spec.ts` fail with and without this change. The one
  read in detail expects Cmd+J to open the drawer, and it opens a pane.
- NOT RUN: Rust, a real host, macOS, Windows, CI.
