# Thread actions: settle, auto-settle, snooze (P5-T slice 1)

This is a source-reading specification of v1's settle / unsettle, the per-thread auto-settle switch, the automatic settlement sweep, and snooze / unsnooze with the snooze wake rules, mapped onto GOAT 2's host `thread_actions` module (lane P5-T, slice 1, merged into goat2 at 1241eeef0a8). Scenario expectations are proposed projections of the cited source, not executed replays, except `auto_settle_at_host_start` and `auto_settle_at_host_start_held`, which the GOAT 2 runner executes (see their entry). Pull request settlement (merge / close / keep-PRs), title, archive, delete, fork and search are outside this slice and appear only where they bound a rule.

Pinned v1 commit: `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4` (read-only export of that commit). GOAT 2: origin/goat2 at 4a5f0e7269d (contains 1241eeef0a8). Lane brief: `goat2/docs/lanes/PART5.md:90-100`, P5-D at `goat2/docs/lanes/PART5.md:159-161`. PRD: Part 5 thread actions (private; behaviour statements below are paraphrased). The owner decisions of 2026-11-29 (below) settle the live-question settle, the session after settle and the snooze wake; the other GOAT 2 differences rest on a PRD proposal or on the P5-T code, and the open questions list the ones still undecided.

## Owner decisions (2026-11-29)

These settle the open questions below where they overlap; the mapping rows they touch are expectations for GOAT 2 after the owning lane's change, not its current behaviour.

- Settle with an open engine question or approval: **follow v1**. Refuse with "waiting on an approval or question", and after a settle disconnect the engine session like v1. GOAT 2's withdraw-and-settle and its idle-stop session are to change (P5-T).
- Snooze wake: **follow v1 code**. A snooze wakes only on a failure, not on a finished run; the owner fixes the PRD line.

## Rules

### R1. Commands, fields and events

v1 has six thread commands for this slice: `thread.settle {expectedLatestRunId?, settledAt?}`, `thread.auto-settle {snapshotAt, settledAt?}` (server-only, used by the sweep), `thread.unsettle {reason: user}`, `thread.snooze {snoozedUntil}`, `thread.unsnooze {reason: user}` and `thread.auto-settle.set {enabled}`. Each writes one event carrying the whole thread payload: `thread.settled`, `thread.unsettled`, `thread.snoozed`, `thread.unsnoozed`, `thread.auto-settle-set` (auto-settle emits `thread.settled`). Thread fields: `settledAt`, `settledOverride` (`settled` / `active` / null), `unsettledAt`, `snoozedUntil`, `snoozedAt`, `lastSnoozeWakeAt`, `autoSettleDisabledAt`. **OBSERVED.** Refs: `packages/contracts/src/orchestrationV2.ts:2955-2993`, `apps/server/src/orchestration-v2/Orchestrator.ts:3536-3593`, `apps/server/src/orchestration-v2/Orchestrator.ts:12131-12177`.

### R2. Shared refusals

A deleted thread refuses every thread mutation; an archived thread refuses settle, unsettle, snooze, unsnooze and the auto-settle switch with `Thread <id> is archived.` **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:2592-2598`, `apps/server/src/orchestration-v2/Orchestrator.ts:2709-2727`.

### R3. Settle admission

Settle is refused, in this order, by: a pending request that is not a question answered by message (approvals, sign-in, and live engine questions all block: `Thread <id> is waiting on an approval or question. Answer it before settling.`), a run in `preparing | starting | running | waiting` (`... is still running. Stop it before settling.`), or a queued run that is not automatic (`... has a queued message. Send it or remove it from the queue before settling.`). With `expectedLatestRunId` a different latest run refuses with `The thread received another run before settlement.`, and a runnable (not held) automatic queued run also blocks. When admitted, settle first cancels every pending message-answerable question and every automatic queued run (notification or delegated completion). **OBSERVED.** Refs: `apps/server/src/orchestration-v2/goat/ThreadSettlementAdmission.ts:3-37`, `apps/server/src/orchestration-v2/Orchestrator.ts:2781-2841`, `packages/contracts/src/orchestrationV2.ts:1100-1106`, `apps/server/src/orchestration-v2/QueuedAutomaticSettlement.test.ts:43-183`, `apps/server/src/orchestration-v2/OrchestratorSettlement.testkit.ts:7-22`.

### R4. Settle transition

`settledOverride` becomes `settled`; `settledAt` keeps an earlier value when the thread was already settled and not pinned, else takes `command.settledAt ?? now`. Settle clears `unsettledAt`, the pin (`pinnedAt`, `pinOrderKey`), `activeOrderKey` and the snooze (`snoozedUntil`, `snoozedAt`), turns off limit-recovery auto resume and ends pull request watches. A repeated settle on an unpinned, unsnoozed settled thread keeps `updatedAt` but still emits `thread.settled`. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:3063-3087`.

### R5. Settle side effects

