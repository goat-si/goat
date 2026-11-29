# 72 Thread sidebar (thread mode)

Owner rule 2026-11-29. Applies to **thread mode** only. The bot sidebar keeps its rule: bots in a flat list, no
sub-thread tree under bots.

Sources: GOAT v1 `~/Developer/goat` `origin/dev` `916b5ccc`, and t3code (MIT, `pingdotgg/t3code` `main` `32f96693`).

## Sections, top to bottom

| Section | Shown | What is in it | Source |
|---|---|---|---|
| Pinned | always (when non-empty) | threads the person pinned, in their drag order | v1 `Sidebar.tsx:3162`, t3code `Sidebar.logic.ts:204` |
| Priority | always (when non-empty) | rank 0: a request waits on the person (approval, question, sign-in, or a child that needs you); rank 1: work runs; rank 2: unread finished work | v1 `threadListPriority.ts:160-175` |
| Threads (fold) | header always, rows **collapsed by default** | everything finished or idle: read, not running, no request | v1 settled shelf `Sidebar.tsx:373-377` (`useLocalStorage(..., false)`), t3code `Sidebar.tsx:353,476` |

- Section choice (v1 `threadListPriority.ts:215`): Priority overlays lifecycle; then pinned; everything else is the
  Threads fold. GOAT 2 has no separate Active/Working/Snoozed shelves in the first cut: working rows are Priority
  rank 1; snooze is later.
- Pinned + Priority are the whole default view; the Threads fold sits at the bottom with its count:
  `Threads 128` + chevron. Its open/closed state is remembered per person (ui-state, like v1's local storage key).
- Expanded, the fold lists the newest 10 (two-line rows, see below) then "Show more" (v1 settled tail `SETTLED_TAIL_INITIAL_COUNT = 10`, `Sidebar.tsx:289`,
  `projectSettledLaunchShelf` `settledLaunchShelf.ts:22`). The open thread is always listed even when the fold is
  closed (v1 `routeKey` rule, `settledLaunchShelf.ts:38-44`).
- Reading a Priority row does not pull it out while the list stays mounted; "Clear read" releases finished rows
  (v1 `threadListPriority.ts:189-200, 261`).

## Dispatched (child) threads

- A thread launched by another thread (agent `thread.start` / task children) **folds under its launcher's row**,
  never listed twice (v1 `launchFold.ts:73-122` `foldsUnderLauncherRow`, `foldLaunchedThreads`).
- Under the parent sits one thin line: chevron + "3 threads · 1 running · 1 needs you" + up to 8 state dots
  (working, needs you, finished) (v1 `SidebarLaunchGroup.tsx`, `launchFold.ts:310-335`).
- Summary dots follow GOAT 2 colour rules, not v1's: needs you = the blue dot (blue means needs you, nothing
  else), running = grey ring, finished = green, failed = red. A parent whose child needs you shows the blue dot on
  its own row too (the lift), so a collapsed group is never silent.
- **Collapsed by default.** Expanded, children are ordinary thread rows one indent deeper (`pl-3`), up to 5 then
  "+N more" (v1 `LAUNCH_GROUP_CHILD_LIMIT = 5`, `launchFold.ts:58`). The child on the open thread's path is always
  shown (`launchFold.ts:337-353`).
- The parent row carries the most urgent state of its children: a child that needs you lifts the parent to Priority
  rank 0, running children to rank 1 (v1 `liftedPriorityRank`, `launchFold.ts:355-364`). Nothing hides: a child
  whose launcher has no row, or live work under a folded launcher, keeps its own row (`launchFold.ts:118-122`).
- A parent and its children move together: a finished parent with finished children goes into the Threads fold as
  one group.
- **One row look everywhere: v1's two-line card row** (owner rule 2026-11-29, unlike t3code's one-line rows and
  unlike v1's `slim` shelf variant). Every thread row in Pinned, Priority, nested children and the Threads fold
  renders the same: line 1 = leading icon, title, status slot / age on the right; line 2 (`mt-0.5 h-4 text-xs
  text-secondary-label`) = project folder name, origin label, archive hint, then right-aligned PR badge and
  remote/device (v1 `SidebarThreadRow.tsx:1423-1450`). Finished rows recede (lighter title, v1 `shouldRecede`)
  but keep both lines. v1's `slim` variant (`SidebarThreadRow.tsx:1015`, `resolveNestedRowVariant`) is not used.

## Motion

Rows that move between sections animate 150 ms ease-out, travel capped at 40 px, at most 40 fading rows per update
(t3code `Sidebar.motion.ts:1-4`; v1 uses the same lifted code). No continuous animation; spinners only where no face
is drawn (structure/70, MOTION rules).

## Where we took what

- From **GOAT v1**: sections and priority ranks, launch fold (child threads under the launcher, summary line,
  dots, 5 + "+N more", lift), settled tail, nested row variants. v1 already solved dispatched threads; t3code has
  no sub-thread view (subagents live in the parent's own surface).
- From **t3code**: the plain section model (pinned / active / working / snoozed / settled) that v1 grew from, the
  settled shelf collapsed by default with a remembered state, and the list motion.
- GOAT 2 simplification: three visible blocks (Pinned, Priority, Threads fold) instead of v1's six shelves.
