# Sidebar top sections UX follow-up (#6109)

## Plan and audit

Base `ab65a85801` (origin/goat2). C2, Web renderer only (`apps/web`), no host, Rust or mobile change.
#6054 (`37b7e8bcee`) added device-local top sections: `apps/web/src/sidebar/topSections.ts` (store),
`apps/web/src/sidebar/TopSectionList.tsx` (deferred view) and the row menu in `apps/web/src/sidebar/threadMenu.ts`.
GOAT 1 (`916b5ccc1b2`) has fixed built-in sections only, so there is no GOAT 1 behaviour to lift; the
issue's reference is the Claude desktop app.

Gaps on the base, each with its cause:

1. Every section row draws two lines (title, then project · machine), `TopSectionList.tsx` `shortcut()`.
2. A section header has only fold and the overflow menu; a new thread for a section takes a project-row
   detour plus "Add to section".
3. A section row shows a `bg-info` dot for `card.needsYou` only. Project rows (`SidebarThreadRow.tsx`)
   use that same dot for an unread completion and show a spinner while working, so a section row cannot tell
   running, done and needs-input apart.
4. Section rows open the row menu with `fromSearch: true` (`TopSectionList.tsx`, `ThreadSidebarList.tsx`
   `openMenu`), which sets `canRename: false` (`threadMenu.ts` `threadMenuItems`): the editor lives only on
   the project row, which the eye toggle can hide.

Design:

1. Compact rows: a persisted `compact` flag in the top-sections record (written only when true, so stored
   records from #6054 read unchanged), toggled by an icon button beside the eye in the sections header
   (Tooltip, `aria-pressed`). Compact rows hide the second line and name project · machine in a Tooltip.
2. `+` on each section header opens the normal new-thread composer and marks that section as pending
   (in memory). The composer shows "Starting this session will add it to <Section> · Don't add" above the
   input; the project/folder picker below the composer is unchanged. The send path reads the pending section
   before `start_thread` and, on success, adds the new thread's key (machine-scoped key for a remote start) to
   that section. Don't add, a successful start, leaving the new-thread composer and a project's own New thread
   clear the pending mark; a deleted section is ignored.
3. Section rows reuse the project rows' status resolution (`resolveSidebarRowStatus`, `hasUnseenCompletion`,
   local visit watermark) and icon language: spinner while working, the info dot for an unread completion,
   and a distinct question icon for needs-input (approval, request, failed and waiting keep their icons).
4. Section rows open the menu with Rename enabled. Rename state records which surface started it, so only the
   section row (or only the project row) shows the inline editor; commit goes through the same row action as
   project rows, including the remote-machine refusal.

Limits: ThreadSidebarList.tsx (995) and ThreadSidebarProjectsView.test.tsx (995) must stay under 1000 lines,
so new tests go in a new file. No native title tooltips. New strings in sidebar.json in all nine locales.

## Implementation and evidence

- Red-first: `01c53d8fb7` adds `apps/web/src/sidebar/TopSectionList.ux.test.tsx`. On the base all five cases
  failed for the behaviour gap: no `compact` flag, no project-line marker, no status mark, the row menu opened with
  `true` (search, Rename disabled) and no `+` on a section header.
- Store: `compact` in the top-sections record, written only when on, so #6054 records and its exact-JSON test read
  unchanged. Section pick: `apps/web/src/sidebar/newThreadSection.ts` (in memory, re-exported by
  `newThreadDraft.ts` so it sits in the entry beside the draft). Each pick is its own object holding the section id and
  title. The composer banner (`NewThreadSectionSlot.tsx`) reads it through a store subscription whose last unsubscribe
  (leaving the new-thread composer) forgets it, so no effect hook is added (`react-effect-hooks` and its justified
  twin are frozen). `ThreadColumn.tsx` takes the pick before `start_thread` and, on success, joins the started thread
  by its card key (`threadKey(id, machine)`, machine-scoped for a remote start) without waiting for the card. This
  applies to the send and to the Cmd+J terminal start. The sections store registers the join when it loads, so the
  thread view never imports it.