Settle detaches every live provider session with detail `Thread settled.` and releases device sessions. The settlement service, on `thread.settled`, closes the thread's terminals and runs the project's settle script once per `settledAt`, skipping checkouts shared with an unsettled thread (and task lanes whose checkout is shared at all). **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:2884-2900`, `apps/server/src/orchestration-v2/Orchestrator.ts:3710-3767`, `apps/server/src/orchestration-v2/goat/ThreadStopEffects.ts:42-59`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:829-879`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:894-900`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:1489`.

### R6. Unsettle

Unsettle sets `settledOverride: active`, `settledAt: null`, and `unsettledAt: now` (kept, with `updatedAt`, when the override was already `active`). Any non-null override excludes the thread from automatic settlement, so a person's reopen is never undone by the sweep. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:3088-3097`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:166`.

### R7. Snooze admission

`snoozedUntil` must parse and lie in the future (`Thread <id> snooze wake time <t> is not in the future.`); a pending request other than a question refuses (`... has a pending approval and cannot be snoozed.`); a queued non-automatic run refuses (`... has a queued run and cannot be snoozed.`) unless a usage limit holds the queue. An open question and a running turn do not refuse. The client checks the same before sending and words a past preset as "That snooze time has passed. Choose another time." **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:2984-3031`, `packages/client-runtime/src/state/threadSettled.ts:130-154`, `apps/web/src/components/Sidebar.snooze.ts:51-56`.

### R8. Snooze, unsnooze and switch transitions

Snooze writes `snoozedUntil` and `snoozedAt: now` (a re-snooze acknowledges the latest wake even at the same time) and turns off the limit-recovery snooze. Unsnooze clears both and stamps `lastSnoozeWakeAt: now` only when the thread was snoozed; an awake thread keeps `updatedAt`. The switch sets `autoSettleDisabledAt` to its first disable time and clears it on enable; no change keeps `updatedAt`. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:3098-3125`.

### R9. Effective snooze (wake rules)

A thread is shown snoozed only while `snoozedUntil` is in the future and it has not raised its hand since `snoozedAt`: any pending request that is not a question, an approval-style handoff, a question asked after `snoozedAt` (missing or invalid times keep it visible), a pending subagent request, a waiting guest message, or a failure that finished after `snoozedAt` wakes it. A completed run never wakes it. The stored snooze stays, so the thread sleeps again once the hand is down. The timer's expiry is computed by each client from its own clock; v1 writes no event when `snoozedUntil` passes. Server and client use the same rule so agents and the sidebar agree. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:181-213`, `packages/client-runtime/src/state/threadSettled.ts:89-165`, `apps/server/src/orchestration-v2/ThreadSettlementSnooze.test.ts:7-22`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:119-155`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:1543-1565`, `apps/server/src/orchestration-v2/ProjectionSettlement.test.ts:145-147`.

### R10. Answering a question ends the snooze

Answering a live question (`user_input`, node completed) emits `thread.unsnoozed` (both fields null); cancelling the question or deciding an approval leaves the snooze as it was. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:8334-8346`, `apps/server/src/orchestration-v2/OrchestratorSnooze.test.ts:46-147`.

### R11. A message reopens the thread

Every dispatched message clears a non-null `settledOverride` (`settledAt: null`, `unsettledAt: now`, or kept when the override was `active`) with `thread.unsettled`. A message that is not an automatic wake (notification or delegated completion) also clears the snooze with `thread.unsnoozed`, without stamping `lastSnoozeWakeAt`. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:5211-5258`.

### R12. Pin and mark-unread interplay

Pinning brings a settled thread back (`settledOverride: active`, `settledAt: null`, `unsettledAt: now`), ends a snooze and stamps `lastSnoozeWakeAt: now` if it was snoozed. Mark-unread retires an expired snooze into `lastSnoozeWakeAt` so its settlement timer is kept. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:3126-3140`, `apps/server/src/orchestration-v2/goat/PinSettlement.ts:4-12`, `apps/server/src/orchestration-v2/Orchestrator.ts:3166-3181`.

### R13. Automatic settlement candidate

A thread is a candidate only when it is not archived, has no settled override, is not pinned, has auto-settle on, has no pending runtime request, no waiting guest message, no active run, no background work holding completion, no pull request watch, no queued turn start inside the grace window, and is not effectively snoozed (R9). **OBSERVED.** Refs: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:115-137`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:162-179`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:104`.

### R14. Inactivity time and settledAt

Activity is the latest of the user message, run requested, run started and run completed times, else `createdAt`. `lastSnoozeWakeAt` and an expired `snoozedUntil` restart the quiet period. The thread is due when that time is older than `autoSettleAfterDays` days, and it settles with `settledAt` equal to that inactivity time, not the sweep time. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:246-270`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:236-300`.

### R15. Settings and pull request rules

`sidebarAutoSettleAfterDays` defaults to 7 (1 to 90, null = off) and `sidebarAutoSettleOnMerge` to true, both overridable per project; when neither is configured anywhere only provider-native children are swept. A merged (with on-merge) or closed PR settles at the activity time if it ended after the user's last resuming message; an unsynced link blocks; `sidebarAutoSettleKeepPullRequests` keeps PR threads from inactivity settlement. **OBSERVED.** Refs: `packages/contracts/src/settingsAppearance.ts:28-37`, `packages/contracts/src/settings.ts:1258-1276`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:139-160`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:215-262`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:281-317`.

