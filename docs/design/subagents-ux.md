# Subagents UX (서브에이전트 화면 설계)

> **Owner amendment 2026-12-01 13:16 (Jun):** Subagents open in the right panel while the parent remains in the main view. Full View promotes the selected subagent to the main view. This supersedes the previous opening behavior below.

> **Owner amendment 2026-11-30 (Jun: "GOAT 1의 스펙을 어느정도 따라가라"). This overrides the sections below where they conflict.**
> GOAT 1 is the base; ChatGPT / Antigravity patterns are only added where GOAT 1 has nothing. Source: goat_v1_ref @916b5ccc1b2.
> 1. **Opening a subagent = the normal thread view, not a side-panel tab.** Clicking an agent opens its thread in the main chat column with the same timeline (v1 behaviour). The side-panel tab-per-agent idea (§3) is dropped.
> 2. **Sidebar:** subagents get no sidebar rows; the open one shows beneath its owner row and disappears when you navigate away, with a hover Stop (v1 `sidebar/SidebarOpenSubagent.tsx`, `subagentIndex.ts`).
> 3. **Bottom bar of a provider-native subagent:** v1 `chat/ProviderSubagentBar.tsx` exactly: provider icon + model + effort, live status ticker, "Runs on its own", **Open parent** button. GOAT worker child threads (MCP thread.start) keep the normal composer, because v1 lets you message them.
> 4. **Added from ChatGPT/AG (v1 lacks it):** for a provider-native subagent whose engine supports steering, show a "Message <name>" composer above the bar; otherwise the bar alone, with the one-line reason. `canMessage` + `messageBlockedReason` stay as specced.
> 5. **Parent timeline entry:** v1 `chat/agentSpawnSummary.ts` wording and grouping, hover card = v1 `chat/SubagentTooltipContent.tsx`; child approvals inline in the parent = v1 `chat/ChildThreadApprovals.tsx`. The stacked-icons look from §2 is allowed on top of the v1 wording.
> 6. **Agents list:** v1 mobile `ThreadAgentsSheet.tsx` / `threadAgentsPresentation.ts` / `SubagentRow.tsx` / `SubagentStatusDot.tsx` / `SubagentStopButton.tsx` define the row and grouping; desktop renders the same presentation as a popover/panel list. Working/Completed headings (ChatGPT) are fine if v1 grouping has none.
> 7. Fleet view of subagents stays v1 `fleet/FleetSubagents.tsx`.


Status 2027-01-02: shipped with differences. The list, the agent view with its composer and Full View, the sidebar row and the provider-native bar exist (`apps/web/src/agents/`, `components/sidebar/SidebarOpenSubagent.tsx`, `components/chat/ProviderSubagentBar.tsx`). The right panel has one Agents surface with the selected agent, not one tab per agent (`rightPanel/V1ThreadRightPanel.tsx`), and GOAT 1's background work banner replaced `AgentRunningChip` instead of the composer strip of section 1. Section 0 describes the screens before this work. Owner spec of 2026-11-30, lane P3-A.
Scope: the parent thread timeline, the right panel, the agent view, stop controls. Data model stays `apps/web/src/agents/model.ts` (`AgentEntry`).

Source tags used below: **[ChatGPT]** = ChatGPT/Codex desktop 26.1120.50957 (`/Users/jun/Developer/codex/chatgpt-app-deobf/app/webview/assets/async/<file>:<line>`, beautified), **[AG]** = Antigravity (owner-observed live app + `codex/005_subagents-collab/05_ag_subagent.md`), **[G1]** = GOAT 1 @ `916b5ccc1b2`.

## 0. 왜 지금 나쁜가 (what is wrong today)