- `+` opens the composer through the existing `onNewThreadInProject` with the draft's current project, so the
  sidebar overlay still closes and the chosen project is untouched; a project's own New thread clears the pending
  section.
- Status: `TopSectionRowStatus.tsx` resolves like `SidebarThreadRow` (`resolveSidebarRowStatus`,
  `hasUnseenCompletion`, the local visit watermark) and draws the same marks. A failure the person has already seen
  reads as ready there too, so it shows no mark.
- Rename: rename state carries `section: true` when started from a section row. That row shows the editor and the
  project row does not. `ThreadRenameInput` is exported from `SidebarThreadRow.tsx`, and `ThreadSidebarList` hands
  it to the deferred list through `ShortcutActions.rename.Input`. A direct import from the deferred list split
  `SidebarThreadRow` and four of its dependencies into new first-frame chunks.
- Child attention: section rows take `childAttentionOf` like the project rows, so a delegated child's approval or
  question shows on its owner's section row.
- Verification scene `?fake=sidebar-sections` (`demoWorld.ts` `withUnreadCompletion`) gives `t-copy` an unread
  completion; `apps/web/e2e/sidebar-top-sections-ux.spec.ts` drives status, compact rows with the tooltip, `+` then
  Don't add then send (the new thread lands in Release only) and rename from a section row while its project row
  is hidden, in Light and Dark. Screenshots were inspected before publishing.
- GOAT 1 (`916b5ccc1b2`) has fixed built-in sections only; nothing to lift for these four behaviours.
- The Terra implementation worker stopped after one test; the lane lead implemented the rest.

## Review and bundle follow-up

- `gpt-6.1-terra` (high) reviewed `be8df01f01` and passed it with zero P0/P1. It noted three P2 findings, all fixed before
  publication. The remote start lost its join when the view unmounted or the card took over 8 s; it now joins on
  success by key. An older in-flight start could clear a newer pick of the same section; a per-pick object now
  prevents that. Section status ignored child attention; it now uses the same lift as the project rows. Tests cover
  all three.
- Entry bundle (`apps/web/scripts/check-entry-bundle.mjs`, part of Fast CI): the base `ab65a85801` already measures
  2,960,013 B gzip for "threads with a terminal drawer" against its 2,960,000 B budget, so the check is red before this
  change, as in the Fast CI run of #6152. This change first added 2,362 B with the banner and the store imported by the
  thread view. Moving the pick into the entry, keeping the store out of the thread view and handing the rename field in
  reduced the growth to 1,784 B (2,961,797 B). The remainder is the new strings in the entry, the composer banner and
  start wiring in `ThreadColumn`, and a 643 B `sidebarSpinner` chunk shared with the deferred section list.
  The budget itself is unchanged. #6153 (`054a92aa48`) then restored the budget on `goat2`. After that was merged
  into this branch (`65ac345d6d`), the check passes: 2,956,526 B of 2,960,000 B for threads with a terminal drawer,
  2,919,623 B for threads, and 1,426,745 B gzip for the entry JS.
- Web unit (`pnpm --filter @goat2/web test`): 1334 files, 8937 passed and 1 skipped on `e1346e96b1`, before the merge. On the
  merged head it reports 5 failures in `SidebarOrganizePopover.test.tsx`, `pinnedThreadContextDrag.test.tsx`,
  `timeline/rowsFilter.test.ts` and `timeline/timelineWorkEntryRowAdaptation.test.ts`. All five reproduce on
  `origin/goat2` `054a92aa48` alone (#6153), so they are not from this change.
- Other gates on the merged head `65ac345d6d`:
  `pnpm --filter @goat2/web typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n` (9 locales, 0 missing),
  `pnpm check:ratchets`, `pnpm check:parity` (0 findings) and `node scripts/check-discipline.ts` (0) pass.
  Playwright `sidebar-top-sections-ux` and `sidebar-top-sections` pass 6 of 6 in Chromium.
  `node apps/web/scripts/check-web-flat.mjs` reports only the existing `RewindBranchDialog.tsx` baseline.
- NOT RUN: packaged Electron app, Windows, `ci:web` and the other opt-in CI lanes (owner directive: Fast CI only), and
  mobile (out of scope; `apps/mobile` untouched).