### R16. The sweep's settle re-checks live state

`thread.auto-settle` is refused (`Thread <id> changed before automatic settlement.`) when a settled override exists or the thread's `updatedAt` is newer than the sweep's `snapshotAt`; it is also refused while a queued run may still start within the grace window after the latest run ended. Otherwise it runs `thread.settle` with its full admission (R3) and transition (R4); a refusal is logged and the next sweep looks again. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/Orchestrator.ts:12131-12177`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:503-525`.

### R17. Sweep cadence

The service enqueues a full sweep when its event consumer starts and then every minute; a run reaching a terminal status, a stopped provider session, an ended subagent, PR link changes and similar events trigger a targeted pass for that thread; a settings change or PR refresh triggers an immediate full pass and a merge re-sweeps every candidate; an automation hold pauses all of it. PR lookups are cached for two minutes. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:942-985`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:881-940`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:368-379`, `apps/server/src/orchestration-v2/ThreadSettlementService.ts:60`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:786`.

### R18. Provider-native children settle with their parent

A provider-native subagent thread becomes a candidate once its parent is done and settles with it, without lookups and even when automatic settlement is off. **OBSERVED.** Refs: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:395-405`, `apps/server/src/orchestration-v2/ProjectionSettlement.test.ts:699-703`.

### R19. An agent settling its own thread mid-turn

MCP `thread.organize {action: settle}` called by the thread's own agent while a run is active returns `settlesWhenTurnEnds: true` and settles only after that run completes: not after a failure or interruption, not when a steer was read after the request, not when a non-automatic follow-up runs; automatic follow-ups are waited for (held ones are cancelled by the settle); a PR watch started after the request keeps the thread open; the wait lasts up to 24 hours. Other actions map to the commands of R1. **OBSERVED.** Refs: `packages/contracts/src/agentSurface/entries/thread.ts:884-907`, `apps/server/src/mcp/toolkits/thread/handlers.ts:452-491`, `apps/server/src/orchestration-v2/ThreadManagementService.ts:464`, `apps/server/src/orchestration-v2/ThreadManagementService.ts:1662-1680`, `apps/server/src/orchestration-v2/ThreadSettlementAfterRun.ts:11-144`, `apps/server/src/orchestration-v2/ThreadManagementSettlement.test.ts:80-93`, `apps/server/src/orchestration-v2/ThreadSettlementAfterRun.test.ts:18-70`, `apps/server/src/orchestration-v2/SettlementNewWatch.test.ts:48-49`.

## Existing v1 tests and fixtures

- Admission and transitions: `apps/server/src/orchestration-v2/QueuedAutomaticSettlement.test.ts:43` (notification / delegated / held / manual queued follow-ups), `apps/server/src/orchestration-v2/OrchestratorSettlement.testkit.ts:7` (stale `expectedLatestRunId`), `apps/server/src/orchestration-v2/ThreadManagementSettlement.test.ts:29` (no settle after a later user run).
- Snooze: `apps/server/src/orchestration-v2/OrchestratorSnooze.test.ts:46` (question allowed, approval refused, answer wakes), `apps/server/src/orchestration-v2/ThreadSettlementSnooze.test.ts:7`, `apps/server/src/orchestration-v2/ProjectionSettlement.test.ts:214` (a newer handoff wakes over an older one).
- Sweep: `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:236`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:282` (a snooze wake restarts the quiet period), `apps/server/src/orchestration-v2/ThreadSettlementService.cache-test-cases.ts:222` (unchanged threads settle when the deadline passes), `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:909` (switching off mid-sweep).
- All of these use the Effect test harness, stubbed projections or `TestClock`; none replays a recorded Codex session through settle or snooze. The v1 scenario dispatcher already accepts every command of R1: `apps/server/src/orchestration-v2/testkit/OrchestratorScenario.ts:148-153`.
- Codex recordings usable as turn bodies: `apps/server/src/orchestration-v2/testkit/fixtures/simple/codex_transcript.ndjson:1-32` (one turn), `apps/server/src/orchestration-v2/testkit/fixtures/multi_turn/codex_transcript.ndjson:1-50` (two turns), `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/codex_transcript.ndjson:27-28` (Codex `item/tool/requestUserInput`), `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/codex_transcript.ndjson:49-50` (Codex `commandExecution/requestApproval`).

## GOAT 2 mapping

GOAT 2 stores the same field names on the thread card and writes one `thread.changed` holding only the fields that change, and nothing when none does (`goat2-design/prd-src/part5/thread-actions.md:16`, `goat2-design/prd-src/part5/thread-actions.md:34-38`, `goat2-design/prd-src/part5/thread-actions.md:153-155`, `goat2/crates/goat2-host/src/thread_actions/mod.rs:1-12`). The five UI frames exist in the contract (`goat2/crates/goat2-contracts/src/subscribe.rs:489-536`) but the host answers each with `not_available` (`goat2/crates/goat2-host/src/core/commands.rs:885-897`); today the actions are reachable only in process through `Host::organize` (`goat2/crates/goat2-host/src/thread_actions/mod.rs:340-344`). MCP `thread.organize` is absent from the GOAT 2 host. Provenance rows: `goat2/docs/PROVENANCE.md:1052-1053`.

