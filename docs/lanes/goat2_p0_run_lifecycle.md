# Lane goat2_p0_run_lifecycle

Rows from `docs/prd/catchup/P0.md`: line 43 (P0-03.2, GOAT 1 #3444), line 44 (P0-03.3, #3595), line 20
(P0-01.8, #3973). Owns `crates/goat2-host-core/src/core/actor.rs`, `crates/goat2-engine-codex`,
`crates/goat2-host-memory`. Class C4. Traced on origin/goat2 @ 18f046018.

## Verdicts

| Row | GOAT 1 | Verdict |
|---|---|---|
| P0-03.2 | #3444 | IN PROGRESS: defect present (see below) |
| P0-03.3 | #3595 | IN PROGRESS: defect present (see below) |
| P0-01.8 | #3973 | IN PROGRESS: defect present (see below) |

## P0-03.2: a Codex turn that starts late after GOAT settled it

GOAT 2 has no Force Stop button (`apps/web/src/threads/usePersistentComposerStop.ts:102`
`forceStopSupported: false`). Its equivalent is automatic: when a Stop reaches a turn GOAT owns and the turn does
not end within the stop grace, the Codex driver ends the process (`crates/goat2-engine-codex/src/engine.rs`
`stop_deadline`, `on_timer`). A turn Codex starts after its turn/start answer came too late (the run already
ended Unknown) is interrupted by `on_late_turn_start` but had no deadline: if Codex accepted the interrupt and kept
the turn running, nothing ended it. The thread reads idle, so no Stop can reach it; only a later start's guard
noticed it (and then only declined the new message).

Fix: `late_stops` gives each late turn GOAT stopped its own stop grace; a turn still running at the deadline ends
the process with the owned-stop reason; the turn's completion or an idle thread clears it. Foreign turns (not
started by GOAT) keep the rule that their stop kills nothing.

Tests: `a_late_turn_that_ignores_its_interrupt_ends_the_process_after_the_stop_grace` (red before the fix: no
event in 10 s), `a_late_turn_that_ends_after_its_interrupt_keeps_the_process`.

## P0-03.3: a thread left preparing with nothing preparing it

Startup is covered (`core/settle.rs` sends Tick to cards left `preparing`; `actor.rs`
`settle_interrupted_preparation` fails them with Retry). While the host runs, a card stays `preparing` forever when
the preparation task panics (no `Msg::Prepared`), or when the card was created `Preparing` but its first input
never reached the actor: `maybe_start` returns on an empty queue before it looks at the workspace, and nothing
Ticks the actor. One real path is `core/mcp_ops.rs` `thread.start`, which returns early for an archived bot after
it created the child and recorded `ChildStarted`. A client cancel or disconnect does not cause it on GOAT 2: rmcp
3.12 runs each handler in its own task and GOAT 2 does not read the request's cancellation token.

Plan: supervise the preparation task (a panic settles as a failed preparation with Retry); a `preparing` card with
no preparation running starts one even with an empty queue; a periodic host sweep Ticks such cards.

Follow-up for the `mcp_ops.rs` owner: check the archived bot before creating the child.

## P0-01.8: memory paused before the provider send

GOAT 2's pause is `memory_enabled` off or a lowered thread ceiling (`goat2-host-memory` `service.rs`
`update_settings`, `set_thread_ceiling`). The actor reads both before `recall_for_turn(..).await` and then sends
the recalled `<recalled_memories>` block without checking again; the session-start L1 block is built before
awaits that come before the engine starts.

Plan: a policy generation in `goat2-host-memory`, captured with the policy and checked again right before
`start_turn` and before the engine session starts; on a change the memory is dropped from that send.

Residual (needs an engine-api change, all engines): Codex queues `StartTurn` and writes turn/start later, so a
pause in that last window still sends.
