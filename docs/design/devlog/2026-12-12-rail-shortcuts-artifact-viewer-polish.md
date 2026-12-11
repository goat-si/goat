# Rail shortcuts move off Cmd+1..9; artifact viewer polish

## Goal
Owner directive (2026-12-12): keep the far-left rail's layout and move only its shortcuts. Cmd+1..9 (Ctrl+1..9 off
macOS) always jumps the inner sidebar: Spaces, then Pinned and Priority rows in Threads, the bot list in Bots, the list
of any other mode. The rail gets its own conflict-free chord. Second directive: the artifact viewer looks unfinished;
give it a calm, crafted surface with per-format rendering, version stepping and side-by-side compare, with phone parity.

## Baseline & Audit Evidence
Baseline `ed016bc5e4` (`goat2`, 2026-12-12).

- Inferred from code: `jump_slot` read only `[data-goat2-thread-list]` rows, so the Spaces rows above Pinned
  (`apps/web/src/mux/SpacesSection.tsx`) never got a slot, and outside Threads mode, or past the last thread, it fell
  back to rail slots (main bot, rail bots, Threads, Inbox) in `apps/web/src/ui-state/v1ShortcutsDispatch.ts` at the base.
- Observed: `resolveKeybindingCommand` in `apps/web/src/surfaces.ts` rebuilt the event without `getModifierState`, so
  the AltGr guard in `packages/shared/src/keybindings.ts` `matchesKeybindingShortcut` never ran for daily shortcuts
  (a German AltGr+7 "{" would match a Ctrl+Alt+7 binding). The new test failed on it before the fix.
- Chord audit: `DEFAULT_KEYBINDINGS` binds no `mod+alt+<digit>`; the multiplexer (`apps/web/src/mux/muxShortcuts.ts`)
  uses only letters, Enter and =; the desktop menu (`apps/desktop/src/window/DesktopApplicationMenu.ts`) has
  CmdOrCtrl+0 and zoom keys only. macOS reserves Cmd+Shift+3/4/5 (screenshots) and Ctrl+1..9 (Mission Control
  desktops when enabled). `mod+shift+1..4` stays the Usage page's period keys (when `usagePageOpen`).
- Observed (before captures, scene `?fake=artifacts-gallery`): Code showed a "text" label with no highlight or line
  numbers; the Diff gutter wrapped two-digit line numbers onto two lines; a dark-stroked SVG vanished on the dark well;
  the chart sat in a box inside a card; the version picker was a bare select.

## Decisions
- Rail chord: `rail.jump.1..9` on `mod+alt+1..9` (Option+Cmd on macOS, Ctrl+Alt on Windows/Linux). Workspace numbers
  the rail top to bottom (main bot, rail bots, Threads, shown destinations; More and the account menu have none) with
  `data-rail-slot`; the dispatcher clicks the slot, so the tooltip chord and the jump always agree on a customized rail.
- Cmd+1..9 never falls back to the rail. Past the last inner item it does nothing and leaves the event alone.
- Other modes join through one selector list in `apps/web/src/ui-state/sidebarJump.ts` (Artifacts, Inbox, Routines,
  Pulls, Usage, Settings rows); a new list opts in with `data-sidebar-jump`.
- Artifact Code fences a mermaid source as `mermaid-source` so Code shows source, never a second diagram.
- A success toast for Save to workspace was tried and dropped: it covered the header's More menu for its lifetime
  (`e2e/artifacts-lifecycle.spec.ts` "confirms workspace overwrite" failed on it). The in-viewer notice names the path.
- Review round 1 (Codex gpt-6.1-terra, high): P1, side-by-side Compare opened two HTML frames of one artifact while
  the host keeps one live render per artifact and connection (`crates/goat2-host-assets/src/artifact_render/mod.rs`
  generation), so one pane lost its storage bridge. Fixed in `76182a3948`: HTML compares line by line only. P2,
  Ctrl+Alt+digit inside a terminal: the rail defaults now carry `!terminalFocus` like the other mod+alt defaults.
  Round 2: no P0/P1.
- Mobile polish was delegated to a Codex child (gpt-6.1-terra, xhigh) limited to `apps/mobile/src/features/artifacts/`;
  its diff and checks were rerun here (catalog entries for two new strings were missing and were added).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| GOAT worktree branch of this thread | this lane | Part 1 shortcuts | `30790cf17d` (2026-12-12) |
| same | this lane | Part 2 artifact viewer + mobile | `c37caaab98` (2026-12-12) |
| same | this lane | Review round 1 fixes | `76182a3948` (2026-12-12) |

## Verification Proofs
- RED first: `apps/web/src/ui-state/sidebarJumpShortcuts.test.ts` 7 of 11 failed on the base code, 11 pass after;
  `apps/web/src/artifacts/ArtifactViewer.polish.test.tsx` 6 of 6 failed before the viewer change, pass after.
- `vitest run src/ui-state src/shell/RailDestinationTooltip.test.tsx src/defaultKeybindings.test.ts
  src/keybindingsStore.test.ts src/shortcutsAlignment.test.ts src/browser src/components/settings`: 372 passed, 4 browser
  tests timed out under load and passed alone (14 of 14).
- `vitest run src/artifacts` (web): all pass. Mobile: `vitest run src/features/artifacts` 36 passed; `src/i18n` 20
  passed; `reactCompilerCoverage` + `colorClassCoverage` 1836 passed.
- Playwright `e2e/artifacts-viewer-polish.spec.ts` 4 passed (Light and Dark captures of every kind, compare, zoom,
  phone width, rail tooltip on macOS and Linux labels). `artifacts.spec.ts`, `artifacts-lifecycle.spec.ts`,
  `artifacts-redesign.spec.ts`: all pass except "keeps the composer shortcut when the composer has focus", which fails
  the same way on the `goat2` tip without this change.
- On `76182a3948`: `pnpm -r typecheck` exit 0; `pnpm run check:ratchets` exit 0 (the first run flagged
  `shortcuts.ts` at 1012 lines; the sidebar order readers moved to `sidebarJump.ts`); `pnpm run check:i18n` 9 languages,
  0 missing keys, 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: iOS Simulator / Android emulator capture of the phone viewer (no simulator on this Linux lane machine);
  Windows AltGr on a physical German layout (covered by a unit test only).

## Open Gaps
1. Phone viewer simulator screenshot: the mobile PR evidence rule needs a `GOAT Dev iPhone` capture from a Mac.
2. GOAT 1 shows Cmd+N hints on sidebar rows while the modifier is held (v1 `Sidebar.tsx` and
   `sidebar/threadJumpHints.ts` @916b5ccc1b2, reported by the reviewer); this slice verifies every slot by test instead.
3. Chat inline artifact chips keep their current look; this pass covered the viewer, the Studio and the side panel.

