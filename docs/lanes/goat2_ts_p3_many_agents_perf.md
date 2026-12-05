# Lane goat2_ts_p3_many_agents_perf (Part 3 #4: 30 running subagents)

A thread with 30 running subagents must show their summary and list without slowing the app (web and desktop; mobile out
of scope). TS only (`apps/web`). Class C2 (UI subscriptions), light check. Owner rule 2026-12-05: no owner decisions;
where a choice comes up, do what GOAT 1 does at `916b5ccc1b2` and record it here.

Scope split with Q5 (goat2_ts_web_perf, cc-08, agreed 2026-12-05): Q5 owns the sidebar (row quiet rule, the launch group
in `Goat2SidebarLaunchGroup`, and the global per-card-frame subscribers PreviewSessionStack, AgentScreenCardsToggle,
SpacesChip, ThreadSidebarCards, WorkspaceCardSync) and long-thread timeline cost. This lane owns the thread-scoped cards,
`apps/web/src/agents`, `seam/goat2/agents` and its fixtures, and measures the sidebar launch group for Q5.

## How it is measured

- Fixture `apps/web/src/host/demoPerfSubagents.ts` on the PRD Part 11 world (`withPerfThreads`: 140 cards, 11 running):
  `perf-swarm`, a running thread with 30 running task children (`card.parent`, as task.create makes them, with its
  `child.started` lines and child counts), and `perf-swarm-launcher` with 30 running launched threads (`launchedBy`,
  folded in the sidebar). `streamSwarm` plays what 30 running children send: one finished item per tick (an
  `item.completed` line, then the card frame moving `updatedAt`, `appliedSeq`, `cardSeq`, `latestAnswerExcerpt`),
  30 per second round-robin. `wireFrames` serializes and decodes every frame, as the WebSocket transport does
  (`JSON.parse` per message), so a card's unchanged nested fields are new objects on every frame as with a real host. `finishSwarmThread` ends a child the host's way (`run.finished`, idle card, the parent's
  `child.reported` and child counts).
- Test `apps/web/src/v1/seam/goat2/perf/subagentsScale.browser.test.tsx` (vitest browser project, headless Chromium,
  React dev build with the React Compiler as the browser project runs it) mounts the real `App` with the swarm thread
  open. Per scenario, 5 s of 30 frames per second: React commits and component renders (the DevTools-style commit hook
  `src/test/reactRenderCounter.ts`), React commit time (Profiler `actualDuration` over the app), renders of the thread
  screen (Workspace, ThreadMode, ThreadColumn, timeline rows), long tasks, rAF frame p95 and the share over 25 ms,
  typing latency in the composer (insertText to the next frame, 20 keys), scroll frame rate of the Agents list and the
  sidebar. Plus cold open (mount to "Kicked off 30 agents") and switching to the thread from another one.

Run: `pnpm --filter @goat2/web exec vitest run --project browser --silent=false src/v1/seam/goat2/perf/subagentsScale.browser.test.tsx`
(each scenario prints one `SUBAGENTS_PERF {...}` line; `VITE_GOAT2_PERF_CAUSES=<regex>` also prints the matching wake
causes). Host: cursor (Linux, 4 cores).

## GOAT 1 comparison

- GOAT 1 holds a running thread's shell through streaming ticks: `quietThreadShellAtom` keeps the previous shell while
  `sameApartFromStreaming` (only `updatedAt`, item counts, latest visible message changed, runtime active)
  (`packages/client-runtime/src/state/threadShell.ts:120-147,302-316` @ 916b5ccc1b2). The thread relationships view reads
  its children only through those held shells (`apps/web/src/state/entities.ts:508-536`), and so does the sidebar
  (`apps/web/src/components/Sidebar.tsx:918`, `useQuietThreadShells`). A running child's progress therefore never wakes
  GOAT 1's open thread or sidebar; only a status, request or title change does.
- GOAT 1's subagent summary line is `agentSpawnSummary.ts:16-60` ("Kicked off N agents"), already adapted in
  `AgentTimelineSection.tsx` and the timeline. GOAT 1 has no batched agents projection; GOAT 2's agents projection
  publishes at most once a second (`projectionStore.ts`, P3-A "status batched 1/s").
- What a person sees with 30 running subagents, GOAT 1 next to GOAT 2 (the swarm fixture in the browser test): the details
  panel's lineage lists 6 children then "Show N more" in both (`THREAD_LINEAGE_INITIAL_COUNT = 6`,
  `ThreadRelationshipsControl.tsx:108`; GOAT 2 `V1AgentsDetailsSection.tsx:43`); the timeline summary reads "Kicked off 30
  agents · 30 working" with three avatars and "+27" in both; GOAT 1 renders its relationship rows without virtualization,
  GOAT 2's Agents tab is a virtual list (19 of 30 rows mounted at 1440x900, scroll 60 fps in the test) and the expanded
  summary list virtualizes above 12 rows (`AgentTimelineSection.tsx`, P3-A).
- GOAT 1's `ChatView` reads only narrow draft fields (runtime and interaction mode, attachments;
  `ChatView.tsx:564-583`), so typing does not re-render its timeline.

## Results (same test, before = goat2 `cf70b53da8`)

| Scenario (5 s, 30 card frames/s) | commits | renders | React ms | thread-screen renders | other |
|---|---|---|---|---|---|
| thread view | 524 → 301 | 35,235 → 3,585 | 1,313 → 249 | 775 → 25 | |
| typing while streaming | 582 → 370 | 36,929 → 6,140 | 1,271 → 390 | 846 → 116 | typing p95 23.6 → 15.0 ms |
| Agents tab open | 550 → 352 | 55,561 → 4,619 | 1,417 → 299 | 770 → 25 | scroll 60 → 60 fps |
| sidebar group closed | 290 → 290 | 4,236 → 4,236 | 337 → 341 | 0 → 0 | Q5's slice |
| sidebar group open | 384 → 413 | 15,137 → 15,131 | 1,059 → 1,068 | 0 → 0 | Q5's slice |