- `AgentDetail.tsx` is a `<dl>` of Status / Source / Delegated task / Activity / Final response. That is a copy of ChatGPT's **cloud** subagent fallback (`301018.176349c409.js:175-260`, used only when no transcript exists), not of the local Codex panel, which shows the child's real conversation with a composer (`268819.e1e0e46d0e.js:706-718`, `728869.3fb9466725.js:12058-12151`).
- Row titles are `agent.title || agent.task`, so the delegated prompt (`[CXC-SUBAGENT-SCOPE] This is one bounded delegated task…`) becomes the name. ChatGPT never shows the prompt as the label: label = `displayName` (Codex `Thread.agentNickname`, e.g. "Galileo"), preview = objective stripped of markdown and cut to 60 chars (`268819…:602-603`).
- `AgentTimelineSection` summary prints counters as text ("5 agents · 0 running · 5 done · 12s ▸ Stop all View all 5") plus a progress bar. ChatGPT and GOAT 1 render one sentence row with stacked avatars instead.
- `V1AgentsDetailsSection` ("Lineage" / "Previous agents 5") is an unstyled heading + text button.
- No way to message a child. ChatGPT gates a full composer per child on `canInteract`; Antigravity has "Message subagent".

## 1. 부모 타임라인 진입점 (inline entry in the parent timeline)

Replaces the debug strip and the progress bar. One row per spawn burst, placed where the spawn happened in the turn (not pinned above the composer).

```
[◉◉◉ +2]  Started 5 agents · 3 working                     1m 12s  ⌄
```

- **Stacked icons**: first 3 agents, 16px, -6px overlap, `+N` chip after. Icon = provider glyph for engine-native agents, bot face for GOAT-owned children (keep `AgentAvatar`). [ChatGPT `407859.bb57f12697.js:17650` `slice(0,3)`; G1 `thread-subagent-group.tsx` avatars `-7` overlap + `+N`]
- **Sentence, not counters**. Lead verb by state: "Started N agents" while any run, "Ran N agents" when all ended; trailing status picks one: `N working` / `N need you` (blue dot) / `N failed` (red text) / `N stopped` / `Done`. Up to 3 agents with names are listed by name instead of count ("Galileo, Kepler and Noether finished"). [G1 `apps/web/src/components/chat/agentSpawnSummary.ts:34-60` "Kicked off/Ran N subagents"; ChatGPT `407859…:17634`, `:20499-20532` "{name} started working / finished / failed / stopped"; AG live "Started N subagents"]
- **Elapsed**: one tabular-nums timer for the burst, live while any child runs (1s tick). [G1 `subagent-card-presentation.ts:5-21`; ChatGPT `268819…:1015`]
- **Expand (chevron)**: shows one line per agent: `icon  Name  task title  status  elapsed`. Each line is a link "Open Galileo" that opens that agent's tab in the right panel (section 2). No inline transcript. [ChatGPT `407859…:20531` "Open {displayName} subagent"; AG inline "Open Subagent: <name>"]
- **Child messages in the parent transcript**: when a child reports back (`child.reported`) or the parent sends to a child, render a compact system row: `↳ Message from Galileo` / `Sent message to Galileo`, clickable to the agent tab. [ChatGPT `407859…:17740-17744`; AG "Message from <subagent> (self)"]
- **Auto-expand only on attention**: if a child needs you, the burst row auto-expands and that line shows the blue dot; it collapses again when resolved unless the user opened it. [AG `chatSubagentContentPart.ts` auto-expand on `WaitingForConfirmation`, `05_ag_subagent.md:290-316`]
- 1–3 agents: still the same burst row (keep the expanded state default-open for ≤3). 13+ agents: the row stays one line; expansion lists attention + running first (existing `expandedAgents()` order), "Show all in panel" at the end.

Composer-adjacent strip (optional, slice 6): above the composer while any child runs, a single disclosure row `◉ 3 background agents` with a trailing stop icon; expanded = name + "is working" (shimmer) / "is awaiting instruction" / "is done". [ChatGPT `993845.87872ed7a7.js:4565-4690` `aV`, `:4694-4760` `aX`] This replaces `AgentRunningChip` text ("2 running ↑").

## 2. 오른쪽 패널 (side panel: list + one tab per opened agent)

Uses the existing v1 right panel tab frame (`v1/seam/goat2/rightPanel/V1ThreadRightPanel.tsx`), exactly like side chat tabs (`side-chat:<threadId>`).

