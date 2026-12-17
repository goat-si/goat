# Sidebar sections follow the thread sort (#6198)

## Goal

With the sidebar thread sort on Recent activity, a thread that just got a message rises to the top of its top-level
sidebar section (#6154); with Creation date the section lists threads by creation. The sections keep the order the
person gave them, and every row keeps its provider icon, status mark, rename, compact mode and fold.

## Baseline & Audit Evidence

Base `e75a058c83` (origin/goat2). C2, Web renderer only (`apps/web`); no host, Rust, contract or mobile change.

- Inferred from code at the base: `apps/web/src/sidebar/TopSectionList.tsx` rendered each section's rows as
  `section.members.filter(id => rows.has(id))`, the stored membership order from
  `apps/web/src/sidebar/topSections.ts` (a new member is appended). The component never received
  `sidebarThreadSortOrder`, which `apps/web/src/sidebar/ThreadSidebarProjectsView.tsx` already had as a prop.
- Manual order: section members have no drag and drop and no move action (`topSections.ts` `Action` moves only
  whole sections; dnd-kit in `ThreadSidebarList.tsx` is for pinned project rows). There is no person-made row order
  inside a section for the sort to override, so section rows always follow the sidebar sort.
- Mobile: `apps/mobile/src` has no top sections (its only thread sort is the archive list), so nothing to align.
- GOAT 1 (`916b5ccc1b2`) has only fixed built-in sections (noted in the #6109 entry); there is no GOAT 1 behaviour
  to lift.

## Change

- `TopSectionList` takes a required `sortOrder` and orders each section's present members with the project
  rows' `settledSidebarTimestamp` and `compareSettledSidebarThreads` (`apps/web/src/sidebar/sidebarProjects.ts`),
  so timestamps, fallbacks and tie-breaks match the project list. The stored membership is not rewritten.
- `ThreadSidebarProjectsView` passes `sidebarThreadSortOrder`.
- The `sidebar-sections` verification scene (`apps/web/src/host/demoWorld.ts` `withUnreadCompletion`) gives its
  section threads creation times that order differently from their activity, so the two sorts can be told apart.
- `apps/web/e2e/sidebar-top-sections-ux.spec.ts`: a thread started from a section's + is now listed first (it is the
  most recent activity) instead of last.

## Verification

- Red first: `1e45bba4fc` adds the unit test; on that commit `pnpm exec vitest run --project unit
  src/sidebar/TopSectionList.ux.test.tsx` failed with `rel:old,mid,new` where `rel:new,mid,old` was expected.
- Browser red first: with the two fix files reverted, `pnpm exec playwright test e2e/sidebar-top-sections-ux.spec.ts`
  failed 3 of 6 (new spec saw `rel:t-billing,t-csv,t-copy,t-auth`; the + thread was not first); with the fix 6 of 6
  pass.
- With the fix: the unit file 7/7; `vitest --project unit src/sidebar src/components/sidebar src/host/demo`
  47 files / 312 tests pass (one earlier run hit a load timing failure in `projectSettingsMenu.test.tsx`, a lazy
  Settings route, which passed alone twice and in the full rerun); web `typecheck`, `lint:oxlint`,
  `check:i18n`, `check:ratchets`, `check-discipline.ts` and `git diff --check` exit 0.

## Review

Independent review (Codex `gpt-6.3-astra`, high) of `e75a058c83..5a462a942a`: P0=0 P1=0 P2=0 P3=1, approved. It
found one production caller, no member reorder controls, no mobile equivalent and the same settled comparator as the
project list; a Vite build of base and head kept `TopSectionList` lazy with the chunk count unchanged
(+74 raw / +3 gzip bytes, first-frame budgets pass). The P3 (every unit row used one provider, so swapped icons
would pass) is fixed forward: the unit test gives one thread a second provider and checks each row's icon label by
thread after every sort.

NOT RUN: full CI, the native desktop and mobile apps, a large-list render benchmark.
