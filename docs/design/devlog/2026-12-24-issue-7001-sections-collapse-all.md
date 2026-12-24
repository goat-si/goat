# Collapse all / Expand all for top-level sidebar sections (#7001)

## Goal

One control folds every top-level sidebar section or opens them all, as the Projects row already does for projects. It
works from the sections header, the command palette and the keyboard, and the folds survive a restart.

## Baseline & Audit Evidence

Base `5e107bed94` (origin/goat2), 2026-12-24. C2, web renderer plus one keybinding command; no host, Rust or mobile change.

- Observed: `apps/web/src/sidebar/TopSectionList.tsx` folds one section at a time through
  `changeTopSections({ type: "collapse", id })`. `apps/web/src/sidebar/topSections.ts` already stores `collapsed` per section
  in `goat2:sidebar:top-sections:v1`, so a fold survives a restart today.
- Observed: `apps/web/src/sidebar/ThreadSidebarProjectsView.tsx` has the pattern to match. One button, shown from two
  projects up, reads Collapse all while any project is open and Expand all once every one is folded.
- Observed: only the Projects view mounts `TopSectionList`. The native apps have no top-level sections.
- Observed: `mod+alt+s` is the side chat's new chat key (`apps/web/src/sideChat/sideChatPort.ts`), outside the default
  keybinding table. `mod+alt+g` has no use in the defaults, the side chat, the pane chords or the desktop menu.

## Decisions

Made by the lane; the issue leaves the placement open.

1. Store: `changeTopSections({ type: "collapseAll", collapsed })` sets every section's fold in one write and touches
   nothing else (order, members, compact, hidden threads, project folds). It writes nothing when no fold changes.
2. Button: first in the sections header's right cluster, shown from two sections up. The compact and visibility buttons
   keep their order and their place at the edge when it appears. With any section open it collapses all; once all are
   folded it expands all.
3. Keyboard: one command, `sidebar.toggleSections`, default `mod+alt+g`, not in a terminal or behind an overlay. The
   dispatcher presses the visible button, as it does for rail jumps and composer controls. The first frame therefore
   never imports the sections store, and the key does nothing where the sections are not on screen. In a narrow
   window the open overlay sidebar counts as an overlay, so the key rests there as `sidebar.toggleActivity` does.
   Pressing the key while a section row has focus moves focus to that section's header. The palette leaves focus to its
   own close handling.
4. Command palette: Collapse all sections while any is open, Expand all sections while any is folded, so a partly folded
   list offers both. Offered only while the button is on screen. The shortcut shows on the one the key would run.
5. Copy: the strings go in the lazy `orchestration` catalog group in all nine languages, so the entry carries none.
6. The command is listed in Settings > Shortcuts and the cheatsheet, can be rebound, and is forwarded out of a focused
   browser page like the other sidebar commands.

## Plan audit

Claude Opus 5.6 (high) on the plan against `5e107bed94`: P0=0 P1=1.

- P1, fixed. The open palette puts `aria-hidden` on the whole app and lists its items again on every keystroke, so an
  on-screen check that rejects `aria-hidden` dropped the new entries once the person typed.
  `apps/web/src/ui-state/sidebarJump.ts` `topSectionsToggle` ignores that attribute.
  `apps/web/src/palette/topSectionPalette.live.test.tsx` types in the real palette; it failed with the old check.
- P2, fixed. The shortcut left focus on the page body when a focused section row was folded away.
- P2, already covered. AltGr+G types `]` on some layouts. `apps/desktop/src/preview/Input.ts` `findForwardedShortcut`
  rejects Ctrl+Alt chords that typed punctuation off macOS, before the matcher the audit probed.
- P2, done. The pinned count of core commands is 46, and all five start states are recorded below.

## Entry bundle

`node apps/web/scripts/check-entry-bundle.mjs`, bytes gzip. It passes on both, with the same number of chunks per state.

| | Base `5e107bed94` | This change | Difference |
|---|---|---|---|
| Entry | 1,387,157 | 1,387,422 | +265 |
| Bots | 2,554,814 | 2,554,899 | +85 |
| Bots with a split thread | 2,693,033 | 2,692,777 | -256 |
| Bots with a worker panel | 2,567,059 | 2,567,205 | +146 |
| Threads | 2,909,331 | 2,908,988 | -343 |
| Threads with a terminal drawer | 2,948,328 | 2,947,931 | -397 |

The entry growth is the command name, its default key and the dispatcher case. No string and no store code is in it.

## Open Gaps

- Older web clients drop a command they do not know and later save the whole list, so editing shortcuts there erases a
  custom key for `sidebar.toggleSections`. Every new command has this.
- With "Hide section threads in project lists" on, folded sections also hide running and waiting threads. Folding a
  single section already does this.
- Outside this change: typing in the command palette drops the rail's "Go to ..." entries, because
  `railSlotEntries` uses the `aria-hidden` check described above. Observed in Chromium.