- **Agents tab** (`agents`): the list. Title "Agents". Opened from the header Agents button, the burst row's "Show all", or ⌘-click on any agent line. [ChatGPT `312348.a88521c0ee.js:56` tab "Subagents"]
- **One tab per opened agent** (`agent:<key>`): title = agent name, tab icon = agent icon with status dot; closing the tab does not stop the agent. A tab not on screen gets the blue unread dot when that agent finishes or needs you (reuse `sideChatUnread.ts` logic). [AG live "Subagent Conversation" with a tab per opened subagent; ChatGPT `364525.f9f5883b83.js:457` tab thumbnail status]
- **Full View** in the tab menu / top row: opens the child as a full thread (`onOpenThread(childThreadId)`), same as side chat "Open as a full thread". [AG "Full View"; G1 `ProviderSubagentBar.tsx:70` "Open parent" for the way back]

### List layout

Two sections, no filters by default:

```
Working · 3                                   1 needs you
  [icon] Galileo   ● Fix flaky auth test …         1m 04s
  [icon] Kepler      Port Lineage menu to v1 …     0m 41s
Completed · 2
  [icon] Noether     Audit stop paths …            3m ago
  [icon] Hopper    ✕ Read settings schema …        5m ago   (red ✕ = failed)
```

- Section titles "Working · N" and "Completed · N" in tertiary text; Working shows at most 4 rows before "Show more", Completed 10 with pagination. Empty Working = "No running agents" (tertiary, one line). Whole-list empty = "No agents in this thread yet." [ChatGPT `268819…:493-534` Active·count limit 4 / Done·count limit 10, `:504` "No active subagents"; AG live "Working"/"Completed"]
- Working header trailing: "N need you" with the blue dot when >0. [ChatGPT `268819…:629` "{count} waiting"]
- Search / status / origin selects and checkboxes move behind a `⋯` "Filter & select" toggle, shown by default only at 13+ agents (PRD 30-agent case). The default view has none of them.

### Row anatomy (min-h-10, rounded-lg, px-2 py-2, hover bg-surface-secondary) [ChatGPT row `268819…:816`, `:602-660`]

1. **Icon** 24px: provider/model glyph (codex, claude, …) for engine agents, bot face for GOAT children. [G1 `SubagentRow.tsx` ProviderIcon / ProviderInstanceIcon; ChatGPT avatar seeded by id]
2. **Name** (medium, truncate): Codex `Thread.agentNickname` ("Galileo") when present (schema `crates/goat2-engine-codex/schema/codex-0.167.0/ServerNotification.json:4234`), else the bot/role name, else a stable nickname derived from the agent key (deterministic pick from a fixed scientist list, so the same child keeps its name across reloads). Never the prompt.
3. **Task title** (secondary, 1 line): `taskTitle(task)` = drop leading `[TAG]` blocks and scope preambles (regex `^(\s*\[[A-Z0-9_-]+\][^\n]*\n?)+`, plus a leading "This is one bounded delegated task…" sentence), strip markdown, first sentence, cut at 60 chars with "…". Prefer the engine's `title`/`summary` when it is not the prompt. [ChatGPT `268819…:603` `uw(SX(Dh(objective)),60)`]
4. **Model** in the tooltip, not the row: "Uses gpt-5.x · High" (+ role). [ChatGPT `993845…:4707`, `268819…:582`]
5. **Trailing** (xs, tertiary, tabular-nums): running → live elapsed; needs you → blue dot + "Needs you"; done → relative time ("3m ago"); failed → red "Failed"; stopped → "Stopped". [ChatGPT `268819…:645-668`, `301018…:149-174`]

Row click → opens/focuses that agent's tab (section 3). There is no inline detail pane splitting the list 50/50 anymore.

## 3. 에이전트 화면 (agent view = real transcript + composer)

The agent tab body is the child's **conversation**, drawn with the same v1 timeline the main thread uses (`v1/components/chat/MessagesTimeline.tsx` + work-group rows), like `V1SideChatSurface`. [ChatGPT `268819…:706-718` renders `LocalConversationBackgroundAgentTab` = the full conversation component; AG live subagent conversation]