| v1 rule | GOAT 2 behaviour (path:line) | status |
|---|---|---|
| R1 commands and events | `OrganizeOp` Settle / Unsettle / Snooze / Unsnooze / SetAutoSettle (`goat2/crates/goat2-host/src/thread_actions/mod.rs:29-42`); the sweep's settle is `decide_auto_settle` (`goat2/crates/goat2-host/src/thread_actions/mod.rs:228-268`); each writes one `thread.changed` | deliberate difference in storage: no new event kinds, delta only (PRD `goat2-design/prd-src/part5/thread-actions.md:26`). Frames: not yet implemented |
| R2 refusals | archived refused with v1 wording (`goat2/crates/goat2-host/src/thread_actions/mod.rs:82-85`); a missing thread is `thread_not_found` (`goat2/crates/goat2-host/tests/thread_actions.rs:358-363`) | same |
| R3 settle admission | same order and wording (`goat2/crates/goat2-host/src/thread_actions/rules.rs:193-222`); automatic = a child result or an engine continuation, a parent's `thread.send` counts as explicit (`goat2/crates/goat2-host/src/thread_actions/rules.rs:171-188`); withdrawals and the change commit in one append (`goat2/crates/goat2-host/src/core/actor.rs:2517-2636`). Every open question is withdrawn, including an engine session's live question, which is then cancelled to the engine (`goat2/crates/goat2-host/tests/thread_actions.rs:1054`); v1 refuses a live question | same for wording and order; live-question withdrawal: GOAT 2 to follow v1 and refuse (owner decision 2026-11-29; P5-T to change); `expectedLatestRunId` and the stale-run refusal: not yet implemented (the frame carries it, `OrganizeOp::Settle` does not; `goat2/crates/goat2-contracts/src/subscribe.rs:882`) |
| R4 settle transition | `settle()` (`goat2/crates/goat2-host/src/thread_actions/mod.rs:166-226`) keeps an earlier `settledAt` and clears pin, pin key, snooze and `unsettledAt`; a repeat writes nothing (`goat2/crates/goat2-host/tests/thread_actions.rs:343-349`) | same; GOAT 2 has no `activeOrderKey`, limit recovery or PR watch yet (not applicable) |
| R5 side effects | settling leaves the engine session to its idle stop (`goat2/crates/goat2-host/src/core/actor.rs:2517-2524`); no terminal close, device release or settle script | not yet implemented (settle script: PRD says same, `goat2-design/prd-src/part5/thread-actions.md:103`); keeping the session alive: GOAT 2 to follow v1 and disconnect it (owner decision 2026-11-29; P5-T to change) |
| R6 unsettle | `goat2/crates/goat2-host/src/thread_actions/mod.rs:99-109`; the sweep never overrides it (`goat2/crates/goat2-host/tests/thread_actions.rs:471-478`) | same |
| R7 snooze admission | wording and checks as v1 (`goat2/crates/goat2-host/src/thread_actions/mod.rs:110-136`); a queued child result does not block (`goat2/crates/goat2-host/src/thread_actions/tests.rs:597`) | same; the usage-limit exception is not yet implemented (GOAT 2 has no usage-limit queue hold) |
| R8 transitions | `goat2/crates/goat2-host/src/thread_actions/mod.rs:137-158` | same |
| R9 wake rules | `is_snoozed` over card fields (`goat2/crates/goat2-host/src/thread_actions/rules.rs:66-107`); with two or more open asks a question keeps the thread visible (`goat2/crates/goat2-host/src/thread_actions/rules.rs:86-91`); the timer's expiry is still computed by the screens (`goat2/crates/goat2-host/src/thread_actions/timers.rs:5-9`) | same for approvals, questions and failures; the guest wake has no input before Part 8; the multi-ask rule is a conservative difference written in code only; the host snooze timer (PRD `goat2-design/prd-src/part5/thread-actions.md:91`) is not yet implemented (next slice) |
| R10 answer ends snooze | `goat2/crates/goat2-host/src/core/actor.rs:2490-2509`; test `goat2/crates/goat2-host/tests/thread_actions.rs:865` | same |
| R11 message reopens | `on_input_accepted` in the same append as `input.accepted` (`goat2/crates/goat2-host/src/thread_actions/mod.rs:270-299`, `goat2/crates/goat2-host/src/core/actor.rs:575-589`); test `goat2/crates/goat2-host/tests/thread_actions.rs:767` | same |
| R12 pin / mark-unread | `pin_thread` is wired and uses `pin_change` (`goat2/crates/goat2-host/src/core/commands.rs:574-592`, `goat2/crates/goat2-host/src/thread_actions/mod.rs:301-333`) | pin same; read state is per screen in GOAT 2 and `mark_read` is not available, so the mark-unread rule is not applicable |
| R13 candidate | `is_auto_settlement_candidate` over card fields (`goat2/crates/goat2-host/src/thread_actions/rules.rs:109-135`): a queued or running card status replaces the grace-window check; running children replace background work | same; GOAT 2 adds "a bot's home thread is never auto-settled" (`goat2/crates/goat2-host/src/thread_actions/rules.rs:130-133`) without a PRD line (open question 4); guest and PR watch: not applicable yet |
| R14 inactivity | `resolve_auto_settlement_at` (`goat2/crates/goat2-host/src/thread_actions/rules.rs:137-169`); a card cached before the time fields falls back to `updatedAt` (`goat2/crates/goat2-host/src/thread_actions/rules.rs:142-144`) | same |
| R15 settings and PRs | 7 days as v1's default, set only through `HostOptions` (`goat2/crates/goat2-host/src/core/mod.rs:70-75`, `goat2/crates/goat2-host/src/core/mod.rs:100-104`); the binary exposes no setting or env knob (`goat2/crates/goat2-host/src/server.rs:731-735`); host settings are `not_available` (`goat2/crates/goat2-host/src/core/commands.rs:898-902`) | default same; per-project and global settings: not yet implemented; PR settlement: not yet implemented, it waits for the Part 3 forge link (`goat2/crates/goat2-host/src/thread_actions/rules.rs:139-140`; PRD says same, `goat2-design/prd-src/part5/thread-actions.md:98-100`) |
| R16 sweep re-check | the card cursor (epoch + `appliedSeq`) replaces `updatedAt` vs `snapshotAt`; conditional append, no actor and no log read (`goat2/crates/goat2-host/src/thread_actions/mod.rs:228-268`, `goat2/crates/goat2-host/src/thread_actions/timers.rs:73-119`); tests `goat2/crates/goat2-host/tests/thread_actions.rs:482`, `goat2/crates/goat2-host/tests/thread_actions.rs:819` | same outcome, stricter snapshot |
| R17 cadence | one card-only pass at host start, then every hour; no event-triggered or settings-triggered passes (`goat2/crates/goat2-host/src/thread_actions/timers.rs:1-3`, `goat2/crates/goat2-host/src/thread_actions/timers.rs:19-71`); the startup pass reads no thread log (`goat2/crates/goat2-host/tests/thread_actions.rs:561`) | deliberate difference per PRD proposal (`goat2-design/prd-src/part5/thread-actions.md:104`, `goat2-design/prd-src/part5/thread-actions.md:154`): a thread settles up to an hour after its deadline instead of within a minute; `settledAt` is the same |
| R18 native children | no rule for a child settling with its parent; a parent with running children is held (`goat2/crates/goat2-host/src/thread_actions/rules.rs:126-129`) | not yet implemented (INFERRED: GOAT 2 child threads settle by their own inactivity) |
| R19 own-thread settle | no MCP `thread.organize`; in process, settling a running thread is refused (`goat2/crates/goat2-host/tests/thread_actions.rs:316`) | not yet implemented (PRD says same, `goat2-design/prd-src/part5/thread-actions.md:102`; MCP is lane P5-M, `goat2/docs/lanes/PART5.md:123-132`) |

