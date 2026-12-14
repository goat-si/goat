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
  frames so the surface re-measures and sends its own grid (it never computes a grid of its own). Until T3 lands the
  atom does not exist and the pill never shows; the pure rule (`fitPill.ts`) also accepts a shared/local grid pair for a
  later signal.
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
| `feat/terminal-workspace-ux-t2` | Lane T2 | Terminals workspace | `6de2b4c9ca` (2026-12-14, first commit) |

## Verification Proofs
On `6de2b4c9ca` unless noted (later fix commits re-ran the affected checks; see the PR):
- `pnpm --filter @goat2/web exec vitest run --project unit src/terminals/ src/test/entryIsolation.test.ts src/i18n/ src/mux/
  src/threads/thread-mode/useThreadMux.test.tsx src/app/ src/sidebar/ src/ui-state/ src/narrowEntries.test.ts` -> 99 files,
  634 tests passed (29 of them in `src/terminals/`: layout split/close/zoom/focus/prune/round trip, status and grouping,
  locations, Fit pill rule, T3 protocol reader, rail order and entry isolation).
- `pnpm --filter @goat2/web exec playwright test e2e/terminals-workspace.spec.ts e2e/mux-spaces.spec.ts --workers=2` ->
  18 passed (Terminals: light + dark flow, picker + pills, 768px narrow; mux-spaces unchanged and green).
- Light and dark screenshots of the populated workspace, the empty well, the New terminal picker and the 768px window
  were inspected against DESIGN.md: 236px sidebar, 14px left-arc well, keycap only on New terminal / selected row /
  active tab, 28px pane headers, strict two-line rows, monochrome controls, no chat chrome.
- `node apps/web/scripts/check-entry-bundle.mjs` -> passed: entry 4,826,251 B raw / 1,421,575 B gzip (budget 4,877,000 /
  1,428,000), lazy English keys in the entry 0, every first-frame state under its ceiling.
- `pnpm -r typecheck` -> all packages done, 0 errors.
- `pnpm check:ratchets` -> exit 0 (after moving the host install and key listener off effect hooks and the Workspace
  branch under 1000 lines).
- `pnpm check:i18n` -> 9 languages, 0 missing keys, 0 hard-coded UI text.
- `pnpm lint:oxlint` on the touched files -> 0 findings. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- NOT RUN: the Fit pill and OSC 7501 labels against a live host (they need lane T3's protocol atom; covered by unit tests
  of `fitPill.ts` and `terminalProtocol.ts`).
- NOT RUN: a remote Pen 2 machine terminal from the packaged app (the demo host has local threads only; the reach rule is
  the Threads multiplexer's, unchanged).
- NOT RUN: `apps/mobile` (untouched), Rust (untouched).

## Open Gaps
- When lane T3 lands `terminalProtocolAtom`, check one live `leads: false` case end to end (two windows on one PTY).
- A terminal row drag into a pane split (Threads' mux supports drag) is not in this workspace yet; open/split/close are
  keyboard and click only.
- Folders come from thread cards; a machine with no threads offers no folder (the launcher says so). A host-side
  "open a shell in any folder" would need a thread-free terminal on the host (lane T3 scope).
