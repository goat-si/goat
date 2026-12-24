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
- Entry bundle on the base (`node apps/web/scripts/check-entry-bundle.mjs`): entry 1,387,157 B gzip, threads
  2,909,331 B, threads with a terminal drawer 2,948,328 B. All pass.

## Decisions

Made by the lane; the issue leaves the placement open.

1. Store: `changeTopSections({ type: "collapseAll", collapsed })` sets every section's fold in one write and touches
   nothing else (order, members, compact, hidden threads, project folds). It writes nothing when no fold changes.
2. Button: last in the sections header's right cluster, so existing controls keep their order and it lines up with the
   Projects row's own toggle. Shown from two sections up. With any section open it collapses all; once all are folded it
   expands all.
3. Keyboard: one command, `sidebar.toggleSections`, default `mod+alt+g`, not in a terminal or behind an overlay. The
   dispatcher presses the visible button, as it does for rail jumps and composer controls. The first frame therefore
   never imports the sections store, and the key does nothing where the sections are not on screen.
4. Command palette: Collapse all sections while any is open, Expand all sections while any is folded, so a partly folded
   list offers both. Offered only while the button is on screen. The shortcut shows on the one the key would run.
5. Copy: the strings go in the lazy `orchestration` catalog group in all nine languages, so the entry carries none.
6. The command is listed in Settings > Shortcuts and the cheatsheet, can be rebound, and is forwarded out of a focused
   browser page like the other sidebar commands.
