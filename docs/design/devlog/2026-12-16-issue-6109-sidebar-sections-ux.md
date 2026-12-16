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