## Harness work the scenarios share

- **H1 host frames (blocked on lane P5-T slice 2).** `settle_thread`, `unsettle_thread`, `snooze_thread`, `unsnooze_thread` and `set_auto_settle` must reach `Host::organize` instead of `not_available` (`goat2/crates/goat2-host/src/core/commands.rs:885-897`).
- **H2 runner steps.** New `Step` variants for the five actions and `pin` (`goat2/crates/goat2-parity/src/scenario.rs:97-164`), their `ClientFrame` translation (`goat2/crates/goat2-parity/src/goat2_runner.rs:41-130`), and v1 dispatch of the matching commands through the scenario dispatcher (`apps/server/src/orchestration-v2/testkit/OrchestratorScenario.ts:148-153`) from the v1 runner's step translation (`goat2/crates/goat2-parity/v1-runner/ParityScenarios.integration.test.ts:114-118`).
- **H3 trace kinds.** Settle part done (2026-11-29): `thread.state {thread, settled, override, settledAt?}` (`goat2/crates/goat2-parity/src/trace.rs:291-302`). The GOAT 2 mapper folds the settle fields of each `thread.changed` (`settledOverride`, `settledAt`) and emits one `thread.state` per such line (`goat2/crates/goat2-parity/src/goat2_map.rs:434-467`); `settled` is "has a `settledAt`", `override` is `settled`, `active` or `none`, and `settledAt` is a place, never a clock time: `lastActivity` (equal to the latest user input accepted, run started or run finished time in the thread's log, the card's `lastActivityAt`, `goat2/crates/goat2-thread-store/src/fold.rs:119-128`), else `beforeHostStart` or `sinceHostStart` against the runner's wall-clock start of the host that wrote the line (`goat2/crates/goat2-parity/src/goat2_map.rs:229-243`). It is change-driven (no end-of-scenario snapshot), so a scenario proves "stays unsettled" by listing `thread.state` as exhaustive and expecting none. Still proposed: the snooze and auto-settle-switch fields (`snoozed`, `effectiveSnoozed`, `autoSettle`; GOAT 2 from the card and `effective_snoozed`, `goat2/crates/goat2-host/src/thread_actions/mod.rs:335-338`; v1 from the thread shell and `isSnoozed`), the v1 side of `thread.state`, and `action.refused {thread, action, message}` from the command result. Compare state, never event counts (the R1 storage difference).
- **H4 time.** Quiet time done (2026-11-29): `GOAT2_AUTO_SETTLE_AFTER_SECS` is read at host start into `HostOptions::auto_settle_after` (`goat2/crates/goat2-host/src/server.rs:757-761`, lane E2 1d1eaeccb03), and a scenario sets it per host start with `restart_host {autoSettleAfterSecs}`; `restart_host {stop: clean, pauseMs}` stops the host by closing its stdin and lets wall-clock time pass before the next start (`goat2/crates/goat2-parity/src/goat2_runner.rs:1231-1297`). Not done: a knob for the sweep interval (hourly, `goat2/crates/goat2-host/src/thread_actions/timers.rs:25-34`), so only the start pass can be driven. v1's minimum quiet time is one day (`packages/contracts/src/settingsAppearance.ts:28-35`), so the v1 runner needs seeded old event times or `TestClock` around the settlement service.
- **H5 MCP.** MCP steps are not driven by the GOAT 2 runner (`goat2/crates/goat2-parity/src/goat2_runner.rs:551-568`) and the host has no `thread.organize`.

