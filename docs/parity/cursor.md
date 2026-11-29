# Agent cursor host API parity

This brief covers the host side of the agent cursor: who decides the cursor's phase and point, how a host call, a cell end, a target end and a turn end change it, how the agent turns it on and off, and how the snapshot reaches drawing surfaces. Drawing (shape, motion, timings) belongs to lane P3-K's `packages/agent-cursor` and is covered here only where a surface rule constrains the host. Scenario traces are proposed semantic projections, not executed replays.

Pinned v1 commit: `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4`. GOAT 2: origin/goat2 `4a5f0e7269d` (includes `1241eeef0a8`). Lane scope: `goat2/docs/lanes/PART3.md:73-82`, `goat2/docs/lanes/PART3.md:219-221`, `goat2/docs/lanes/PART5.md:159-161`.

## Owner decisions (2026-11-29)

These settle the open questions below where they overlap; the mapping rows they touch are expectations for GOAT 2 after the owning lane's change, not its current behaviour.

- setEnabled(false): **follow v1**. It affects only the on-screen helper; GOAT's panels, mirrors and the phone keep showing where the agent acts (P3-K to change).

## Rules

### R1. The host alone publishes cursor state

A guest (cell script) can request a host call but cannot publish cursor state. The publisher's route (thread, target kind, tab) comes only from the host's own target binding; an event whose target has no host route is dropped. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:16`, `apps/server/src/cua/ScreenCursorPublisher.ts:10-20`, `apps/server/src/screenCode/ScreenRunService.ts:225-228`.

### R2. Owner identity, six phases, show and hide events

The owner is `{environmentId, runId, turnId, targetId, generation, sequence}`; a snapshot is `{identity, phase}` with phase one of `moving, acting, thinking, resting, yielded, hidden`. Events are `show` (moving / acting / thinking / resting, optional `pid`, `windowId`, `point`) or `hide` (yielded / hidden with one of seven reasons: idle, capture, human_input, takeover, private, screen_locked, ended). The snapshot itself carries no point. **OBSERVED.** Refs: `packages/contracts/src/computerUseOverlay.ts:20-83`.

### R3. A host call shows thinking

`hostCallStarted` records the call as pending at the owner's current generation and publishes `thinking` with the next sequence. It does nothing for an ended state, a ref whose generation differs from the stored one, or a call id already pending. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:79-98`, `apps/server/src/cua/ScreenCursorPhases.test.ts:15-31`.

### R4. The last settled call of the current generation shows resting

`hostCallSettled` removes the call; it publishes `resting` only when that call belonged to the owner's current generation and no other pending call has that generation. A late settle from an earlier generation publishes nothing. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:100-114`, `apps/server/src/cua/ScreenCursorPhases.test.ts:33-42`.

### R5. Every target call is tracked and always settles

The bridge wraps each target-bound call in `track`, which starts the phase and settles it through `Effect.ensuring`, so a failed or interrupted call still settles. For a batch group only the first member is tracked and holds the target gate, so queued members never start a phase before the group enters the gate. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:116-121`, `apps/server/src/screenCode/ScreenHostBridge.ts:559-576`.

### R6. Switching targets inside one turn bumps the generation

Per turn and target kind the phases remember the active target and its generation. A call on another target whose generation is not above it moves that target to the active generation + 1 and resets its sequence, so A -> B -> A publishes generations 1, 2, 3 and a surface drops late reports from the earlier owner. `generationOf(ref, callKey)` returns the generation stamped on a pending call; the desktop host uses it to stamp the owner it sends with an input's cursor point. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:72-91`, `apps/server/src/screenCode/ScreenRunService.ts:258-263`, `apps/server/src/screenCode/DesktopTargetHost.ts:233-266`, `apps/server/src/cua/ScreenCursorPhases.test.ts:44-67`, `apps/server/src/screenCode/ScreenHostBridge.test.ts:937-997`.

### R7. A cell end settles or ends its targets depending on why it ended

