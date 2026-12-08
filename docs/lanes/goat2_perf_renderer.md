# Lane goat2_perf_renderer

Rows PERF-P0-04 and PERF-P0-05 of `docs/backlog/P0.md` "Performance (PRD Part 11, owner 2026-12-05)". TS only (`apps/web`).
The backlog's numbers come from one profiling pass on the owner's Mac (140 threads, 11 running, 16 peers). Each claim
below is measured again on GOAT 2 at `eae221da8` before any change, and every fix keeps a before/after number from
the same test. Class C2/C3 (UI subscriptions, one lifted file adapted), light check.

| Row | Claim | Verdict | Before → after (same test) |
|---|---|---|---|
| PERF-P0-05 b | root `s.state.cards` subscription re-renders the app per card change | CONFIRMED, FIXED | running card change: 6 commits / 786 renders (Workspace=1) → 1 / 56 (Workspace=0, its own row only) |
| PERF-P0-05 c | folded launches cost renders | CONFIRMED, FIXED except the list container | folded launched card change: 3 commits / 571 renders → 1 / 31 (no row, nothing outside the sidebar list); 0 needs the host fold summary (proposal below) |
| PERF-P0-05 a | sidebar virtualizes only above 200 rows | CONFIRMED in code, NOT CHANGED (measured trade-off) | see 05 a |
| PERF-P0-04 a | global `<Button>` `will-change` creates hundreds of GPU surfaces | CONFIRMED in direction, FIXED; "hundreds" not seen on the threads screen | 6 Buttons, Chromium compositing layers 33 → 24 idle, 31 → 22 streaming; IOSurfaces NOT RUN |
| PERF-P0-04 b | `backdrop-filter` during streaming | MEASURED, NOT CHANGED | 2 elements (composer glass, a dropdown glass) = 2 of 22 layers; GPU cost NOT RUN |
| PERF-P0-04 c | hidden spinners keep running | N/A on the threads screen; one GOAT 2 spinner handed to the bot lanes | 0 hidden running animations idle or streaming |

## How it is measured

- `apps/web/src/test/reactRenderCounter.ts`: a React DevTools-style commit hook (installed before react-dom loads) that
  counts component renders per commit by name the way DevTools' "highlight updates" does (no alternate = mount;
  PerformedWork = rendered; an unchanged child pointer = bailed out). It also records, per update origin (a component
  that rendered under one that did not), which store, state or context hook changed. That diagnosis found every
  subscription fixed below.
- `apps/web/src/host/demoPerfThreads.ts`: the demo world grown to 140 thread cards with 11 running, including two launcher
  threads with six launched threads each (folded under the launcher row, the first of each running).
- `apps/web/src/v1/seam/goat2/perf/threadsScreenRenders.browser.test.tsx` (vitest browser project, headless Chromium):
  mounts the real `App` on that world with a thread open and pushes one card change through FakeHost, as a running
  thread's host does after each finished item (`updatedAt`, `appliedSeq`, `cardSeq`).
- `apps/web/src/v1/seam/goat2/perf/threadsScreenSurfaces.browser.test.tsx`: the same screen with a running thread open
  and streaming (`text_append` frames every animation frame); counts `will-change` and `backdrop-filter` elements (pseudo
  elements too), running and hidden running animations, and compositing layers through CDP `LayerTree`, also with
  Button `will-change` or `backdrop-filter` switched off by an injected style.

Run: `pnpm --filter @goat2/web exec vitest run --project browser --silent=false src/v1/seam/goat2/perf/` (the numbers are
printed). Host: cursor (Linux, 4 cores), Chromium 1.65 headless, React dev build with the React Compiler, as the
browser project runs it.

## PERF-P0-05 b · root cards subscription

Confirmed at `apps/web/src/App.tsx:183` (`useHostSelector((s) => s.state, cards/bots equal)`). One card change of a running
thread the person is not looking at: 6 commits, 786 renders. Origins, in order: Workspace (that selector and
`useReadBaselines`' cards selector); then every subscriber of the command palette port (Toasts, AnchoredToasts,
EnvironmentNotice, ChatMarkdown, OpenInPicker, CommandPalette, ThreadSidebarListShown, LinkPullRequestDialogHost …),
because `botRows` built a new `rows` array, so a new `paletteBots`, so `V1CommandPalette` installed a new port; ThreadMode
(`snap.cards`), which handed the open timeline a new `cards` and re-rendered it; the agents projection store, which
published an equal projection as a new object (a second ThreadMode and timeline pass); and three whole-snapshot
subscribers (`useComputerUseSessions` for the emergency stop coordinator and the preview stack, `Goat2BrowserHost`,
`ThreadSidebarHeader`). ThreadColumn also subscribed to every card although its parent passes `cards`.