## Parity scenarios

Expectations are **INFERRED** from the cited source. `T` is the thread under test; `thread.state` and `action.refused` are the proposed H3 kinds. Each scenario names its in-process GOAT 2 twin in the `goat2-host` tests; those run under `cargo test -p goat2-host` today but are not part of the parity runner.

### `settle_idle_unsettle`

- Source: `apps/server/src/orchestration-v2/QueuedAutomaticSettlement.test.ts:159-169` (manual settle); turn body `apps/server/src/orchestration-v2/testkit/fixtures/simple/codex_transcript.ndjson:1-32`. GOAT 2 twin `goat2/crates/goat2-host/tests/thread_actions.rs:316`.
- Drives: one user turn to done; settle; settle again; unsettle; settle a missing thread.
- Expect: after settle `thread.state {settled: true, override: settled}`; the second settle succeeds with the same `settledAt`; after unsettle `{settled: false, override: active}`; the missing thread is refused (v1 dispatch error, GOAT 2 `thread_not_found`).
- GOAT 2 runner: blocked on H1, then needs-harness-work (H2, H3). v1 runner: needs-harness-work (H2, H3).

### `settle_refusals_and_withdrawal`

- Source: `apps/server/src/orchestration-v2/goat/ThreadSettlementAdmission.ts:28-35`, `apps/server/src/orchestration-v2/QueuedAutomaticSettlement.test.ts:171-183`; turn bodies `apps/server/src/orchestration-v2/testkit/fixtures/queued_turn/codex_transcript.ndjson:1-50` and `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/codex_transcript.ndjson:27-28`. GOAT 2 twins `goat2/crates/goat2-host/tests/thread_actions.rs:316`, `goat2/crates/goat2-host/tests/thread_actions.rs:1054`, `goat2/crates/goat2-host/src/thread_actions/tests.rs:236`.
- Drives: settle while the turn runs; queue a user message and settle; with a live Codex question open, settle.
- Expect: `action.refused` with the running, then the queued wording. Live question: both refuse with v1's approval-or-question wording (owner decision 2026-11-29: follow v1). Today GOAT 2 refuses with the running wording while the turn is active, but withdraws the question and settles when it is a session question on an idle thread; that changes with P5-T, and until then the GOAT 2 side of this step is expected to fail.
- GOAT 2 runner: blocked on H1; also needs the fake Codex to hold a recorded `requestUserInput` open (INFERRED from its server-request handling, `goat2/crates/goat2-parity/src/fake_codex.rs:378`; to verify). v1 runner: needs-harness-work (H2, H3).

### `snooze_refusals`

- Source: `apps/server/src/orchestration-v2/Orchestrator.ts:2989-3029`; turn bodies `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/codex_transcript.ndjson:49-50` and `apps/server/src/orchestration-v2/testkit/fixtures/queued_turn/codex_transcript.ndjson:1-50`. GOAT 2 twins `goat2/crates/goat2-host/src/thread_actions/tests.rs:327`, `goat2/crates/goat2-host/tests/thread_actions.rs:1128`.
- Drives: snooze to a past time; snooze with an approval open; snooze with a queued user message; snooze with only a queued child result (GOAT 2) or notification (v1).
- Expect: three `action.refused` with v1's wording, then success.
- GOAT 2 runner: blocked on H1. v1 runner: needs-harness-work (H2, H3; the notification needs a seeded `message.updated`, as the cited v1 test does).

