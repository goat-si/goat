# Lane goat2_p0_run_lifecycle

Rows from `docs/prd/catchup/P0.md`: line 43 (P0-03.2, GOAT 1 #3444), line 44 (P0-03.3, #3595), line 20
(P0-01.8, #3973). Owns `crates/goat2-host-core/src/core/actor.rs`, `crates/goat2-engine-codex`,
`crates/goat2-host-memory`. Class C4. Traced on origin/goat2 @ 18f046018.

## Verdicts

| Row | GOAT 1 | Verdict |
|---|---|---|
| P0-03.2 | #3444 | DONE 2b40bee6a (squash of goat2_p0_run_lifecycle_memory@022672d2611; fix commits c002ed13b, 06e1b2001, 8eab2321e) |
| P0-03.3 | #3595 | DONE 2b40bee6a for the panic case (fix 1a9b0b290); the root cause of orphaned children (a refused first input in mcp_ops.rs thread_start) is fixed by goat2_p1_delegation_delivery (41e1337e2); the live orphan watchdog is DEFERRED as a P2 safety net (coordinator 2026-12-04), kept on goat2_p0_run_lifecycle_orphan@a761bb7ab, see below |
| P0-01.8 | #3973 | DEFERRED: the engine-side send fence (and restarting a live session whose frozen memory was withdrawn) is the providers lane's (cc-09: goat2_p0_send_gate, goat2_p0_send_gate_withdraw), per the coordinator. The actor half landed in 2b40bee6a (fix commits 202989edf, 9f316230b, f9ef5604d, 022672d26): memory turned off or a ceiling changed after gathering is not sent, and bot standing notes follow the memory switch |

Landed: 2b40bee6a on goat2 (Desk A train 24, 2026-12-04), carrying both review-approved slices. Reporting a delegated child's
failed preparation to its parent (Failed) is being added by goat2_p1_delegation_delivery (P1-01.7, a hook in
on_prepared; GOAT 1 fails the run). Known follow-up handled by the providers lane: the host-wide policy generation also moved on
another thread's ceiling (child launches); their slice adds a per-thread ceiling version (policy_generation_for).

## P0-03.2: a Codex turn that starts late after GOAT settled it

GOAT 2 has no Force Stop button (`apps/web/src/threads/usePersistentComposerStop.ts` `forceStopSupported: false`).
Its equivalent is automatic: a Stop on a turn GOAT owns, started or still queued in Codex, arms the stop grace, and
the Codex driver ends the process when the turn outlives it (`crates/goat2-engine-codex/src/engine.rs` owned stop
path, `on_timer`). So GOAT 1's case (a queued turn Stop settled locally) does not exist on GOAT 2. The one GOAT 2
path where GOAT settles a start and Codex runs the turn later is a turn/start answer that comes after its deadline
(the run ended Unknown). `on_late_turn_start` interrupted that turn with no deadline: if Codex accepted the interrupt
and kept the turn running, nothing ended it, and the thread read idle, so no Stop could reach it.

Fix: each late turn GOAT stopped gets the stop grace (`late_stops`). At the deadline the process is ended if that
turn is running (Codex named it, or reports the thread active with no other turn it named and no GOAT run); a late
turn with no sign of running is checked again a grace later. A late answer that comes while a newer start is out
waits for that start and is stopped if the start did not adopt it. Every completed turn is remembered, so a late
answer for a turn that already ended stops nothing. Foreign turns keep the rule that their stop kills nothing.

Tests (`crates/goat2-engine-codex/tests/engine.rs`): `a_late_turn_that_ignores_its_interrupt_ends_the_process_after_the_stop_grace`
(red on 18f046018), `a_late_turn_that_ends_after_its_interrupt_keeps_the_process`,
`a_late_answer_for_a_turn_that_already_ended_stops_nothing`, `a_late_turn_a_newer_start_does_not_adopt_is_stopped_after_that_start`,
`a_late_turn_codex_never_names_ends_the_process_when_the_thread_stays_active`,
`a_late_turn_that_starts_after_its_first_deadline_is_still_bounded`. 50/50 under CPU load (4 busy loops, 4 cores).
Review: terra xhigh R1 CHANGES (2 P1, 1 P2) fixed, R2 lock-blocked partial (1 P1) fixed, fresh final R2 APPROVE.

## P0-03.3: a thread left preparing with nothing behind it

Startup is covered (`core/settle.rs` Ticks cards left `preparing`; `actor.rs` `settle_interrupted_preparation`
fails them with Retry). While the host runs, two cases leave a card `preparing` for good:

- The preparation task panics: no `Msg::Prepared` ever comes. Fixed here: the task catches the panic in its own task
  (a shutdown abort still drops it) and settles it as a failed preparation with Retry, like any failed preparation.
  Test `a_panicking_preparation_settles_failed_with_retry` (red without the fix). A failed preparation keeps its
  accepted input for a person's Retry and notifies no parent; that is GOAT 2's design for every failed preparation
  (GOAT 1 terminalizes the run instead, RunExecutionService.ts:707-731). A report of a delegated child's failed
  preparation to its parent is being added by goat2_p1_delegation_delivery (P1-01.7): it reports Failed
  to the parent from on_prepared, which the panic path goes through.
- A delegated child whose first input never reached it: `core/mcp_ops.rs` `thread_start` (18f046018 ~4531) creates the
  child (workspace Preparing with isolation=worktree), records `ChildStarted` and registers the wait, then returns
  `internal(..)` when the child's first `ask(.., Msg::Input)` is refused, leaving a child with no input that its
  parent counts as running. Corrected: the archived-bot return there checks `bot_of_thread(child)`, which only matches
  a bot's session thread (bot/registry.rs:402-410), so it never fires for a new child. The root fix (refuse before
  creating where knowable; on a refused first input report the child to its parent as not_started and drop the
  waiter) is goat2_p1_delegation_delivery's, which owns mcp_ops.rs. A live watchdog that settles such a child (failed
  with Retry, child.reported not_started to the parent) was built (branch goat2_p0_run_lifecycle_orphan, a761bb7ab:
  only MCP-delegated worker children that never accepted an input, after the parent's child reservation is released)
  and is DEFERRED: its review found that the settlement races an idempotent thread.start retry taking the reservation
  (mcp_ops.rs existing-child path), and that a same-key replay after settlement sends the first input onto the failed
  workspace with no new parent registration (ChildReported removes it, thread-store fold.rs). Both need changes in
  how mcp_ops.rs admits and replays a child; GOAT 1 records a failed attempt/run per delegation instead
  (Orchestrator.ts:9160-9253). A client cancel or disconnect does not cause this on GOAT 2: rmcp 3.12 runs each
  handler in its own task and GOAT 2 does not read the cancel token.

  Coordinator decision (2026-12-04): goat2_p1_delegation_delivery's 41e1337e2 (with 827c2588b) fixed the root cause
  (a refused first input reports the child to its parent as not_started; thread_start holds the parent's child
  reservation from before it reads the child state until the first input landed, and a keyed replay never sends into
  a child settled not_started). The watchdog is therefore only a P2 safety net, revived only if an orphaned
  preparing child is seen again. Two conditions for reviving it: (1) one hold of the child_reservations mutex across
  the admitting check, a re-read of the card and fold, and the settle (prepared_events Err append), so a replay's
  reserve_child waits until the failure is in the child log; (2) the parent hears of it through
  core/child_preparation.rs (notice / ParentNotice::send, the P1-01.7 hook) or by routing the settle through
  on_prepared, never the branch's own Msg::ChildResult(NotStarted), which writes child.reported.

## P0-01.8: memory paused before the provider send

GOAT 2's pause is `memory_enabled` off or a changed thread ceiling (`goat2-host-memory` `service.rs`
`update_settings`, `set_thread_ceiling`). Two windows in the actor: the per-turn recall reads the policy, awaits
`recall_for_turn` (up to 120 ms) and then sends the `<recalled_memories>` block unchecked; the session-start
`<goat_memory>` block is built before awaits (skills, external MCP servers) that precede `factory.start`. The
actor half (a policy generation in goat2-host-memory, checked right before `start_turn` and `factory.start`) is
the slice goat2_p0_run_lifecycle_memory, red-first for both windows (test memory_turned_off_before_the_send_is_not_sent).
Every turn-off moves the generation, also one that finds memory already off (the host setting and the memory service
are updated separately, so concurrent changes can leave them apart), and the check also requires the service to read
enabled.

The bot's standing notes followed no memory switch: the bot session brief and a bot worker's prefix carried them
whatever memory_enabled or the thread's ceiling said (bot/brief.rs). GOAT 1 reads them only when the memory ceiling is
not none (channelBotNotes.ts:164). Now they are left out unless memory is on and the thread's effective ceiling is not
None, and the actor's pre-send check takes them out of a brief built before a pause (tests
notes_stay_out_of_the_brief_while_memory_is_off_or_the_ceiling_is_none,
a_bot_brief_drops_its_notes_when_memory_is_turned_off_before_the_send). Approved by both coordinators.

DEFERRED: the send itself is queued inside each engine after the actor's check. engine-codex queues
`Command::StartTurn` (`engine.rs` `start_turn` -> `advance_dispatch` -> `send_turn_start`: config/read, then
`turn/start` written by a spawned task) and writes the session's instructions at `thread/start`/`thread/resume`;
engine-claude, engine-acp and engine-sdk have their own queues. A pause in that last window still sends. Closing it
needs a send-time authorization carried through goat2-engine-api into every engine, serialized with the pause; the
coordinator routes it to the providers lane (cc-09).
