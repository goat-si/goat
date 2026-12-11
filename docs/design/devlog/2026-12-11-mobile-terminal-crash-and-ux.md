# 2026-12-11 Mobile terminal crash and multi-machine launcher

Owner P0 from TestFlight `1.0.0 (29948849)`: opening or creating a terminal on the phone ended in
"This screen couldn't be displayed — TypeError: undefined is not a function", and the Threads tab's Terminals
view offered no way to start a terminal, which mattered most to people with many machines.

Base: `origin/goat2` at `4198e75c17f`. Build number `29948849` is minutes since the epoch (scripts/mobile-testflight.ts):
2026-12-11 04:29 KST, so that build carried #5112 (04:09) and predates #5138, #5157 and #5158.

## Root cause

`apps/mobile/src/features/workspace/NewChatOrTerminalSheet.tsx` (from #5112) sorted the machine's chats with
`Array.prototype.toSorted`. Hermes has no ES2023 change-array-by-copy methods, so rendering the "+" sheet threw
`TypeError: undefined is not a function` and the workspace root's error boundary replaced the screen. Node and the test
runner have `toSorted`, so every unit test passed. `packages/v1/client-runtime/src/threadPullRequests.ts` already
carried a comment about the same Hermes gap. The suspects named in the brief were checked and cleared: the crash is in
the #5112 sheet itself, before #5158's `deferredScreen` landed, and `ThreadTerminalRouteScreen` renders on Hermes.

Reproduced on `GOAT Dev iPhone` (Debug, Hermes, Metro on HEAD `4198e75c17f`, paired to an isolated
`mobile-paired-e2e` host): Threads → Terminals → "+" showed LogBox "Render Error: undefined is not a function" at
`NewChatOrTerminalSheet.tsx (66:14) .toSorted(...)`, then the same "This screen couldn't be displayed" boundary as the
owner's screenshot.

## Fix and redesign

- The launcher sorts a filtered copy with `.sort`. `apps/mobile/src/hermesBuiltins.test.ts` scans every source root Metro
  bundles into the app (apps/mobile src and modules, @goat2/client, client-runtime, contracts, shared, bot-face) and fails
  on `toSorted`, `toReversed` or `toSpliced`. Red on base (it listed `NewChatOrTerminalSheet.tsx:66`), green after.
- `features/terminal/NewTerminalSheet.tsx`: the terminal launcher. Machines come from `useFleetMachines` (paired hosts and
  machines linked through them). Search appears from five machines on, up to three recent machines are pinned (last
  picked first, then newest chat activity), rows show online or offline with the status dot, and offline or
  inaccessible rows are disabled with their reason. A linked machine opens through its existing chat (the host routes
  `terminal_*` for `goat2-remote:` threads); without a chat its row says to start one there first, because the phone
  cannot create a chat on a linked machine. Folder chips are that machine's own recent folders plus `~`, with a typed
  path (home paths keep spaces and run one quoted `cd`, #5138). Open terminal sits in a bottom bar with the chosen
  machine and folder, shows progress, and keeps the sheet open with the error on failure. The last machine and folder
  are remembered for the app session (`terminalLauncherMemory.ts`).
- Pure list logic in `packages/goat2-client/src/mobileTerminalSheet.ts` (`terminalLauncherMachines`,
  `defaultLauncherMachineId`).
- Threads → Terminals: the empty card has an "Open new terminal" button, and the dock pill reads "+ New terminal" and
  opens the launcher. The "+" sheet's New terminal turns that same sheet into the launcher.
- `components/ui/ModalSheet.tsx`: both sheets present through React Native's Modal (form sheet on iOS, as the machine
  switcher does). With the native-stack `Sheet` from the workspace root, the simulator showed the "+" sheet's first row
  under its header, and a second sheet could not present while the first was dismissing.
- No OS icon per machine: the GOAT 2 session's server config carries a stand-in `platform.os` ("linux",
  `client-runtime/src/goat2/session.ts`) and fleet machines carry no OS, so rows show a laptop for a paired machine and a
  server for a linked one rather than guess.
- 8 new strings in all 9 mobile catalogs; "Open new terminal" reuses an existing key.

## Verification

- RED first: `hermesBuiltins.test.ts` and the Hermes render test (deletes `Array.prototype.toSorted`, renders, opens a
  terminal) failed on base with the TypeError and pass now.
- Review: gpt-6.1-terra (high), round 1 PASS with 0 P0/P1. Its three P2s are fixed in this branch: the folder choice
  now belongs to the machine it was picked on (an offline machine's typed path does not carry over to the default),
  a backing chat that finishes after the launcher closed no longer navigates, and the Hermes guard scans whole files
  with comments blanked, so split calls and `x["toSorted"](` are caught. Each fix has a test that fails without it.
- Release simulator run found one more bug, now fixed red-first: the seeded GOAT Bot chat reports its folder as `~`,
  so the `~` chip joined that chat and the host refused `cwd: "~"` ("Terminal folder does not exist: ~"). The
  launcher now only joins chats whose folder is absolute (`isAbsoluteFolder` in @goat2/client); home opens in the
  newest such chat and runs one `cd ~`.
- Simulator, after the fix: Terminals empty card with the button, dock "+ New terminal", "+" sheet with both rows, the
  launcher in place, Open terminal → live zsh prompt in the seeded project folder, no error boundary.

## Status

- Done: crash fix, launcher, entry points, i18n, tests, simulator run.
- NOT RUN: a live fleet of 10+ machines (the isolated host has one machine; search, recent pins and offline rows are
  covered by `NewTerminalSheet.test.tsx` with 12 machines). Opening a linked machine's terminal on a real mesh.
  Release-configuration Hermes build of this head.

