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

`node apps/web/scripts/check-entry-bundle.mjs` on Node 26.12.1 for this change and Node 22.24.0 for the base, bytes gzip. It passes on
both, with the same number of chunks per state. On Node 22.24.0 the entry of the first complete version was 265 B larger
than the base (1,387,157 to 1,387,422), bots 85 B, bots with a worker panel 146 B, and the other three states 256 to 397 B
smaller. gzip output differs slightly between the two Node versions, so only that same-version comparison gives the growth.

| Start state | Size on Node 26.12.1 | Ceiling |
|---|---|---|
| Entry | 1,387,388 | 1,428,000 |
| Bots | 2,554,771 | 2,593,000 |
| Bots with a split thread | 2,692,624 | 2,919,000 |
| Bots with a worker panel | 2,567,075 | 2,603,000 |
| Threads | 2,908,815 | 2,934,000 |
| Threads with a terminal drawer | 2,947,756 | 2,960,000 |

The entry growth is the command name, its default key and the dispatcher case. No string and no store code is in it.

## Final review

Claude Opus 5.6 (high) on `bc5d0336b7`: P0=0 P1=0, five P3. Fixed after it, without another review round:

- The new button came last, which moved the compact and visibility buttons 24 px when a second section appeared. It is
  first now, so both keep their place. Its tooltip opens upward, as on the Projects row, and leaves them uncovered.
- A dispatcher test now holds the terminal guard for a custom key without a when clause.
- This entry gained the verification section and says that only the shortcut hands focus to the section's header.

Kept: the Japanese command label uses the full-width colon of its direct sibling, "Sidebar: Toggle Activity".

## Verification Proofs

Node 26.12.1 (the version the repository pins), Linux, Chromium.

- Red first: `93f5f0cfa9` holds the tests alone, and all six files failed there for the missing behaviour.
- `pnpm --filter @goat2/web test` on `fe5095acbf`: 11,175 passed, 3 skipped, 1 failed. The failure,
  `apps/web/src/bot-home/WorkerAnswerDock.test.tsx` "declines a secret there", fails the same way on `5e107bed94`.
- `packages/contracts` 1,116 and `packages/shared` 1,730 tests pass.
- `pnpm typecheck`, `check:i18n` (9 languages, 0 problems), `check:ratchets`, `check:parity`, `check:frontend`,
  `check:regex-linear`, `lint:oxlint`, `node scripts/check-discipline.ts` (0) and `check-web-flat.mjs` pass.
- `apps/web/e2e/sidebar-sections-collapse-all.spec.ts` 4 of 4 in Light and Dark, with `sidebar-top-sections.spec.ts`.
- `apps/web/e2e/sidebar-top-sections-ux.spec.ts`: two of its six cases fail, and the same two fail on `5e107bed94`. The
  first page of a cold Vite server takes longer than its 5 s wait, and the unread mark on `t-copy` stays hidden.
- NOT RUN: the packaged desktop app, so the key pressed in a focused browser page is covered by unit tests only.
- NOT RUN: macOS and Windows machines, Rust tests, the opt-in CI jobs.

## Open Gaps

- Older web clients drop a command they do not know and later save the whole list, so editing shortcuts there erases a
  custom key for `sidebar.toggleSections`. Every new command has this.
- With "Hide section threads in project lists" on, folded sections also hide running and waiting threads. Folding a
  single section already does this.
- Outside this change: typing in the command palette drops the rail's "Go to ..." entries, because
  `railSlotEntries` uses the `aria-hidden` check described above. Observed in Chromium.
