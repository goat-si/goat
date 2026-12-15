# Cross-project sidebar sections (#5891)

## Plan and audit

Base `f228f8aa9b743b7a67e3d2d946b7d9bb012c2644`. C3, Web and the Desktop renderer.
GOAT 1 at `916b5ccc1b2`, `apps/web/src/components/Sidebar.logic.ts:1064`, ranks rows
into built-in sections. In GOAT 2, #5674 (`8829770dfd`) added host ThreadGroups.
At the base, `apps/web/src/features/orchestration/sections.ts:27` projects groups into
each project and line 49 remembers folds locally. `apps/web/src/orchestration/sectionMenu.ts:54`
moves members with host commands and can remove them from other person-made groups.
Even unscoped groups can appear inside projects. Keep that entire path independent.

- Keep an ordered array of {id, title, collapsed, members} and a hideInProjects boolean
  (default false) in a versioned sidebar localStorage key. Members are existing scoped
  sidebar keys (machine and thread), independent of project, folder, instructions
  and host groups. Allow one top-level section per thread. Adding to another transfers
  the shortcut. Remove and confirmed delete discard only local references. Reject stale
  targets, empty names and malformed records. Retain missing members across paging,
  filtering and reconnect. Notify same-window subscribers and handle storage events.
  When storage is blocked keep the current session usable. No host, Rust or mobile changes.
- In Projects view after Pinned and above Projects, including the empty view, show + New section,
  collapsible named headers, counts, an overflow menu (rename, move up/down, delete)
  and a persisted visibility choice. Use existing semantic styles and orchestration strings.
  Resolve shortcuts against scoped loaded shells, including project-less chats. Use a compact
  thread link with its project context, open and menu actions, avoiding duplicate sortable
  IDs, launch trees and rename inputs. Leave pinned/snoozed shelves and search intact.
  Hide only represented members in project buckets when requested, accounting for them
  as excluded rows in pageWindow. Project membership and #5674 controls survive toggling.
- Extend the lazy row menu even without host orchestration. Add to section offers named
  destinations, New section and removal. Keep host Move to section separate. Use menu
  ordering because `apps/web/src/sidebar/ThreadSidebarList.tsx:412` routes drag to pin
  reordering and context transfer. Avoid introducing a competing drop target.
- Defer UI and new translations with the orchestration chunk(s). Keep the integration
  small and verify the production bundle with unchanged entry and first-frame limits
  (`apps/web/scripts/check-entry-bundle.mjs:39`). No new dependency.
- Prove lifecycle, persisted reload, scoped identity, immutable cards, both visibility
  modes, removal, paging and coexistence red-first. Check actual Chromium menus and
  Light/Dark renders before and after, affected Web suites, all catalogs, recursive
  typecheck, oxlint, ratchets, production build, bundle, discipline and diff checks.
  Require independent design and exact-head reviews with zero P0/P1 before publication.

## D-1 corrections

The first review of `fb1679b25a` found two P1 issues. Preserve Pinned first as
required by DESIGN.md §4.3. On this base, `packages/goat2-client/src/hostClient/connection.ts:51`
already groups missing thread keys by machine. Store its canonical threadKey(card.id,
card.machine) directly. When the client has synchronized a partial card feed, including
on reconnect, request saved keys via lookupProjectCards, independent of project expansion.
Resolve returned cards through the normal scoped sidebar partition. Keep unavailable
references without suppressing unrelated rows or spinning retry loops. Test a cold
off-page shortcut through the live client fixture and count hidden members once before
project grouping and pageWindow. GOAT 1 `916b5ccc1b2` Sidebar.tsx:1657–1681 has fixed sections.

## Implementation and evidence

- The D-1 reviewer verified both corrections on `a7fd84168f` and passed the plan
  with zero P0/P1 findings. The initial regressions in `ba2ea5ce36` failed against the
  original UI. The new action and shortcuts were absent, and the live client sent
  only its initial page request.
- `ada12387f6` added the view and store. A second regression test caught hidden
  launchers taking unassigned children with them and assigned children staying in
  a launch fold. Both cases passed after `22c5a2b09c` split the affected edges.
  The host groups still use their own commands, storage and board.
- Keep the six local strings in sidebar.json across nine languages. Loading the local
  menu asynchronously delayed existing actions on hosts without groups, reproduced
  by projectSettingsMenu.test.tsx. Keep the menu synchronous on those hosts and defer
  the section controls and name dialog. The full sidebar and orchestration run on
  `22c5a2b09c` passed 297 unit tests and 17 browser tests, including cold lookup and
  catalog registration. Entry size was 4,830,622 B raw and 1,423,168 B gzip.
- `5b593e4198` kept the original project fallback in place and removed manual memoization
  after the ratchet check. Chromium exercised the section lifecycle, opening a hidden
  thread, cancelling deletion, folding, and reloading. The four thread cases in
  sidebar-top-sections, sidebar-child-rows-v1 and sidebar-row-title passed.
- Separate baseline issue observed with `pnpm --filter @goat2/web shots sidebar-row-title
  --grep '768 px'` on `f228f8aa9b` and `22c5a2b09c`. Both bot-row cases look for
  Reviewer while the tablet drawer is closed. No Bot Home or bot assertion changes.
- NOT RUN: packaged Electron and mobile builds. The feature uses the shared Web
  renderer and browser storage. Mobile parity is outside this issue.

## Final review follow-up

The independent review of `02356aa8cf` passed with zero P0/P1 and found two P2 issues.
On that head all requested gates passed, including ratchets, 297 unit tests, 17 browser
tests, four thread Playwright cases and the bundle guard. The new snoozed-child test
failed with only the unrelated snoozed root on the shelf. After `3e14261030` merged
the newly exposed child into the shelf in wake order, the two affected suites passed
33 tests. That commit also reused generated sidebar selectors for hover, selection
and attention. The separate Web flat check on `f228f8aa9b` already reports missing
Tailwind classes on three Settings connector screens. Keep that baseline visible
and compare the diagnostics without altering the manifest or its budgets.