Cold open 634-665 ms and switch 182-184 ms (19-20 commits, 1,940 renders) did not change. Long tasks were 0 and frame
p95 16.7 ms in every scenario on this 4-core VM, before and after: the cost is React work per frame, which grows with
screen size and machine load.

### Slice 1: thread-scoped cards hold a running child's streaming tick (CONFIRMED, FIXED)

Cause: `threadScopedCardsEqual` (PERF-P0-05) counted every change of a child or launched thread of the open thread, so
each of the 30 children's frames re-rendered ThreadMode, ThreadColumn, the timeline, the details control and the inline
agent rows (`ThreadMode` woke 151 times in 5 s). Fix (`apps/web/src/threads/threadScopedCards.ts`): GOAT 1's quiet rule.
A running child's or launched thread's change that moves only `updatedAt`, `appliedSeq`, `cardSeq` and
`latestAnswerExcerpt` keeps the map; its status, run, needs-you, title or archive change, its first answer (GOAT 1: item
count 0 → >0) and any change of the open thread, a side chat or a named thread still count at once. The agents summary
and Agents tab read live cards through the agents projection, so they still update (at most once a second).

Nested fields (`engine`, `parent`, `children`, `launchedBy`, ...) compare by value: each real frame is decoded on its own,
so an `Object.is` comparison never held a real child's tick (light check P2: the first cut measured 775 thread-screen
renders with decoded frames, no gain; the perf test now decodes every frame).

Choice recorded (GOAT 1): held indefinitely while the child runs, no periodic refresh, as `quietThreadShellAtom`. What a
person sees: the composer banner and the details panel order running children by `updatedAt`; that order now moves when
a child's status changes, as GOAT 1's held shells do.

Red-first: `threadScopedCards.test.ts` "keeps the map through a running child's or launched thread's streaming tick"
and "keeps the map through a streaming tick decoded from its own frame" fail on cf70b53da8 (the second also on the first
cut b80844f9e2); the scale test's thread view and Agents tab scenarios fail there (775 and 770 thread-screen renders
against a budget of 60) and pass after. "a child that finishes still shows on the thread screen" checks the timeline
goes from "Waiting on 30 subagents"/"30 working" to 29 and passes before and after (it runs last, so every other
scenario has 30 running children).

Light check (gpt-6.1-terra xhigh) on b80844f9e2: APPROVE, P2 decoded frames (fixed as above), P3 the finish test ran
before the typing and Agents scenarios (moved last).

### Slice 2: typing and agents publishes no longer repaint the timeline (CONFIRMED, FIXED)

After slice 1, two things still woke the thread screen. (a) Each agents publish (at most 1/s while children run)
re-rendered ThreadMode, which reads only the agent count and the open native agent. (b) Every keystroke re-rendered
ThreadColumn (it holds the draft), which handed V1ThreadTimeline new closures (`onSetComposerDraft`,
`onOpenAgentsPanel`, `history`, `onRetryWorkspacePreparation`, `onSkipSetup`, `onCancelSetup`), so MessagesTimeline
and every LegendList row re-rendered (about 110 renders per key). An agents publish also rebuilt the conversation-link
context every row reads.

Fix: `useAgentsSelect` (`apps/web/src/agents/useAgents.ts`) and ThreadMode selecting `{ total, complete, nativeAgent }`;
`V1ThreadTimeline` (`apps/web/src/v1/seam/goat2/timeline/V1ThreadTimeline.tsx`) becomes a thin wrapper: the event
callbacks it only calls go down as stable trampolines to the latest ones (`rowsFilter` and other render-time props are
compared as before), `history`/`parentThreadLink`/`forkedFromLink`/`setupWorkspace` compare by fields, the body is
`React.memo`, and the subagent list goes through the conversation-link context in the wrapper (read by link and
lifecycle rows only). GOAT 1: `ChatView` reads only narrow draft fields (`ChatView.tsx:564-583` @ 916b5ccc1b2), so typing
never reaches its timeline.

| Scenario (same test, before = goat2 `de5ad65c4b`) | renders | React ms | ThreadMode | timeline renders | typing p50 |
|---|---|---|---|---|---|
| thread view | 3,581 → 2,821 | 241 → 206 | 5 → 0 | 20 → 0 | |
| typing while streaming (20 keys) | 6,130 → 3,946 | 400 → 276 | 5 → 0 | 112 → 8 | 11.5 → 6.6 ms |
| Agents tab open | 4,622 → 3,709 | 296 → 260 | 5 → 0 | 20 → 0 | |

Typing p95 over 20 keys is noisy on this VM (15.0 to 20.2 ms across runs, before and after). The 8 timeline renders left
while typing are two repaints per burst from the timeline's own subscriptions (the main composer, the checkpoint list),
none per key. Red-first: the scale test's "ThreadMode renders" (5 > 1) and "timeline renders while typing 20 keys"
(112 > 8) fail on de5ad65c4b and pass after.

Not changed (measured): the Agents list re-renders its mounted rows on each 1 s publish, but in a streaming swarm every
row's entry changes each second (time, summary), so memoizing rows would save nothing here. The sidebar launch group is
Q5's slice.

## Checks

See the LANDED report for the commands run at the landing head. NOT RUN: macOS (Electron) frame timing, production React.