When a cell is cut or discarded, each target it bound either settles (no reason, `unawaited`, `target_permission_denied`: `endCell` settles that cell's pending calls to `resting` and keeps the target for the next cell) or ends (any other reason: `takeover` -> `yielded`, `private` -> `hidden` with reason private, otherwise `hidden` with reason ended). Call keys are `<cellId>\0<callId>`, so only the cut cell's calls are settled. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:123-143`, `apps/server/src/screenCode/ScreenHostBridge.ts:979-994`, `apps/server/src/screenCode/ScreenHostBridge.test.ts:274-316`, `apps/server/src/screenCode/ScreenHostBridge.test.ts:825-873`.

### R8. An ended target stays down for its generation

`ended` clears pending calls, publishes the hide, deletes the target state and records its terminal generation. Any later call at that generation or lower gets a detached ended state and publishes nothing; a ref with a newer generation starts a fresh state at the ref's own generation. Invalidating a target (lost capability, failed reauthorization, takeover, private) calls `ended` with the mapped reason. **OBSERVED.** Refs: `apps/server/src/cua/ScreenCursorPhases.ts:35-70`, `apps/server/src/cua/ScreenCursorPhases.ts:145-159`, `apps/server/src/screenCode/ScreenHostBridge.ts:936-951`, `apps/server/src/screenCode/ScreenHostBridge.test.ts:875-935`.

### R9. A turn end hides every bound target, then forgets the turn

`ScreenRunService.finishTurn` calls the bridge, which ends every target the turn bound (`hidden`, reason ended) and only then calls `ScreenCursorPhases.finishTurn`, which itself just forgets the turn's state without publishing. A failed cell keeps its cursor (resting); the turn end hides each target. **OBSERVED.** Refs: `apps/server/src/screenCode/ScreenRunService.ts:747-786`, `apps/server/src/screenCode/ScreenHostBridge.ts:952-977`, `apps/server/src/cua/ScreenCursorPhases.ts:161-168`, `apps/server/src/screenCode/ScreenRunService.test.ts:38-76`, `apps/server/src/screenCode/ScreenRunService.cellApps.test.ts:201-227`.

### R10. Delivery is serialized per route and never retried

Publications are chained per route (`tab:<thread>\0<tab>` or `app:<thread>`), so a route's events arrive in order across rebinds; a failure is logged and the chain continues. An app-target `show` is enriched with the window's pid and windowId and goes to the computer-use proxy; a tab target gets only `{identity, phase}` through the browser's `cursorState`. **OBSERVED.** Refs: `apps/server/src/screenCode/ScreenRunService.ts:225-257`, `apps/server/src/cua/ScreenCursorPublisher.ts:28-47`, `apps/server/src/screenCode/ScreenRunService.cellApps.test.ts:201-227`.

### R11. Surfaces keep a report only if it is newer and does not revive a hidden cursor

Within one owner and generation a report must have a higher sequence, and a hidden or yielded cursor stays down for the rest of that generation. Another owner takes over only after the current one is down or with a higher generation. A pointer may repeat the exact state it was drawn under. The tab host applies the same rule before forwarding a state and redraws the last pointer under each accepted visible state. **OBSERVED.** Refs: `apps/desktop/src/preview/CursorStateOrdering.ts:16-79`, `apps/web/src/browser/agentCursorOwner.ts:13-30`, `apps/server/src/preview/ServerBrowserScreen.ts:342-362`, `apps/desktop/src/preview/CursorStateOrdering.test.ts:22-36`.

### R12. The point is a fraction on computer use and page coordinates in the browser

On computer use the point is `{fx, fy}` (0 to 1) of the screenshot the agent acted on, and only a `show` carries it. Browser pointers use page coordinates. Preview reports are paced to at most four a second with only the newest value kept, and a positionless phase keeps the last point of the same turn authority. A preview frame carries the cursor state current when it was admitted. **OBSERVED.** Refs: `packages/contracts/src/computerUseOverlay.ts:20-26`, `apps/server/src/cua/agentCursorReports.ts:28-123`, `apps/server/src/preview/DesktopFrames.ts:82-117`, `apps/server/src/cua/agentCursorReports.test.ts:75-115`.

### R13. The cursor tools are driver MCP tools answered by the proxy

When GOAT's helper draws the cursor, the proxy answers `get_agent_cursor_state` and `set_agent_cursor_enabled` itself with `{session, enabled, visible, drawn_by: "goat_helper"}` and never reaches the driver. A non-boolean `enabled` is an error result with `code: invalid_arguments`. `set_agent_cursor_motion` and `set_agent_cursor_theme` change nothing and answer `applied: false`. The driver's tool listing is rewritten to describe these answers; a driver that draws its own cursor gets the tools forwarded. **OBSERVED.** Refs: `apps/server/src/cua/ComputerUseCursorTools.ts:16-130`, `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:84-99`, `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:139-170`, `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:284-300`.

### R14. Turning the cursor off affects only the on-screen helper, for the rest of the control

The cursor starts on and the choice lasts for the control (a fresh helper keeps it). Off turns every `show` sent to the helper into `hide idle`; hides such as a takeover pause still reach the helper, and preview reports keep flowing, so GOAT's live view still shows where the agent acts. On redraws the last shown state without a new generation. `visible` is enabled and the overlay currently showing. **OBSERVED.** Refs: `apps/server/src/cua/agentCursorReports.ts:165-220`, `apps/server/src/cua/ComputerUseCursorTools.ts:29-30`, `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:101-137`.

### R15. A window move_cursor moves only GOAT's cursor and refuses without a screenshot

A `move_cursor` scoped to a window is answered by the proxy: the person's pointer never moves (`pointer_moved: false`), and when no screenshot placed the cursor the answer is an error with `code: screenshot_context_missing` and `effect: refused`. **OBSERVED.** Refs: `apps/server/src/cua/ComputerUseCursorTools.ts:135-231`, `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:211-222`.

### R16. The overlay draws before input and hides before capture

A `hide` must be off screen before the helper forwards the next call, so a capture cannot contain the overlay; a `show` is posted without waiting. A cell's element click is drawn as `acting` at its point under its owner before the driver receives the click. **OBSERVED.** Refs: `packages/contracts/src/computerUseOverlay.ts:1-13`, `apps/server/src/cua/agentCursorReports.ts:186-197`, `apps/server/src/cua/agentCursorReports.test.ts:41-74`, `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:37-82`.

### R17. AgentCursorMark draws nothing when hidden or yielded

The web mark is a pointer-events-none layer positioned with `translate3d`, tagged with `data-phase`; it renders nothing for `hidden` / `yielded`, dims for `resting`, and shows the halo for `thinking`. A pointer with no owner state falls back to a 700 ms active window. **OBSERVED.** Refs: `apps/web/src/components/preview/AgentBrowserCursor.tsx:12`, `apps/web/src/components/preview/AgentBrowserCursor.tsx:61-111`.

### R18. v1 has no cell-level cursor API

The screen target API mentions a cursor only as a text caret, and the cell prelude treats `move_cursor` as an ordinary pointer method; the agent reached cursor state only through the driver tools of R13. **INFERRED** from a repository search that found no `screen.cursor` binding. Refs: `packages/contracts/src/screenTargetApi.ts:102-104`, `apps/server/src/screenCode/ScreenTargetPrelude.ts:204`.

## Existing v1 tests

- Phase port: `apps/server/src/cua/ScreenCursorPhases.test.ts:15-67` (thinking / resting / hidden sequence, late previous-generation settle, `endCell` and A -> B -> A).
- Bridge: `apps/server/src/screenCode/ScreenHostBridge.test.ts:274-316` (stop, takeover, private), `apps/server/src/screenCode/ScreenHostBridge.test.ts:825-873` (failed cell keeps the target), `apps/server/src/screenCode/ScreenHostBridge.test.ts:875-935` (capability and reauthorization hides), `apps/server/src/screenCode/ScreenHostBridge.test.ts:937-997` (batch gate and generation).
- Live cell through the real screen runtime child process: `apps/server/src/screenCode/ScreenRunService.test.ts:38-90`, `apps/server/src/screenCode/ScreenRunService.cellApps.test.ts:201-235`.
- Proxy and overlay: `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:36-300`, `apps/server/src/cua/agentCursorReports.test.ts:25-115`.
- Surface ordering: `apps/desktop/src/preview/CursorStateOrdering.test.ts:22-36`.

No v1 Codex replay fixture or recorded session calls `screen_run` or a cursor tool (search of `apps/server/src/orchestration-v2/testkit/fixtures`), so no cursor scenario can reuse the recorded-Codex path the other parity documents use.

## GOAT 2 mapping

On origin/goat2 the phase port is merged (`goat2/crates/goat2-host/src/cursor/phases.rs:1-8`) and the wire frame is defined (`goat2/crates/goat2-contracts/src/subscribe.rs:989-1000`, `goat2/structure/30_wire.md:60-62`), but nothing in the host constructs `ScreenCursorPhases`, emits `HostFrame::AgentCursor`, or binds `screen.cursor.*`; the host has no `screen_run` yet (`goat2/crates/goat2-contracts/src/screen.rs:180-190` is only the result type). The frame relay, `Host::cursor_phases` and the `subscribe_thread` delivery exist on the unmerged branch `origin/goat2_agent_cursor` at `a068ac6975b` and are not cited as GOAT 2 behaviour here.

| v1 rule | GOAT 2 behaviour | Status |
|---|---|---|
| R1 host-only state | Same rule; a guest can only request a host call and the wire carries only the snapshot: `goat2/crates/goat2-host/src/cursor/mod.rs:1-4`, `goat2/crates/goat2-host/src/cursor/phases.rs:197-208` | same (port); sink-to-frame wiring not yet implemented on goat2 |
| R2 owner, phases, events | Same owner and six phases; every snapshot may carry `point`, `label`, `needsYou`; the hide reason stays host-internal and adds `Disabled`: `goat2/crates/goat2-contracts/src/cursor.rs:14-82`, `goat2/crates/goat2-host/src/cursor/phases.rs:56-77`, `goat2/crates/goat2-contracts/PROVENANCE.md:139` | deliberate difference: point on every surface, `goat2-design/prd-src/part3/cursor.md:145-147`, contract `goat2-design/prd-src/part3/cursor.md:215` |
| R3 thinking | `goat2/crates/goat2-host/src/cursor/phases.rs:290-316`; tests `goat2/crates/goat2-host/src/cursor/phases.rs:823-840`, `goat2/crates/goat2-host/src/cursor/phases.rs:914-934` | same |
| R4 resting | `goat2/crates/goat2-host/src/cursor/phases.rs:318-334`; test `goat2/crates/goat2-host/src/cursor/phases.rs:841-855` | same |
| R5 tracked calls | `track` returns a guard that settles on drop, including a dropped future; a refused duplicate gets an inert guard: `goat2/crates/goat2-host/src/cursor/phases.rs:666-715`; tests `goat2/crates/goat2-host/src/cursor/phases.rs:935-958`, `goat2/crates/goat2-host/src/cursor/phases.rs:1066-1081` | same; batch-group gate not yet implemented (P3-S bridge) |
| R6 generation bump | `goat2/crates/goat2-host/src/cursor/phases.rs:281-316`, `goat2/crates/goat2-host/src/cursor/phases.rs:599-603`; test `goat2/crates/goat2-host/src/cursor/phases.rs:856-889`. GOAT 2 also never publishes a generation below one surfaces already hold (published floor): `goat2/crates/goat2-host/src/cursor/phases.rs:186-189`, `goat2/crates/goat2-host/src/cursor/phases.rs:258-277`, test `goat2/crates/goat2-host/src/cursor/phases.rs:1294-1311` | same plus deliberate difference forced by R14's re-enable bump (code comment; no PRD line); input stamping not yet implemented (P3-U) |
| R7 cell end | `end_cell` and `ended` ported: `goat2/crates/goat2-host/src/cursor/phases.rs:336-385`; test `goat2/crates/goat2-host/src/cursor/phases.rs:890-913` | port same; the reason mapping from a cell cut lives in the bridge, not yet implemented (P3-S) |
| R8 terminal generation | `goat2/crates/goat2-host/src/cursor/phases.rs:239-279`, `goat2/crates/goat2-host/src/cursor/phases.rs:364-385` | same, with the floor above |
| R9 turn end | `finish_turn` only forgets, like v1's port: `goat2/crates/goat2-host/src/cursor/phases.rs:538-550`. GOAT 2 adds `finish_run`, which hides what the run still shows, then forgets it: `goat2/crates/goat2-host/src/cursor/phases.rs:504-536`, test `goat2/crates/goat2-host/src/cursor/phases.rs:1165-1186`; the wire promises a final hidden snapshot when a run or target ends: `goat2/structure/30_wire.md:62` | port same; run-level hide is a deliberate addition (`goat2/structure/30_wire.md:60-62`); the hide-before-forget at turn end is not yet implemented (P3-S) |
| R10 delivery | One ordered queue for every target, delivered outside the lock, a panicking sink loses only its event: `goat2/crates/goat2-host/src/cursor/phases.rs:170-173`, `goat2/crates/goat2-host/src/cursor/phases.rs:717-779`, tests `goat2/crates/goat2-host/src/cursor/phases.rs:973-1065`. One path for tab and app targets, an `agent_cursor` frame per `subscribe_thread` connection, latest-only per target, about 30 frames a second: `goat2/crates/goat2-contracts/src/subscribe.rs:989-1000` | deliberate difference: one route (`goat2-design/prd-src/part3/cursor.md:171`), coalescing (`goat2/structure/30_wire.md:62`); relay not yet implemented on goat2 |
| R11 surface ordering | Lifted unchanged: `goat2/packages/agent-cursor/src/ordering.ts:1-50`; tests `goat2/packages/agent-cursor/test/ordering.test.ts:22-44`; the host checks its own output against it: `goat2/crates/goat2-host/src/cursor/phases.rs:1197-1252` | same |
| R12 point | The host owns a fraction point per target, every event carries it, it survives a hide, and `pointed` is refused for an ended, stale or unknown target: `goat2/crates/goat2-host/src/cursor/phases.rs:99-102`, `goat2/crates/goat2-host/src/cursor/phases.rs:483-502`, tests `goat2/crates/goat2-host/src/cursor/phases.rs:1126-1164`. A reconnect gets each live snapshot after `thread_caught_up`: `goat2/crates/goat2-contracts/src/subscribe.rs:989-995` | deliberate difference: fraction everywhere (`goat2-design/prd-src/part3/cursor.md:147`); pacing 30/s against v1's 4/s; callers of `pointed` not yet implemented (P3-S, P3-U) |
| R13 cursor tools | Become cell API `screen.cursor.state()` / `screen.cursor.setEnabled()`; motion and theme are fixed by the host to `goat.default`: `goat2-design/prd-src/part3/cursor.md:22`, `goat2-design/prd-src/part3/cursor.md:98`. Host side: `goat2/crates/goat2-host/src/cursor/phases.rs:150-155`, `goat2/crates/goat2-host/src/cursor/phases.rs:626-659` | deliberate difference (owner 2026-11-29); cell binding and its answer shape not yet implemented (P3-S) |
| R14 enabled scope | Per run, cleared when the run finishes. Since P3-K's change for the owner decision, off and on toggle only the native on-screen overlay: phases, sequences and generations go on, the WebSocket surfaces (panels, mirrors, phone) keep every phase, and the overlay gets overlay-only events carrying each live target's current snapshot; `visible` still needs a point: `goat2/crates/goat2-host/src/cursor/phases.rs:80-86`, `goat2/crates/goat2-host/src/cursor/phases.rs:403-457`, `goat2/crates/goat2-host/src/cursor/phases.rs:610-617`, tests `goat2/crates/goat2-host/src/cursor/phases.rs:1143-1164`, `goat2/crates/goat2-host/src/cursor/phases.rs:1187-1279` | same as v1 (owner decision 2026-11-29, implemented on goat2 by P3-K); run-scoped clearing is GOAT 2's own (v1 scoped it to one computer-use control); the cell binding that calls it is not yet implemented (P3-S) |
| R15 window move_cursor | Host entry exists (`goat2/crates/goat2-host/src/cursor/phases.rs:639-643`) | not yet implemented (P3-U) |
| R16 draw before input, hide before capture | Hide-before-capture kept; no input delay for the glide: `goat2-design/prd-src/part3/cursor.md:140`, `goat2-design/prd-src/part3/cursor.md:201` | not yet implemented (goat-cu overlay, P3-U) |
| R17 mark rendering | DOM layer lifted with the same hidden / yielded rule, spec-driven look: `goat2/packages/agent-cursor/src/dom/AgentCursor.tsx:1-7`, `goat2/packages/agent-cursor/src/dom/AgentCursor.tsx:68`; the web host client currently ignores `agent_cursor`: `goat2/apps/web/src/host/client.test.ts:19-29` | same rule, deliberate look change (`goat2-design/prd-src/part3/cursor.md:108-141`); panel wiring not yet implemented |
| R18 no cell API | Cell API added | deliberate difference (`goat2-design/prd-src/part3/cursor.md:22`) |

## Trace additions

The cursor needs one new kind; `goat2/crates/goat2-parity/src/trace.rs:46-70` has none.

| Kind | Fields | v1 evidence | GOAT 2 evidence |
|---|---|---|---|
| cursor.snapshot | thread, target, generation, sequence, phase, point? | the `AgentCursorEvent` handed to the publisher (recording publisher, as in `apps/server/src/screenCode/ScreenRunService.test.ts:78-90`) | an `agent_cursor` frame on `subscribe_thread` |
| tool.result (existing) | path `screen.cursor.state` / `screen.cursor.setEnabled` | v1 `get_agent_cursor_state` / `set_agent_cursor_enabled` answer | `screen_run` cell value |

Targets and generations are compared after renaming by first appearance, because GOAT 2's floor and re-enable bump legitimately give different numbers (R6, R14). GOAT 2's wire coalesces to the latest snapshot per tick, so a fast cell's `thinking` may never reach the wire. A process-level comparison therefore asserts that every frame passes the R11 rule, that the last frame per target matches v1's last event, and that terminal hides are present; the exact event sequence is compared only in the unit tables below.

## Parity scenarios

The GOAT 2 runner starts a real `goat2-host` with the fake codex (`goat2/crates/goat2-parity/src/goat2_runner.rs:414-446`); the fake codex can already make real host MCP calls from `goat_mcp_call` records (`goat2/crates/goat2-parity/src/fake_codex.rs:134-177`), which is how a recording would call `screen_run` once the host serves it. Its frame reader drops every frame type it does not know, `agent_cursor` included (`goat2/crates/goat2-parity/src/goat2_runner.rs:326-359`). The v1 runner copies its files into `apps/server/src/orchestration-v2/testkit/<name>/` and runs vitest there (`goat2/crates/goat2-parity/v1-runner/run-v1.sh:36-50`); its unit mode runs a fixed list of two test files (`goat2/crates/goat2-parity/v1-runner/run-v1.sh:15-27`). The PRD names the v1 `ScreenCursorPhases` unit scenarios and the overlay event order as the cursor's parity scenarios: `goat2-design/prd-src/part3/cursor.md:217`.

### cursor_phase_unit_table

- Source: v1 `apps/server/src/cua/ScreenCursorPhases.test.ts:15-67`; GOAT 2 ports `goat2/crates/goat2-host/src/cursor/phases.rs:823-934`.
- Drives: one JSON table of operations (`started`, `settled`, `endCell`, `ended(reason)`, `finishTurn`, `generationOf`) on refs, fed to v1's `ScreenCursorPhases` and to GOAT 2's.
- Expectation: identical event lists `target:generation:sequence:phase`, e.g. `thinking 1, resting 2, thinking 3, hidden 4` and nothing after the end; `a:1, b:2, a:3` for A -> B -> A.
- GOAT 2: in process, not a host process; the cursor port has no wire entry point.
- v1: in process.
- Status: needs-harness-work: a v1 runner test file that imports `../../../cua/ScreenCursorPhases.ts` from the testkit copy, added to the `--unit` list, and a Rust test in `goat2-parity` (or `goat2-host`) reading the same table.

### cursor_surface_ordering_table

- Source: v1 `apps/desktop/src/preview/CursorStateOrdering.test.ts:22-36`; GOAT 2 `goat2/packages/agent-cursor/test/ordering.test.ts:22-44`.
- Drives: a shared table of (previous, next) snapshot pairs through `acceptsCursorState`, `acceptsPointerCursor`, `acceptsLegacyPointer` in both.
- Expectation: identical booleans; a hidden cursor is never revived in its generation.
- GOAT 2 / v1: pure TypeScript, no process.
- Status: needs-harness-work: one vitest that imports v1's module from the export and GOAT 2's from `packages/agent-cursor`.

### cursor_cell_thinking_resting_hidden

- Source: v1 `apps/server/src/screenCode/ScreenRunService.test.ts:38-76`.
- Drives: one `screen_run` cell that binds a tab and observes it, then the turn ends.
- Expectation: `cursor.snapshot` for the tab: `thinking` -> `resting` -> `hidden` (GOAT 2: last frame `hidden`, every frame accepted by R11).
- GOAT 2: a Codex recording with a `goat_mcp_call` to `screen_run`, `agent_cursor` frames captured by the runner.
- v1: `ScreenRunService.layerWithRuntime` with a recording publisher, which spawns the real screen runtime child process.
- Status: blocked on P3-S (`screen_run` and its target binding on the host) and on merging the frame relay from `origin/goat2_agent_cursor`; harness work in both runners (cursor trace kind, frame capture, a v1 screen driver file).

### cursor_failed_cell_keeps_target

- Source: v1 `apps/server/src/screenCode/ScreenRunService.cellApps.test.ts:201-227`, `apps/server/src/screenCode/ScreenHostBridge.test.ts:825-873`.
- Drives: a cell that acts on a target then throws, a second cell on a new binding, then the turn ends.
- Expectation: the failed cell ends `resting` with no hide; the turn end hides both targets.
- GOAT 2 / v1: as above.
- Status: blocked on P3-S; same harness work.

### cursor_stop_takeover_private

- Source: v1 `apps/server/src/screenCode/ScreenHostBridge.test.ts:274-316`.
- Drives: a cell in flight, then Stop (GOAT 2 `ClientFrame::StopThread`, already used by the runner), a takeover, or a target turning private.
- Expectation: Stop -> `hidden`; takeover -> `yielded`; private -> `hidden`; nothing for that target afterwards in its generation.
- GOAT 2: Stop is drivable now; takeover and private need a host path from the surfaces.
- v1: bridge in process.
- Status: blocked on P3-S (cut reasons into `ended`) and on P3-U/P3-B for takeover and private.

### cursor_target_switch_generation

- Source: v1 `apps/server/src/cua/ScreenCursorPhases.test.ts:44-67`, `apps/server/src/screenCode/ScreenHostBridge.test.ts:937-997`.
- Drives: one cell acting on window A, then B, then A.
- Expectation: the second A owner has a generation above B's; surfaces drop any late A report from the first generation.
- Status: blocked on P3-U (window targets); its phase rule is covered by cursor_phase_unit_table now.

### cursor_toggle_cell_api

- Source: v1 `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:84-160`; GOAT 2 `goat2/crates/goat2-host/src/cursor/phases.rs:1102-1196`.
- Drives: `screen.cursor.state()` before any action, an action, `setEnabled(false)`, another action, `setEnabled(true)`, a malformed toggle.
- Expectation, v1: `{enabled: true, visible: false}`, the helper gets `hide idle` while off but previews continue, on redraws in the same generation, malformed toggle is `invalid_arguments`. GOAT 2 (owner decision 2026-11-29: follow v1): off affects only the on-screen helper, and GOAT's panels, mirrors and the phone keep showing where the agent acts; today GOAT 2 instead sends one `hidden` per live target of the run (R13, R14), which changes with P3-K. The malformed-toggle answer is still to be defined.
- GOAT 2: `goat_mcp_call` to `screen_run`, `tool.result` from the cell value, frames captured.
- v1: lease proxy harness (`apps/server/src/cua/ComputerUseLeaseProxy.testkit.ts`) copied into a runner file.
- Status: blocked on P3-S (cell binding); the GOAT 2 expectation applies after P3-K's change.

### cursor_reconnect_replay_and_final_hidden

- Source: GOAT 2 wire rule `goat2/structure/30_wire.md:62`, `goat2/crates/goat2-contracts/src/subscribe.rs:989-995`; v1 analogue only (a preview frame carries the current state, `apps/server/src/preview/DesktopFrames.ts:82-117`).
- Drives: a target left `resting`, socket dropped, `subscribe_thread` again; then the run ends and a third subscription.
- Expectation: after `thread_caught_up` one `agent_cursor` with the latest snapshot; the run end sends `hidden`; the third subscription gets no cursor frame.
- v1: no equivalent transport; source-only.
- Status: blocked on the relay merge and on a host call source (P3-S); harness work to resubscribe inside one scenario.

### cursor_window_move_unplaced

- Source: v1 `apps/server/src/cua/ComputerUseLeaseProxy.cursorTools.test.ts:211-222`.
- Drives: a window `move_cursor` before any screenshot of that window.
- Expectation: an error answer `screenshot_context_missing`, the person's pointer unmoved, no driver call.
- Status: blocked on P3-U.

## Open questions

1. **Settled 2026-11-29, see Owner decisions.** Should `setEnabled(false)` hide the cursor in GOAT's own browser panel, mirrors and phone stream as the host does now, or only on the native overlay as in v1, where the live view kept showing it (`apps/server/src/cua/ComputerUseCursorTools.ts:29-30`)? The PRD line that moves the tool to the cell does not decide this (`goat2-design/prd-src/part3/cursor.md:22`).
2. What does a `screen.cursor.*` call return: v1's `{session, enabled, visible, drawn_by}` shape, or the bare `CursorView` (`goat2/crates/goat2-host/src/cursor/phases.rs:150-155`)? What does a malformed `setEnabled` return?
3. Will the P3-S bridge end every bound target before `finish_turn`, as v1's bridge does (`apps/server/src/screenCode/ScreenHostBridge.ts:952-963`)? GOAT 2's `finish_turn` alone publishes nothing, so a turn end inside a longer run would leave the cursor up until `finish_run`.
4. Can the parity runner read the phase events before the relay coalesces them (a test sink), or must process-level scenarios accept the coalesced frame stream?

NOT RUN: tests, `cargo` builds, servers, the v1 runner, the GOAT 2 runner, installs, model calls. The unmerged `origin/goat2_agent_cursor` branch was read with `git log` and `git diff` only.
