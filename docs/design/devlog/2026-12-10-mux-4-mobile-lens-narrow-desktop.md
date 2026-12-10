# Multiplexer slice 4: mobile terminal lens, special key bar, foldable split, narrow desktop strip (Part 7, MUX-4)

## Goal
Close MUX-1..4: on phones (<= 768pt) a thread shows its chat or one of its terminals through a one-tap [chat | terminal]
segment that never unmounts a view or closes a PTY; a Special Key Bar with sticky Ctrl / Alt; foldables (>= 769pt) put
an open terminal beside the chat, snapped to the hinge; the phone Threads tab gets All | Priority | Terminals and the "+"
button a unified [Chat | Terminal] sheet; narrow desktop windows (< 880px) overlay the sidebar and show a Space one pane
at a time behind a 36px Pane Switcher Strip without touching the split tree. Scope: @goat2/client pure helpers,
apps/mobile/src, apps/web/src (no crates, bot or settings).

## Baseline & Audit Evidence
- Baseline origin/goat2 `2c96f7af3b` (MUX-3 #5074 and MUX-2 #5059 landed). No Part 7 spec under docs/; the lane brief
  is the requirement.
- The mobile terminal was its own pushed route (apps/mobile/src/features/terminal/ThreadTerminalRouteScreen.tsx), so
  going back to the chat unmounted the terminal view. Its exit navigation (useTerminalExitNavigation.ts) leaves an exited
  terminal for another one or for the chat.
- Mobile cannot create a thread without a first message (the outbox creates threads from messages), and host terminals
  are thread-scoped (MUX-2 devlog), so a terminal from the "+" sheet joins an existing chat on the chosen machine.
- The host does not expand "~" in a terminal folder; MUX-3's homeFromPath reads the home folder off a known path.
- The web primary sidebar already had a non-destructive overlay mode below 768px (apps/web/src/ui-state/useNarrowViewport.ts).
- lidge has no Android emulator, system image or goat-dev AVD and no iOS Simulator (Linux).

## Decisions
- Pure logic in packages/goat2-client: terminalStickyModifier (off / one-shot / locked, 300ms double tap, Esc and ^C
  reset, the standard CSI modifier parameter 1 + Alt 2 + Ctrl 4, so Ctrl+Alt is 7; Ctrl+V pastes the device clipboard only on hosts
  that paste with Ctrl+V), terminalKeyBar (8 fixed keys, extras Alt / Paste / Clear / Attach output, 52pt iOS / 56dp
  Android, 44pt targets, 24pt edge guard, 120ms resize debounce), mobileTerminalLens (0 terminals: spawn, or a
  read-only notice without operate scope; 1: show, exited offers Restart; 2+: last active plus the picker; chat never
  closes), foldableLayout (769pt, hinge snap when both sides keep their minimum, stable pane keys, live / throttled /
  paused tiers, 0ms transitions under reduced motion), narrowDesktopMux (880px, 36px strip, pane extents from weights;
  returns a view, never a layout), mobileTerminalSheet (online machines first, offline disabled, six recent folders
  plus home, custom folder check, home expansion).
- Mobile lens: ThreadTerminalLensHost wraps the thread body; the chat and every visited terminal (cap 4) stay mounted
  under the same keys in the lens and the 2-pane layout, hidden with display: none. A hidden terminal ignores layout
  sizes, so the PTY is never resized to a zero-size view. ThreadTerminal gained a lens mode (no route header, Special
  Key Bar always shown with operate scope, sticky input, debounced resize, Restart over an ended shell, edge guard,
  PTY output not announced as it streams). The route stays for iPad and deep links. Per-thread lens state lives in
  threadLensStore, cleared when the thread screen goes; only terminals the host stopped listing are reconciled, so a
  terminal this phone just opened is kept.
- The header's terminal entry and the git controls' terminal rows open the lens on phones and foldables.
- Threads tab: chips in the phone header; Priority cuts the flat list to the Priority header and its rows; Terminals
  lists every terminal on the connected machines (terminal metadata per machine) and opens its thread on the terminal
  side.
- "+" sheet: Chat runs the existing new chat; Terminal opens a terminal in the chosen folder inside the machine's most
  recent chat in that folder, else its most recent chat, and says why when it cannot (offline, no operate scope, no
  chat on the machine, home unknown).
- Web: the primary sidebar's overlay query is now (max-width: 879px). MuxStage passes a solo pane (zoomed pane, else
  the strip's) down the tree instead of reading maximizedPaneId, so zoom and strip share the display: none + inert
  path; a strip tab focuses its pane (focus is the only state it writes).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_mux-4-mobile-lens-narrow-desktop | MUX-4 lane | @goat2/client, apps/mobile lens + Threads tab + sheet, apps/web narrow desktop | see PR (2026-12-10) |

## Verification
- RED first: the six @goat2/client suites failed before their modules existed (51 tests then passed); the web strip
  suite failed 2/5 against the MuxStage without the change.
- Mutation: making the lens host unmount hidden terminals fails the no-unmount host test.
- @goat2/client: 105 files, 908 tests. Mobile lens / terminal / workspace / home suites pass; web src/mux 70 tests.
- Playwright apps/web/e2e/mux-spaces.spec.ts: 6 passed, including the 820px -> 1200px narrow desktop test (strip height
  36px, one visible pane of 3, Ctrl+B overlay, Space roots in localStorage identical before and after).
- Independent review (Codex gpt-6.1-terra xhigh), 2 rounds. R1 four P1: the session driver closed an exited lens shell
  (new keepEnded option in packages/v1/client-runtime terminal.ts), lens views keyed only by terminal id (now thread +
  terminal), the host-list baseline carried across threads (terminalsRemovedSince), and the + sheet guessing a home
  path (now the shell runs cd ~/x in the chat's folder). R2 one P1: a keepEnded view reopened an already-exited shell
  (now only Restart reopens it). All fixed with tests observed failing first where testable.
- Full suites: web unit + unit-compiled 1011 files pass; mobile 896/897 files pass, the one failure
  (MobileBotLiveStatusFooter.test.tsx, "Unexpected token 'typeof'") fails the same way on origin/goat2.
- Gates: pnpm -r typecheck, pnpm check:ratchets (effects 141/141, memo 37/37, render-phase 35/35, v1-seam 201/201, bailouts 0,
  inward 0, client impurity 0), pnpm check:i18n (0 problems), mobile catalogs test, v1-lift.py --check (0 problems),
  check-discipline.ts (0 findings), tsc for mobile and web.

NOT RUN: iOS Simulator / Android emulator boot and screenshot (lidge is Linux with no emulator, system image or AVD;
installing them is an owner toolchain change), mobile-paired-e2e, full CI (scripts/ci-full.sh), a real foldable hinge.

## Open
- Message-less thread creation on mobile would let the "+" sheet open a terminal in a folder no chat uses yet.
- The lens mode has no font size control (the route header had one); pinch or a key bar extra could add it.