### `snooze_wakes_on_approval`

- Source: `apps/server/src/orchestration-v2/ThreadSettlementSnooze.test.ts:7-22`, `packages/client-runtime/src/state/threadSettled.ts:94-116`; turn body `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/codex_transcript.ndjson:49-50`. GOAT 2 twin `goat2/crates/goat2-host/tests/thread_actions.rs:367`.
- Drives: start the turn; snooze one hour ahead while it runs; let the recording open its approval; approve; let the turn finish.
- Expect: `effectiveSnoozed: true`, then `false` with `snoozed: true` (stored) once the approval is open, then `true` again after the approval and completion (a completed run does not wake).
- GOAT 2 runner: blocked on H1; needs the fake to replay an approval round trip (to verify). v1 runner: needs-harness-work (H2, H3).

### `answer_question_ends_snooze`

- Source: `apps/server/src/orchestration-v2/OrchestratorSnooze.test.ts:46-147`; turn body `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/codex_transcript.ndjson:27-28`. GOAT 2 twin `goat2/crates/goat2-host/tests/thread_actions.rs:865`.
- Drives: with the recorded question open, snooze (allowed), then answer it; a second variant declines or cancels it.
- Expect: answered: `snoozed: false`; declined or cancelled: the snooze is unchanged.
- GOAT 2 runner: blocked on H1 (answering already works over `resolve_request`). v1 runner: needs-harness-work (H2, H3; the v1 runner must answer a runtime request).

### `message_unsettles_and_unsnoozes`

- Source: `apps/server/src/orchestration-v2/Orchestrator.ts:5211-5258`; turn body `apps/server/src/orchestration-v2/testkit/fixtures/multi_turn/codex_transcript.ndjson:1-50`. GOAT 2 twins `goat2/crates/goat2-host/tests/thread_actions.rs:767`, `goat2/crates/goat2-host/tests/thread_actions.rs:932`.
- Drives: turn 1; settle; send turn 2; after it, snooze and send a third message (multi_turn records two turns, so the third needs a recording extension or the scenario stops at its acceptance).
- Expect: turn 2's `input.accepted` comes with `{settled: false, override: none}` and a set `unsettledAt`; the third message clears the snooze without a wake stamp. In GOAT 2 the clearing `thread.changed` is in the same append as `input.accepted`.
- GOAT 2 runner: blocked on H1 (send already runs). v1 runner: needs-harness-work (H2, H3).

### `pin_brings_back_settled`

- Source: `apps/server/src/orchestration-v2/Orchestrator.ts:3126-3140`, `apps/server/src/orchestration-v2/goat/PinSettlement.ts:4-12`; turn body as in `settle_idle_unsettle`. GOAT 2 twin `goat2/crates/goat2-host/src/thread_actions/tests.rs:571`.
- Drives: settle, then pin; snooze another thread, then pin it.
- Expect: pinned with `override: active`; the snoozed one pinned, awake, with a wake stamp.
- GOAT 2 runner: blocked on H1 for the settle and snooze set-up (`pin_thread` itself is wired). v1 runner: needs-harness-work (H2, H3).

### `auto_settle_sweep_selects_candidates`

- Source: `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:236-300`, `apps/server/src/orchestration-v2/ThreadSettlementService.cache-test-cases.ts:222`. GOAT 2 twin `goat2/crates/goat2-host/tests/thread_actions.rs:430`.
- Drives: quiet, pinned, auto-off, running, snoozed and person-unsettled threads; one sweep after the quiet time.
- Expect: only the quiet thread settles, with `settledAt` equal to its last activity; the person-unsettled one stays `active`.
- GOAT 2 runner: needs-harness-work (H4 knob, H3; multi-thread scenarios are not driven yet, `goat2/crates/goat2-parity/src/goat2_runner.rs:551-558`) and blocked on H1 for the snooze and switch set-up. v1 runner: needs-harness-work (H4 clock, H3).

### `auto_settle_at_host_start`

