# Pinned sidebar threads drag out to the Mux stage and composers

## Goal
A pinned thread in the sidebar drags out of the list like any other row: onto a composer it attaches as a thread
context chip, onto a Mux pane edge it opens a split, and a release outside the list never reorders the pins. Inside
the list the same press still reorders the pins.

## Baseline & Audit Evidence
- Baseline origin/goat2 1611741a96 (2026-12-11).
- Observed: pinned rows sort with dnd-kit (apps/web/src/sidebar/ThreadSidebarList.tsx DndContext); their
  SidebarPointerSensor options (apps/web/src/sidebar/usePinnedRowsDnd.ts:17-21 at 1611741a96) had no onMove/onDrop,
  and SortableThreadRow got contextDrag={false} (ThreadSidebarList.tsx:567 at 1611741a96). Unpinned rows use
  useThreadContextDragHandle and already drag out.
- GOAT 1 reference (916b5ccc1b2): apps/web/src/components/sidebar/useThreadContextDrag.ts (begin/move/drop/end, list
  edge test, scroll restore) and apps/web/src/components/Sidebar.tsx:1461-1492, 1607-1614, 1440-1443.
- Observed: a remote pin sorts (and so hit the bug) only when the person may operate on its machine
  (useEnvironmentScope / addProjectMachineFor); otherwise it uses the unpinned handle and already dragged out.
- Observed: no bot sidebar list has a sort or context drag (no useSortable / DndContext / drag handle for bot rows).

## Decisions
- Port GOAT 1 useThreadContextDrag with functions that keep their identity, so the pinned sensor options stay one
  object (PERF-P0-05).
- List bounds come from the pressed row's nearest [data-goat2-thread-list], which every sidebar view sets.
- Review P2 (round 1): cancel the pinned sensor when the list unmounts mid-drag (GOAT 1 Sidebar.tsx:1440-1443).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-pinned-thread-context-drag | C2 pinned context drag | web sidebar | see PR head (2026-12-11) |

## Verification Proofs
- apps/web/src/sidebar/pinnedThreadContextDrag.test.tsx (real ThreadSidebarList + MuxStage + V1ThreadComposer):
  on origin/goat2 sources 8 failed / 1 passed (the in-list reorder guard); with 94416cd20a 9/9 passed. The unmount
  case failed on 94416cd20a and passed with a1c5cc6fa7 (10/10).
- Related unit suites (src/sidebar, src/components/sidebar, src/mux, composer threadContextDrag, threadContextDropWire,
  components/Sidebar*): 55 files, 341 tests passed.
- Browser project: src/perf/threadsScreenRenders.browser.test.tsx and src/sidebar browser tests: 7 files, 19 passed.
- pnpm -r typecheck, pnpm check:ratchets, pnpm run check:i18n, node scripts/check-discipline.ts origin/goat2 HEAD: pass.
- apps/web/e2e/pinned-thread-context-drag.spec.ts (demo host, Light and Dark): passes with the fix (4/4 with
  --repeat-each=2); on origin/goat2 sources every drag-out assertion fails. Screenshots are in the PR.
- Independent review: Codex gpt-6.1-terra (high) round 1 APPROVE, no P0/P1.
- NOT RUN: macOS / Windows desktop app manual drag; full CI.

## Open Gaps
- P2 (review): GOAT 1 hands over the whole multi-selection when the dragged row is selected
  (useThreadContextDrag.ts:38-45 at 916b5ccc1b2). GOAT 2's sidebar drag carries only the dragged row, for unpinned rows
  too; a follow-up should wire the selection into both paths.

