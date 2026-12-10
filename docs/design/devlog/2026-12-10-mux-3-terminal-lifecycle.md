# Multiplexer slice 3: terminal creation, PTY lifecycle, Needs-you and chat x terminal workflows (Part 7, MUX-3)

## Goal
GOAT View Multiplexer §3 and §4 on the web: Cmd+J's seven cases, splits that open in the shell's verified folder, the
folder fallback chain, remote machines that wait or refuse (never a local fallback), six terminal UX states with sticky
titles and a 10-minute idle fold, Needs-you behind six anti-spam gates, strict focus isolation, a smart scroll lock, and
terminal text to chat / chat code blocks to terminal. Scope: apps/web mux and terminal files, @goat2/client pure
helpers, the fake host's terminal test hooks. No host, contract or mobile change.

## Baseline & Audit Evidence
- Baseline origin/goat2 `355f33b511` (MUX-2 #5059 landed). No Part 7 spec file under docs/; the lane brief is the
  requirement.
- The host reports no foreground process, no working folder and no title beyond the terminal summary
  (apps/web/src/v1/seam/state/terminal.ts asV1Summary); `terminal_exited` carries `exitCode` and `signal`
  (packages/contracts-rs HostFrame), which the seam dropped. Everything else is read off the output stream.
- `start_thread` takes no first message (`text` optional) and `terminal_open` without `cwd` opens in the thread's own
  folder (crates/goat2-host-ports/src/terminal/ws.rs open), so Cmd+J on a New chat can start the chat for real.
- A missing folder is refused as `invalid_request` "Terminal folder does not exist" (goat2-host-terminal
  service/open.rs check_cwd); the client has no home folder from the host, so home is read off a known path.
- v1 closes a terminal when its session exits (ThreadTerminalDrawer.tsx onSessionExited -> onCloseTerminal).

## Decisions
- Pure logic in packages/goat2-client: terminalOsc (streaming OSC 7 / 0 / 2 / 133 / 633 / 9 / 777 / 99 scanner, 9;4
  reported apart, ANSI strip), terminalCwd (OSC 7 host guard: the first report's host is the terminal's own; another
  host, a loopback report included, never moves liveCwd; fallback chain; decideRemoteSpawn), terminalLifecycle (six
  states, title priority, idle fold), terminalToggle (seven Cmd+J cases), terminalNeedsYou (six gates),
  terminalChatBridge (8 KiB / 200 lines head+tail cap, cross-machine header without paths, bracketed paste,
  terminalPasteData honouring DEC 2004).
- The seam keeps one runtime store per terminal (seam/goat2/terminal/terminalRuntime.ts) fed from the existing frame
  handler; a new attach is a replay: it rebuilds cwd and title and never escalates. Surfaces register in
  terminalSurfaces.ts from the lifted drawer for focus, scroll and paste; the ghostty surface gained input blocking
  (hollow cursor, keys and queued input dropped at dispatch), sendEncodedInput and onOutput.
- Cmd+J: the multiplexer answers first through a module slot in V1ThreadTerminal; a narrow window keeps the drawer
  toggle. Space focus moves only on the person's key; PTY output never focuses anything.
- Title: manual (localStorage `goat:terminal-titles:v1`) > foreground program (the host names none yet, so empty) >
  OSC title (the host's own title stands in after a reload) > shell + basename(liveCwd).
- Idle: a terminal's clock starts when this window first sees it; exited_ok folds, exited_error stays until closed.
  A Space pane never closes an exited terminal by itself (the v1 auto-close is skipped there).
- Code block "Run in terminal": beside a shown terminal it pastes (bracketed, no CR) and fails closed when the
  terminal refuses or a multi-line block meets a program without bracketed paste; with no terminal shown, GOAT 1's
  run in a new drawer terminal stays (a button named Run).
- Lifted files touched: ThreadTerminalDrawer.tsx, ghostty surface.ts and surface.test.ts (hashes in
  scripts/v1-lift.d/terminal.txt, inventory regenerated).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_mux-3-terminal-lifecycle-cross-pane | MUX-3 lane | apps/web mux + terminal, @goat2/client terminal helpers | see PR (2026-12-10) |

## Verification
- RED first: the six @goat2/client suites failed before their modules existed, then 48 passed; review-round rules
  (localhost guard, terminalPasteData, queued dispatch in surface.test.ts) were observed failing before their fixes.
- @goat2/client: 99 files, all passing. Web unit (targeted): mux, seam terminal, seam state, surface. Full web unit
  project: 957/958 files pass; the one failure (notificationSettings.test.tsx dock badge) fails the same way on
  origin/goat2 without this branch.
- Playwright apps/web/e2e/mux-spaces.spec.ts: 5 passed (2 MUX-2, 1 MUX-2 quick terminal, 2 MUX-3).
- Live: GOAT browser tab on a local Vite fake host, Ctrl+J opened [chat | terminal] with the terminal focused, a
  second Ctrl+J returned focus to the chat with one PTY.
- Gates: pnpm -r typecheck, pnpm check:ratchets (effects 141/141, memo 37/37, bailouts 0), pnpm check:i18n (0
  problems), v1-lift.py --check, check-discipline.ts (0 findings).
- Independent review (Codex gpt-6.1-terra xhigh), 2 rounds: R1 four P1 (code block run fallback, unchecked bracketed
  mode, async close/restart on a changed pane, drawer shortcut writes while paused) and R2 two P1 (queued input after a
  reconnect, bracketed mode changing before a queued paste dispatches): all fixed with tests.

NOT RUN: full CI (`scripts/ci-full.sh`), a live host with a real shell (OSC 133 and OSC 7 from zsh/bash), remote
machines going offline mid-session, Electron dev app.

## Open
- The host could report the foreground process, exit codes on reattach and the shell's cwd; the title step and the
  idle fold would then work across reloads without the output stream.
- Drawer terminals outside Spaces do not show the reconnecting bar (the lifted drawer keeps its own status text).