- **Header row**: back-to-list arrow, icon, name, then tertiary trailing `model · effort`. Right side: Stop (while running), `⋯` (Full View, Copy task, Open as thread). [ChatGPT `268819…:562-600`, header `:921`]
- **First item**: the delegated task as a user-style bubble from the parent ("From <parent bot/thread>"), collapsed to 3 lines with "Show more". The raw `[CXC-…]` preamble stays inside the collapsed part.
- **Body**: reasoning, tool/work rows, messages, approvals, exactly as in a thread. Approvals for the child are answerable here.
- **Final response**: is simply the last assistant message of the transcript; no separate "Final response" block. When the transcript cannot be loaded (native history evicted), fall back to one card: task + last summary + "Transcript is not available for this agent" (this is the only place the old Status/Task/Response layout survives). [ChatGPT `301018…:66-90` `chatgpt-subagent-final-response-query` used only for cloud children]
- **Bottom composer "Message Galileo"**: same composer component as the thread, placeholder `Message <name>`.
  - Child running → sends as steer (same path as the main composer's steer; GOAT child = `thread.send` to `childThreadId`; Codex native = turn steer on the child thread).
  - Child idle/done but resumable (GOAT-owned child, or native child whose thread is still loaded) → sends a follow-up turn to the child; the parent gets the new result via `child.reported` as usual.
  - Engine cannot take it → composer shown **disabled** with one line above it, e.g. "Codex finished this agent and can't take new messages. Message the parent instead." / "This agent runs on macbookair; connect to it to message it." / "Agent stopped." [ChatGPT `728869…:12132-12151` `showComposer = canInteract && !readOnly && !writerConflict`, `334265.b2043ff164.js:1312-1318` `canInteract`, `:968` "Can't steer while compacting…"; AG live "Message subagent"; G1 `thread-subagent-group.tsx` remote hint "Runs on <host>. Connect to it…"]
  - Needs a capability bit on `AgentEntry` (e.g. `canMessage: 'steer' | 'followup' | null` + `messageBlockedReason`). Until the host reports it: GOAT children = true, native = false with the reason above.

## 4. 상태 (states)

| State | Dot / icon | Label | Where |
|---|---|---|---|
| running | none; name text shimmer in the composer strip | live elapsed | Working |
| waiting on you | **single blue dot `#0169CC`** (6px, existing `NeedsYouDot`) | "Needs you" | Working, sorted first |
| done | none | relative time ("3m ago") | Completed |
| failed | red ✕ glyph | "Failed" in red | Completed (sorted first in it) |
| stopped / interrupted | none | "Stopped" in tertiary | Completed |
| queued | none | "Queued" | Working, after running |

Rules: one accent only (the blue dot means "your turn" everywhere: row, tab, burst row, composer strip). No green/sky status dots in rows (G1's tone dots are dropped here; done is the quiet default). Failed is the only red. [ChatGPT `301018…:149-174` failed = `text-chart-red`; G1 `SubagentStatusDot.tsx` tones for reference]

### Lifecycle invariant: a provider-native subagent leaves "running" when its child is done (owner 2026-12-11)

A native subagent card is "running" only while its child still works. The status word, the elapsed timer and every live
row of its transcript ("Working for …", "Thinking") follow that one status, so they all stop together.

- **Terminal sources.** The driver ends a native subagent from the agent's own report of the child's end (Codex child
  turn end or collab state, Claude `subagent_update` idle, Grok `subagent_finished`, a failed launch). When the agent
  never reports an end on the wire, the driver reads the child's own record instead: agy 1.5 answers `invoke_subagent`
  at dispatch, has no completed `SubagentState` (only `ALIVE`/`KILLED` in the 1.5.28 binary), and a finished child
  reports with `send_message` and goes idle. GOAT's ACP driver therefore watches each running Antigravity child whose
  session is known: every 5 s it checks the children quiet on the wire for 3 s and completes one when the latest step of
  its `transcript.jsonl` is a `PLANNER_RESPONSE` with `status: DONE` and no tool calls
  (`crates/goat2-engine-acp/src/engine/shared_subagent_idle.rs`, `subagents/idle.rs` `child_idle`). The
  child's `send_message` to its caller (the root session) is the result; else that last answer is. The parent's turn
  ending stays the fallback for a child whose session or record GOAT cannot read.
- **No orphan live rows.** The native transcript (`apps/web/src/agents/AgentTranscript.tsx` `nativeLines`) writes
  `run.finished` for every lifecycle except running and queued, so a completed, failed, stopped or unknown subagent
  never shows "Working for …" or "Thinking" under its last reply
  (`AgentTranscript.browser.test.tsx` "shows live Working and Thinking rows only while the agent runs").
- **An idle child does not hold the parent.** A running subagent blocks the parent turn's idle and transcript-`DONE`
  settlement (`engine/idle.rs`), the fallbacks for an agy prompt that never answers; an idle child left "running"
  therefore also kept such a parent run open. Completing the child re-arms those checks.
- **Never from a stale record.** The record is read off the session lock, so a read counts only if the child showed no
  wire step and received no message since it was picked, in the same turn. A `send_message` that names a still-running
  child (from the parent or a peer) wakes it: its old report is dropped and only a `DONE` line written after the wake
  (at or past the record length taken at the wake) completes it, however long agy takes to start the new work. A
  record whose length cannot be read leaves the child to the turn's end.
- **Reopened when woken.** An agy child the watch completed and the parent wakes again in the same turn reopens like a
  Codex child turn does: running and live again with its old result cleared, then completed again by a later idle
  answer or by the turn's end. The child's report is redacted whole before it is cut to 8,000 UTF-16 units.

## 5. 멈춤 (Stop / Stop all placement)

- **Per agent**: Stop button in the agent tab header while running; row hover shows a small stop icon at the trailing edge (replaces elapsed on hover). Confirm-free; outcome shown inline on the row ("Stopping…", then "Stopped").
- **Stop all**: one icon button with tooltip "Stop all agents in this thread", in two places only: the composer strip trailing action and the Working section header of the Agents tab. Not in the timeline burst row. [ChatGPT `993845…:4633-4641` "Stop all subagents in this chat" as an icon action]
- Stopping the parent follows the existing rule (wait-children stop with the parent, async children continue) and the burst row then reads "N stopped".
- Per-key outcome strings (`key: stopped: …`) are not shown; only a count toast if some could not be stopped ("2 agents could not be stopped (engine doesn't support it)").

## 6. 빼는 것 (drop)

- The "N agents · N running · N done · 12s ▸ Stop all View all N" counter strip and its progress bar (`AgentTimelineSection` summary).
- `AgentDetail`'s `<dl>` (Status / Source / Delegated task / Activity / Final response) as the main view; keep only as the no-transcript fallback card.
- The 50/50 list + detail split inside the Agents surface.
- Header: "Agents N loaded", "N shown of N represented", "history partial", "Native history is incomplete." as body text → one tertiary footer line "Some older agents couldn't be loaded · Retry" only when partial.
- Always-visible Search / Status / From selects, "Select all shown", "Stop selected" (behind `⋯` at 13+ only).
- "Lineage" / "Previous agents N" plain text in the details popover → one styled row "Agents · N  ›" (icon stack + blue dot if any need you) that opens the Agents tab.
- `AgentRunningChip` text "N running ↑" → the composer strip (section 1).
- Raw prompt text anywhere as a title; raw lifecycle words (`interrupted`, `unknown`) as labels.

## 7. 구현 순서 제안 (slices for P3-A)

1. `taskTitle()` + name resolution (nickname → role → derived) + unit tests; rows use them.
2. Burst row in the parent timeline (stacked icons, sentence, elapsed, expand to agent lines) replacing the counter strip.
3. Agents tab list: Working / Completed sections, row anatomy, empty states; filters behind `⋯`.
4. `agent:<key>` right panel tab drawing the child transcript with the v1 timeline (fallback card when unavailable); Full View.
5. "Message <name>" composer with steer / follow-up / disabled-with-reason (`canMessage`).
6. Stop placement + composer strip; Lineage row restyle; remove dropped pieces.

Each slice: light check (typecheck + touched tests) and a Dev app screenshot of the changed surface.
