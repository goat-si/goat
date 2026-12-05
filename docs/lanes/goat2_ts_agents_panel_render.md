# Lane goat2_ts_agents_panel_render: the right panel's subagent view (GOAT 1 parity)

Owner bug report 2026-12-05 17:41 KST (desktop Nightly 20261205.1, right sidebar "Agents 4", one subagent open, pager
1/4): header "Kepler 2777s" while the timeline says "Working for 46m 15s"; subtitle "GOAT thread · <latest message>"
(a two-character Korean message); the floating "Scroll to end" pill sits on the last timeline line; header, pager,
open-in-new and composer look cramped and unlike GOAT 1.

Scope: the Agents surface contents (`apps/web/src/agents/AgentDetail.tsx`, `AgentListRow.tsx`, `AgentTranscript.tsx`,
`project.ts`) and the timeline seam's Scroll to end placement. Lane Q1 `goat2_ts_p3_right_sidebar_parity` owns the tab
strip; nothing here touches it. TS only, no Rust.

Refs: GOAT 1 `916b5ccc1b2`; GOAT 2 base `faf517dafa`.

## Where GOAT 1 shows this

GOAT 1 has no subagent detail inside a side panel. Its agents appear in the thread details card's Lineage section
(`apps/web/src/components/chat/ThreadRelationshipsControl.tsx:709-985`), in the mobile Agents sheet
(`apps/mobile/src/features/threads/ThreadAgentsSheet.tsx`, rows `SubagentRow.tsx:43-190`), and in a hover card
(`SubagentTooltipContent.tsx:121-186`). Opening one opens the child thread in the chat (`ChatView.tsx`), whose composer is
replaced by `ProviderSubagentBar` for a provider-native subagent (`ChatView.tsx:1821-1823, 3680-3700`,
`ProviderSubagentBar.tsx:14-82`). GOAT 2's detail view composes those pieces; the audit compares it with them.

## Differences found (GOAT 1 vs GOAT 2 before this lane) and what changed

| # | Piece | GOAT 1 @ 916b5ccc1b2 | GOAT 2 before | Now |
|---|---|---|---|---|
| 1 | Elapsed time | one duration in `formatDuration` form ("46m 17s", `packages/shared/src/orchestrationTiming.ts:34-52`) next to a status word: `SubagentRow.tsx:58-82` (title · status ... elapsed), `SubagentTooltipContent.tsx:153-170`, `ProviderSubagentBar` via `threadExecution.ts:361-378` ("Working 46m 17s") | header printed raw seconds glued to the name ("Kepler 2777s", `AgentDetail.tsx:66-84` `agents.status.elapsedSeconds`); done agents read "3m ago" | header shows the list row's status: dot, status word and the same `formatDuration` label the list row and the timeline use ("Turing · Working 46m 17s"; done: "Completed 3m 2s") |
| 2 | Status words | Working / Waiting / Completed / Failed / Interrupted / Idle (`threadAgentsPresentation.ts:48-66`) | header: "Needs you", "Finished", "Stopped", "Queued", "Status unavailable", relative times; list rows: the GOAT 1 words, untranslated | one set, GOAT 1's words, in all 9 locales (`agents.status.*`); the header's old words and relative-time keys removed |
| 3 | Subtitle | describes the agent: provider · model · effort, branch/folder (`SubagentRow.tsx:105-190`), remote host (`RemoteLineageRow.tsx:58-59`); title is the subagent's title or its spawn prompt (`threadAgentsPresentation.ts:33-39`), never a later message | "GOAT thread · <task>", where task was the latest message: the host records `child.started` again for each `thread.send` and each message typed into the child (`goat2-host-core` `mcp_ops.rs:5018`, `actor.rs:3347`) and `project.ts` kept the last one | the task stays the one the child was started with (`project.ts`); timing stays the current round's, so elapsed matches the child's "Working for". Header: line 2 the task title, line 3 the provider face and "role · provider · model · effort · machine" |
| 4 | Pager | GOAT 1's pagers put the position first, then Previous / Next (`ThreadFindBar.tsx:105-140`: "2/4" `min-w-10 text-xs tabular-nums`, `formatThreadFindCount` `threadFind.ts:23-25`), with a polite live announcement | "‹ 2 / 4 ›", no announcement, open-in-new right against it | "2/4 ‹ ›" with a live "Agent 2 of 4" announcement (9 locales), a divider before open-in-new |
| 5 | Scroll to end | sits above the composer (`ChatView.tsx:3615-3620`, bottom = composer clearance + 4) in the air GOAT 1 keeps above its composer (`TimelineListFooter` h-4 + composer overlay pt-2) | no composer area given to the timeline, so the pill sat 12px up inside the timeline, on its last visible line | a fixed 32px band between the timeline and the composer (`data-agent-scroll-to-end-dock`) holds the pill (`V1ThreadTimeline` `scrollToEndDock`, `ScrollToEndButton docked`). Fixed height on purpose: a band that grew with the pill shrank the timeline and LegendList snapped back to the end (measured) |
| 6 | Provider-native subagent's composer | `ProviderSubagentBar` in the composer's place ("Runs on its own", status) | the panel showed a disabled composer "This subagent has finished" (the main-column view already used the bar) | the panel shows the lifted bar too; the Back button replaces "Open parent" there |
| 7 | Header spacing | ChatHeader-sized controls, two text sizes | one 52px row, name and status crowded | `items-start` header with 28px controls, name line + two muted lines (≈80px) |

Kept as GOAT 2 decisions (not differences to fix here): the panel detail itself (GOAT 1 opens the child in the chat;
GOAT 2's Full View button still does), derived nicknames for untitled agents (`agentTitle.ts`), the app-owned composer
(GOAT 1 also lets you message a child thread).

## Tests (red first)

- `apps/web/src/v1/seam/goat2/agents/AgentDetailRender.browser.test.tsx`: header duration, subtitle, pager, Scroll to
  end. Before the fix all four failed: `expected 'Kepler2777sGOAT thread · Audit the ri…' not to match /\d{3,}s/`,
  `… to contain 'Codex'`, `expected '2 / 4' to be '2/4'`, `expected 566 to be greater than or equal to 607.5`
  (pill top inside the timeline). After: 4/4.
- `apps/web/src/agents/project.test.ts` "keeps the delegated task when a later round re-registers the child": before
  `task: "ㄱㄱ"`, after the delegated task.
- `AgentsPanelUnify.browser.test.tsx` step 6 now expects GOAT 1's provider bar; `AgentsSurface`, `AgentsVirtualList`,
  `nativeAgentDetail` tests follow the new header/pager markup.
- `apps/web/e2e/agents-panel-render.spec.ts` on the dev web build with the fake host scene `?fake=agents-running`
  (`demoWorld.ts` `withRunningSubagents`): a subagent 46m 17s into a round started by "ㄱㄱ". It photographs the detail
  and checks the header, subtitle, pager and the pill's place.

## Not done here

- Remote subagents' machine shows only when the card carries one (`remotePeerLabel`); GOAT 1's branch/folder line is
  not in GOAT 2's agent projection (no workspace on `AgentEntry`).