- Source: `apps/server/src/orchestration-v2/ThreadSettlementService.ts:977-983` (full sweep when the consumer starts); turn body `apps/server/src/orchestration-v2/testkit/fixtures/simple/codex_transcript.ndjson:1-32`. GOAT 2 twin `goat2/crates/goat2-host/tests/thread_actions.rs:561`.
- Drives (`goat2/crates/goat2-parity/scenarios/auto_settle_at_host_start/scenario.json:1`): one turn to done (the v1 `simple` recording through the fake Codex) under the first host (default quiet time, 7 days); `restart_host {stop: clean, pauseMs: 1500, autoSettleAfterSecs: 1}`; `restart_host {stop: clean, autoSettleAfterSecs: 1}` (the second start pass).
- Expect: `input.accepted`, `run.started`, `run.finished`, `host.restarted`, then `thread.state {settled: true, override: settled, settledAt: lastActivity}` (settled by the start sweep at the start of its quiet time, the run's finish, which the trace places before the restart), then `host.restarted` with no second `thread.state` (the second pass changes nothing).
- Negative twin `auto_settle_at_host_start_held` (`goat2/crates/goat2-parity/scenarios/auto_settle_at_host_start_held/scenario.json:1`): the same turn, then `restart_host {stop: clean, pauseMs: 1500, autoSettleAfterSecs: "off"}` (switched off after the quiet time passed) and `restart_host {stop: clean, autoSettleAfterSecs: 60}` (quiet time not yet passed): two `host.restarted` and no `thread.state`; then `restart_host {stop: clean, autoSettleAfterSecs: 1}` settles it (`thread.state {settled: true, override: settled, settledAt: lastActivity}`), so the two empty results are shown to come from a host whose start sweep runs in time (final review 4b0111c: without that step a host with a slow or missing start sweep passed the twin).
- GOAT 2 runner: **supported** (2026-11-29, goat2 b2822c30b9a with lane E2's knob 1d1eaeccb03): both scenarios passed 3 runs out of 3 each. Shown to fail on two host mutations, reverted: a sweep loop that waits one interval before its first pass (no `thread.state`: "expected 6 events, got 5"), and a sweep that stamps `settledAt` with its own time instead of the inactivity time (`settledAt: sinceHostStart` against the expected `lastActivity`). Harness: after a restart the runner waits for every thread's subscription to catch up and the host to stay quiet for 800 ms before the next step, so the start sweep's line lands before the next `host.restarted`.
- v1 runner: **pending** (needs-harness-work). v1 settles by inactivity only in `ThreadSettlementServiceV2`, which sweeps fully when it starts, then every minute and after a run ends (`apps/server/src/orchestration-v2/ThreadSettlementService.ts:942-985`); the replay harness the v1 runner drives never builds it (`apps/server/src/orchestration-v2/testkit/ProviderReplayHarness.ts:320-730` has no settlement layer; the service's own tests build it over stubbed dependencies and `TestClock`, `apps/server/src/orchestration-v2/ThreadSettlementService.test.ts:626-736`). Its quiet time is one day at least (`packages/contracts/src/settingsAppearance.ts:28-35`), so a wall-clock pause cannot pass it, and the v1 runner drives one restart per scenario (`goat2/crates/goat2-parity/v1-runner/ParityScenarios.integration.test.ts:138`). The loader refuses `stop`, `pauseMs` and `autoSettleAfterSecs` on a scenario whose v1 target is supported (`goat2/crates/goat2-parity/src/scenario.rs:847-873`), and the v1 runner throws on them.

### `own_thread_settle_when_turn_ends`

- Source: `apps/server/src/orchestration-v2/ThreadManagementSettlement.test.ts:80-93`, `apps/server/src/orchestration-v2/ThreadSettlementAfterRun.test.ts:18-70`.
- Drives: the thread's own agent calls `thread.organize {action: settle}` mid-turn; variants: completed, failed, interrupted, a user follow-up, a steer read after the call.
- Expect: `settlesWhenTurnEnds: true`; settled only in the completed variant without a later user input or read steer.
- GOAT 2 runner: blocked (no MCP `thread.organize`, lane P5-M; H5). v1 runner: needs-harness-work (an MCP step plus H3).

### `auto_settle_yields_to_racing_write`

- Source: `apps/server/src/orchestration-v2/Orchestrator.ts:12140-12149`. GOAT 2 twins `goat2/crates/goat2-host/tests/thread_actions.rs:482`, `goat2/crates/goat2-host/tests/thread_actions.rs:819`.
- Drives: a pin or a message landing between the sweep's decision and its commit.
- Expect: the sweep's settle is refused or undone; the person's write wins.
- GOAT 2 runner: blocked: the race needs a store hook the WebSocket cannot reach; keep it as host-test coverage. v1 runner: blocked for the same reason; source-only.

## Open questions

1. **Settled 2026-11-29, see Owner decisions.** GOAT 2 withdraws an engine session's live question when settling an idle thread; v1 refuses with "waiting on an approval or question" because it withdraws only message-answered questions. Keep GOAT 2's behaviour (and record a decision) or match v1?
2. **Settled 2026-11-29, see Owner decisions.** v1 settle detaches the engine session ("Thread settled.") and releases devices; GOAT 2 leaves the session to its idle stop. Deliberate?
3. **Settled 2026-11-29, see Owner decisions.** The PRD's snooze section says a finished run wakes a snooze; v1's code and tests, and GOAT 2, wake only on a failure (`packages/client-runtime/src/state/threadSettled.ts:89-93`). The PRD wording should probably follow the code.
4. GOAT 2 never auto-settles a bot's home thread but has no matching check for a manual settle. Is a manual settle of a bot home thread allowed?
5. Hourly card-only sweep: is up to an hour of delay after the deadline acceptable (v1 settles within a minute and right after a run ends)? Where will the quiet time live (host settings are `not_available`), and can a project still turn it off?
6. `settle_thread.expectedLatestRunId` is in the contract but ignored by the host; does the stale-run refusal arrive with the frame wiring?
7. Should the parity trace compare the stored snooze or the derived effective-snooze view? v1 computes the view on each client; GOAT 2 plans a host timer.

