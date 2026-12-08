# Sidebar Projects view: Collapse all / Expand all

## Goal
In the sidebar's Projects view, one control folds every listed project group at once and opens them again, so a
user with many local and remote projects no longer clicks each project's chevron in turn.

## Baseline & Audit Evidence
- Baseline `origin/goat2` 4ff50f2b10 (2026-12-08).
- Reported (owner, live screenshot of the Projects view with many projects across machines): no way to collapse
  all project groups at once.
- Inferred from reading code at 4ff50f2b10: collapsed groups live in component state in
  `apps/web/src/v1/seam/goat2/sidebar/ThreadSidebarProjectsView.tsx`, persisted to localStorage
  `goat2:sidebar:collapsed-projects`; only the per-project header toggles it.
- Inferred: the lifted GOAT 1 sidebar under `apps/web/src/v1/components` has no collapse-all for projects
  (`rg -i 'collapse.?all|expand.?all'` over the sidebar components finds none), so there is no GOAT 1 behavior to match.
- Inferred: `apps/mobile` has no collapsible project groups. Its home list uses working/snoozed/settled shelves and a
  project filter; the `collapsedProjectGroups` preference (`apps/mobile/src/persistence/mobile-preferences.ts`) is
  persisted but read by no UI.

## Decisions
- One inline control: a "Projects" row above the project groups, styled like the existing "Pinned" row, with an icon
  button aligned over the per-project overflow buttons. It shows Collapse all (`ChevronsDownUpIcon`) while any listed
  group is open and Expand all (`ChevronsUpDownIcon`) once all are folded; label in `aria-label` and a tooltip.
- The row appears only with two or more listed groups; with one, its own chevron does the same.
- The control acts on the groups listed now (the project filter applies, folder buckets included); groups outside
  the filter keep their stored state. Collapsing also drops each group's "show all" state, matching the single
  collapse (owner rule 2026-12-05). Running and needs-you threads still show under a collapsed group (unchanged).
- No Organize popover entry, command palette command or keybinding: the palette has no sidebar actions, and a
  keybinding needs a new command contract; the inline control covers web and Desktop (same renderer).
- Mobile unchanged (no collapsible project groups there).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_feat_projects_collapse_all` | lane FEAT-PROJECTS-COLLAPSE-ALL | web sidebar + 9 locales | see the PR head (2026-12-08) |

## Verification Proofs
On 4da25edf36 (2026-12-08):
- New tests in `ThreadSidebarProjectsView.test.tsx` failed before the change (no `[data-projects-toggle-all]`) and pass after.
- `pnpm exec vitest run --project unit src/v1/seam/goat2/sidebar` (apps/web) -> 25 files, 182 tests passed.
- `pnpm run typecheck` (apps/web) -> exit 0.
- `pnpm check:i18n` -> 9 languages, 0 missing keys, 0 problems. `pnpm check:ratchets` -> exit 0.
  `node scripts/check-discipline.ts` -> 0 findings.
- Light and dark before/after captures from a throwaway Chromium render (vitest browser mode, app CSS), attached to
  the PR description, not committed.
- NOT RUN: Playwright e2e and the packaged Desktop app (UI-only change inside the shared web renderer).

Review round 1 (Codex gpt-6.1-terra xhigh, on 4da25edf36): VERDICT ship, no P0/P1. One P2 fixed forward before the
PR opened: localStorage was written inside React state updaters, which may replay or be abandoned; the view now
persists the committed collapsed set from an effect (per-project toggle and Collapse all alike). After the fix:
sidebar unit 25 files / 182 tests passed, web typecheck exit 0, check:i18n 0 problems, discipline 0 findings.

## Open Gaps
- None known. A palette command or keybinding for collapse all can follow if asked for.