Fixed:

- `App.tsx` Workspace subscribes to bot rows (row by row equal), the needs-you count and the palette cwd; card effects
  (read baselines, remote read marks, desktop bridges) run in `WorkspaceCardSync`, a child that renders nothing; screens
  that list cards (usage, settings, split pane and picker) get them through `WithHostCards`; shortcuts read the cards
  when they fire.
- `threads/ThreadMode.tsx`: no whole-cards subscription. The open card; the thread-scoped cards
  (`threads/threadScopedCards.ts`: the map changes only with a card related to the open thread: itself, the threads it
  names, its children, launched threads, side chats and their children; any added or removed card); the sidebar list
  subscribes in `ThreadSidebarCards`; click-time handlers read the store. ThreadColumn subscribes to every card only
  when no `cards` are passed.
- `agents/projectionStore.ts`: an equal projection keeps the published object and wakes nobody.
- `useComputerUseSessions.ts`, `Goat2BrowserHost.tsx`, `ThreadSidebarHeader.tsx`: each subscribes to what it draws (active
  run ids, stop state, desktop control; hosted tabs' card fields; the project group order).
- `ThreadSidebarList.tsx`: rows are a memoized `SidebarRowItem` on flat props (the hover preview's open closure is built
  inside); the pinned sortable ids, the collision function and the pointer sensor options keep their identity, so
  dnd-kit's contexts stop handing every row a new value.

After: 1 commit, 56 renders, all inside the sidebar list (the changed row and the list). Tests red on `eae221da8` (6 and
3 commits) and green after.

## PERF-P0-05 c · folded launches

Confirmed: a launched thread folded under its launcher (no row of its own) cost 3 commits and 571 renders per card change,
nearly what a visible row cost. After the fixes above and one more in `ThreadSidebarList.tsx` (a closed launch group draws
only its summary and dots, so its element is reused while each child's fold state is the same), the same change costs 1
commit and 31 renders: ThreadSidebarCards, ThreadSidebarList, the list's DndContext/SortableContext and section headers,
and the effect-only WorkspaceCardSync. No row renders, nothing outside the sidebar list renders.

The backlog target is 0. The client cannot drop the frame before the list's fold has run: the card fold for a sidebar
shell reads `updatedAt` for several shell fields (`apps/web/src/v1/seam/goat2/sidebar/cardShell.ts:350-377`), so skipping a
folded thread's frame client-side would mean running GOAT 1's fold in the selector. The host-side fold summary removes
the frame itself (proposal below); with it this test's folded change becomes 0.

## PERF-P0-05 a · virtualization threshold

Confirmed in code: `SIDEBAR_VIRTUALIZE_THRESHOLD = 200` (`apps/web/src/v1/seam/goat2/sidebar/ThreadSidebarVirtualList.tsx:18`);
GOAT 1 has no sidebar virtualization (`Sidebar.tsx` @ 916b5ccc1b2 uses no LegendList). Measured at 140 cards:

| State | threshold 200 (kept) | threshold 40 (tried) |
|---|---|---|
| settled shelf closed (default) | 11 rows mounted | 11 rows (below 40, not virtualized) |
| shelf open | 21 rows | 25 rows |
| shelf paged to the end ("Show N more") | 118 rows, 2,984 elements | 25 rows, 1,187 elements |
| one running card change, shelf open | 1 commit, 57 renders | 3 commits, 70 renders (LegendList re-renders its 25 containers) |
| opening the shelf | 829 renders | 1,859 renders |

Not changed: at this load the default view mounts 11 rows either way, and the virtual list costs more per card change
and per shelf open than the plain list does now that rows are memoized. It wins only on DOM size after paging the whole
shelf. Follow-up if wanted: LegendList re-renders every container when `data` changes; with stable item data the
threshold can drop. Scroll frame rate on macOS: NOT RUN.

## PERF-P0-04 a · Button will-change

GOAT 1's Button (`apps/web/src/components/ui/button.tsx:9` @ 916b5ccc1b2, lifted verbatim) gives every enabled Button
without a popup a standing `will-change: scale`. On the threads screen at 140 cards: 6 such Buttons, and Chromium made
9 of its 31 compositing layers for them while streaming (layers 31 → 22 with the class off). Rows do not use this Button,
so the count does not grow with threads (paging the shelf to 118 rows left 15 `will-change` elements unchanged).

Fixed: the class is removed (the press transition is unchanged), recorded as an adapted lift
(`scripts/v1-lift.d/timeline.txt`, `docs/PROVENANCE.md`, `docs/parity/button-will-change.md`;
`perf/buttonAdaptation.test.ts` puts the class back and checks v1's hash). Layers 33 → 24 idle, 31 → 22 streaming;
the surfaces test is red before (6 Buttons) and green after. `components/chat/ThreadDetailsControl.tsx` keeps v1's same
class; it is not on the measured screen.

NOT RUN: the macOS IOSurface count (target < 20). Procedure for a Mac: build the prototype with this world
(`withPerfThreads`), open the threads screen with a running thread streaming, and read the GPU process's IOSurface count
(`vmmap -summary <GPU helper pid>`, pid from `pgrep -l "Helper (GPU)"`) before and after; or run the surfaces test on
the Mac for the layer counts.

## PERF-P0-04 b · backdrop-filter while streaming

Measured: 2 elements with `backdrop-filter` on the threads screen, idle and streaming alike: the composer shell's glass
(`::before`) and one `.dropdown-glass`. With both off, 22 → 20 layers. GOAT 1 has the same glass and its own opt-out
(`html[data-glass-solid]` and `prefers-reduced-transparency`, `apps/web/src/index.css:990-1012` @ 916b5ccc1b2, lifted).
The cost the row names is the GPU re-blurring the composer's backdrop each frame while text streams under it; headless
Chromium on Linux composites in software and cannot show it. Not changed: switching the glass off while streaming
changes how the composer looks and needs a macOS GPU number first. NOT RUN: macOS GPU time with and without the glass.

## PERF-P0-04 c · hidden spinners

N/A on the threads screen: 0 running animations on hidden or off-screen elements, idle and streaming (6 sidebar spinners
and the live-activity shine, all visible). GOAT 2 keeps GOAT 1's `visibleAnimation` (off-screen and hidden-window
spinners paused, `apps/web/src/v1/lib/visibleAnimation.ts`). The one GOAT 2 spinner without it is the Paper `[data-spin]`
rule (`apps/web/src/app.css:192`), used only by bot home's task list (`apps/web/src/bot-home/BotOverviewTasks.tsx:78`,
a bot-owned path being redesigned by the bot lanes): handed to the bot redesign coordinator, not changed here.

## Proposal (not built): host-side launch fold summary

2026-12-09: the host fold later built in goat2_perf_host_push (`foldLaunched`, `set_cards_open`, `launch_fold`) was
retired unused (devlog 2026-12-09-unwired-frames-ratchet-lock); the client-side hold in PERF-P0-05 is what ships.

Contract-first slice for a later lane (contracts desk). Today every finished item of a launched thread changes its card
(`updatedAt`, `appliedSeq`, `cardSeq`), and the host sends that `card_changed` to every client, phones included, although a
closed launch group draws only a summary.

- **Contract** (`crates/goat2-contracts`, generated into `packages/contracts-rs`): `ThreadCard.launchFold?: LaunchFoldSummary` on a
  launcher's card: `{ total, attention, working, failedUnread, finished, dots: LaunchDotState[] (≤ 8, v1 order),
  latestChildPromptAt, pendingRequest }`, the fields GOAT 1's fold and dot row read (`launchFold.ts` LaunchFoldThread,
  `Goat2SidebarLaunchGroup.tsx`). A subscription option `subscribe_cards { foldLaunched: true, openLaunchers: [ids] }` and a
  capability flag `cards.launch_fold/1`.
- **Host** (card fold in `goat2-host-core`): keep the summary on the launcher's card from its children's cards; under
  `foldLaunched`, send a launched child's `card_changed` only when its fold-relevant fields change, when its launcher is in
  `openLaunchers`, or when it is the open thread; the launcher's card changes when the summary does.
- **Client**: with the capability, draw a closed group from the summary and send `openLaunchers` when a group opens; without
  it, keep today's client-side fold. `perf/threadsScreenRenders.browser.test.tsx` then asserts 0 renders for a folded
  child's routine change.
- **Tests**: host fold unit test, contract round trip, a host-handler test for the capability flag, the screen test above.
- **Mobile**: the phone's card stream gets the same saving (PERF-P0-08 counts reconnect payloads).

## Checks

- typecheck, ratchets, unit and browser suites: see the READY/LANDED report (run on cursor at the landing head).
- NOT RUN: macOS IOSurface count (P0-04 a), macOS GPU time with and without the composer glass (P0-04 b), macOS sidebar
  scroll frame rate (P0-05 a), a Dev app build.

