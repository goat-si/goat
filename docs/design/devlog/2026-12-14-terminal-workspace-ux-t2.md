# Terminal workspace UX (lane T2)

## Goal
A first-class **Terminals** workspace on the 44px rail, separate from Threads: no chat timeline, composer or bottom
drawer, just a native-feeling terminal multiplexer (cmux / Herdr / Doriterm parity) in GOAT 2's Recessed Precision
design. Its sidebar lists terminals status first and by machine, opens shells on this machine or any machine the host
reaches, and its main well is a tabbed split-pane stage of GOAT's own embedded terminals. Threads, `ThreadTerminalDrawer`,
Cmd+J, the TERMINALS dock, Spaces and the #6034 standalone New Terminal stay exactly as they were, and the entry JS
stays within budget.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` `deb3338fc8` (2026-12-14, #6034).
- Observed (code reading at baseline):
  - Host terminals are thread-scoped: `terminal_open`/`terminal_list` need a thread (`apps/web/src/mux/muxSeam.tsx`
    header comment; `crates/goat2-host-terminal/src/terminal/service/io.rs` `list(thread_id)`). There is no cross-thread
    terminal list, and `crates/**` belongs to lane T3, so this lane keeps the flat host model.
  - `@goat2/client` already has a pure split tree (`packages/goat2-client/src/muxLayout.ts`: `splitPane`, `closePane`,
    `toggleMaximizePane`, `parseMuxLayout`), and `apps/web/src/mux/TerminalPaneChrome.tsx` already renders the six
    lifecycle states (spawning, reconnecting + Retry now, exited_ok + Restart ↵, exited_error + code, host_offline, ↓ New
    output). Both are reused, not copied.
  - The terminal host atom is installed by `V1ThreadTerminal` (Threads' drawer) and by the popout; a mode without a
    drawer has to install it itself, or every pane stays at "Starting terminal…" (seen in the first e2e run).
  - `--signal-needs` / `--signal-danger` are not defined in `apps/web/src/app.css`; the defined tokens are
    `--goat2-accent-blue` / `--goat2-danger`, so the workspace uses `var(--signal-needs, var(--goat2-accent-blue))`.
  - Global `[data-active="false"]` and `[data-selected="true"]` rules in `app.css` are `!important`; the tab strip uses
    `data-terminals-active` so its hover tint is not erased, and sidebar rows use the shared `[data-selected]` keycap.
- Reported (lane T3 sync, 2026-12-14): `terminal_status.programState?: { state, blockedKind?, title?, message?, progress?,
  revision? }`, `terminal_resized.leads?: boolean`, exposed later as `terminalProtocolAtom(threadId, terminalId)` in
  `apps/web/src/state/terminal.ts`.

## Decisions
- **Workspace owns no PTY model of its own.** A new shell opens inside the newest non-archived, non-bot, non-side-chat
  thread whose `effectiveThreadCwd` is the chosen folder (`apps/web/src/terminals/terminalLocations.ts`), through the same
  `launchMuxTerminalDetailed` the Threads multiplexer uses, with the same reach rule (`decideRemoteSpawn`): an offline
  machine refuses, an unreachable one says so, nothing falls back to this machine. The PTY stays visible in that
  thread's drawer and the Threads TERMINALS dock.
- **Layout** (`terminalsWorkspace.ts`): tabs of `MuxLayoutState` trees whose panes are `terminal` (pinned binding with
  `threadKey`) or `launcher`; at most 6 panes per tab and 12 tabs; persisted in localStorage
  (`goat2:terminals-workspace:v1`); a pane whose terminal the host no longer lists is pruned (a remote one only once its
  machine is known online); owner threads with no terminals stop being watched.
- **Pruning without an effect hook**: the pruned layout is derived during render and written back in a microtask
  (idempotent), because `react-effect-hooks-justified` and `manual-memo-hooks` ratchets only go down. The terminal host
  install and the window keydown capture listener run from one stable ref callback (`useStableCallback`) on the
  workspace root, so they live exactly as long as the workspace.
- **Status** (`terminalsStatus.ts`): needs_you (Needs-you event or OSC 7501 `blocked`) > error (failed exit or OSC 7501
  `error`) > working (OSC 7501 `working` or a running command) > idle > exited > offline. Pills: All, Needs you (also
  shows failures), Working, Idle; only the Needs-you pill shows a count, in `--signal-needs`, so the four pills fit one
  line at 236px.
- **Colour**: the brief asked for a danger dot on a failed program; DESIGN.md keeps failed thread states neutral. The
  danger dot is used only for a terminal whose program failed (a live signal that wants repair); everything else is
  neutral ink. Owner may veto in review.
- **Fit pill**: shows when lane T3 reports `leads: false` for a live terminal. The click narrows the pane body for two
  frames so the surface re-measures and sends its own grid (it never computes a grid of its own). The reader feature-
  detects `terminalProtocolAtom`, so the branch built before T3 landed and lit up when #6037 merged (see below); the
  pure rule (`fitPill.ts`) also accepts a shared/local grid pair for a later signal.
- **Rail**: `terminals` is appended last to `GOAT2_RAIL_DESTINATIONS`, shown by default, hideable from More; every
  existing destination keeps its order and its Cmd+Option+N slot.
- **i18n**: `terminals.*` is a lazy English catalog group (`apps/web/src/i18n/groups/terminals.ts`, excluded from
  `coreCatalog.ts`); only `nav.terminals` is core. All 9 locales translated.
- **Out of scope by ownership**: `apps/web/src/terminal/ghostty/**` (T1), `apps/web/src/state/terminal.ts` (T3, imported
  read-only), `ThreadTerminalDrawer.tsx`, `apps/mobile/**`, `crates/**`. Outside the brief's list, two one-line wiring
  edits were needed for typecheck: `apps/web/src/settings/SettingsRouteContent.tsx` (return label for the new mode) and
  `apps/web/src/surfaces.types.ts` / `railPrefsEntry.types.ts` (the destination id union).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/terminal-workspace-ux-t2` | Lane T2 | Terminals workspace | `6de2b4c9ca` first commit; `e356266f2c` C-Gate round 1 fixes; `a103c25eca` merge of `origin/goat2` `75f3f89691` (#6037, lane T3); head named in the PR (2026-12-14) |

## C-Gate (local, Codex `gpt-6.3-astra` high, 2 rounds)
- Round 1 on `6de2b4c9ca`: FAIL, four P1. (1) Restart ended a non-exited PTY without asking: now it confirms first and a
  new shell whose pane closed meanwhile gets its own tab. (2) Terminal panes lacked the multiplexer marker, so the v1
  panel's split/new/close chords also fired: panes now carry `data-mux-pane-kind="terminal"`. (3) A folder spawn at 12
  full tabs launched a PTY and then dropped its owner: `canOpenTerminal` is checked before the spawn and a capped open
  keeps the owner watched. (4) Locations and the no-folder retry ignored the drawer's writable-folder rules: both use
  `effectiveWritableThreadCwd` now (preparing, failed and legacy worktrees open nothing).
- Round 2 on `e356266f2c`: PASS, no P0/P1.

## Lane T3 landed during the lane (2026-12-14)
- `origin/goat2` `75f3f89691` (#6037) added `terminalProtocolAtom(threadId, terminalId)` holding
  `HostClient.terminalSnapshot(subId)` = `{ programState?, leads? }` (`leads` describes the host's shared core attach).
  Merged into the branch (no conflicts); `terminalProtocol.test.ts` now proves the reader picks up the real export, so
  the OSC 7501 row labels and the Fit pill are live.

## Entry budget after the merge
- With #6037 in, `check-entry-bundle.mjs` failed "threads with a terminal drawer": 2,960,366 B gzip over its 2,960,000 B
  ceiling (base `75f3f89691` alone: 2,958,020 B, so 1,980 B headroom). Ceilings may never go above 2,960,000 B (header of
  `apps/web/scripts/check-entry-bundle.mjs`), so the lane cut bytes instead of raising it.
- Measured (observed, one build each): the entry additions cost +726 B gzip (rail item +494, Workspace branch +269); the
  Terminals chunk sharing `TerminalPaneChrome` and `@goat2/client` `muxLayout` with ThreadMode splits them into two shared
  chunks, +1,620 B gzip on the threads states.
- Cuts: the route is a `deferredSurface` (`TerminalsRoute` in `app/workspaceRoutes.tsx`, sharing ThreadMode's pending
  frame) instead of `lazy` + `Suspense` in Workspace; the rail mark and item are plain functions outside the compiled
  hook (no React Compiler memo slots); the workspace keeps its own five chords (`terminals/terminalsKeys.ts`, the same
  keys as `mux/muxShortcuts.ts`, pinned by a test), zoom slot, host reach and row state instead of importing the mux
  helpers. Result: 2,959,989 B gzip (11 B under). Copying `TerminalPaneChrome` or the layout tree would free ~1.5 KB but
  duplicate the lifecycle UI and layout rules, so the lane did not.
- The margin is thin for every lane, not only this one: base `goat2` sits 1,980 B under this ceiling.

## Verification Proofs
Final head (named in the PR), after the merge and the budget cuts:
- `pnpm --filter @goat2/web exec vitest run --project unit src/terminals/ src/test/entryIsolation.test.ts src/i18n/ src/mux/
  src/threads/thread-mode/useThreadMux.test.tsx src/app/ src/sidebar/ src/ui-state/ src/narrowEntries.test.ts
  src/deferredSurface.test.tsx src/deferredSurfaceReloadGuards.test.ts` -> 101 files, 644 tests passed (35 in
  `src/terminals/`: layout split/close/zoom/focus/prune/round trip and tab cap, status and grouping, locations including
  unready worktrees, Fit pill rule, T3 protocol reader on the landed module, chords equal to the mux keys, rail order and
  entry isolation).
- `pnpm --filter @goat2/web exec playwright test e2e/terminals-workspace.spec.ts e2e/mux-spaces.spec.ts --workers=2` ->
  18 passed (Terminals: light + dark flow, picker + pills, 768px narrow; mux-spaces unchanged and green).
- `e2e/lazy-routes-smoke.spec.ts` fails at Settings > About on this head and on base `origin/goat2` `75f3f89691` alike
  (observed both): pre-existing, not this change.
- Light and dark screenshots of the populated workspace, the empty well, the New terminal picker and the 768px window
  were inspected against DESIGN.md: 236px sidebar, 14px left-arc well, keycap only on New terminal / selected row /
  active tab, 28px pane headers, strict two-line rows, monochrome controls, no chat chrome.
- `node apps/web/scripts/check-entry-bundle.mjs` -> passed: entry 4,825,581 B raw / 1,421,499 B gzip (budget 4,877,000 /
  1,428,000); threads with a terminal drawer 2,959,989 B gzip (ceiling 2,960,000); lazy English keys in the entry 0.
- `pnpm -r typecheck` -> all packages done, 0 errors (on `6de2b4c9ca`; `apps/web` typecheck re-run green on the head).
- `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm lint:oxlint` (touched files) and
  `node scripts/check-discipline.ts <merge-base> HEAD` -> 0 findings each on the head.
- NOT RUN: the Fit pill and OSC 7501 labels against a live host with a second client leading the size (the demo host
  reports no `leads`/`programState`; covered by unit tests of `fitPill.ts` and `terminalProtocol.ts`).
- NOT RUN: a remote Pen 2 machine terminal from the packaged app (the demo host has local threads only; the reach rule is
  the Threads multiplexer's, unchanged).
- NOT RUN: `apps/mobile` (untouched), Rust (untouched).

## Open Gaps
- Check one live `leads: false` case end to end (a second client sizing the same PTY) on a host with #6037.
- A terminal row drag into a pane split (Threads' mux supports drag) is not in this workspace yet; open/split/close are
  keyboard and click only.
- Folders come from thread cards; a machine with no threads offers no folder (the launcher says so). A host-side
  "open a shell in any folder" would need a thread-free terminal on the host (lane T3 scope).
- The "threads with a terminal drawer" first-frame ceiling has 11 B of room; the next lane that shares a ThreadMode module
  with a lazy chunk will need a cut first (or an owner decision on the ceiling rule).
