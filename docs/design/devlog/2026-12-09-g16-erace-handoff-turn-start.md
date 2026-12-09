# Part 2 G16 provider_handoff execution path and E-RACE turn-start ordering

## Goal
A provider switch's handoff is recorded `ready` only on a turn whose prompt carried the thread's
history, and no message slips past a waiting handoff. For engines that report `TurnStarted`, the
host never keeps a run active for a start that did not run, and a Codex goal resume never leaves an
announced turn unreported or unfinished.

## Baseline & Audit Evidence
Baseline `origin/goat2` 2804afd956 (2026-12-09). Two read-only audits (codex `xai/grok-4.7` xhigh,
one per area), then a check of every finding against the code (inferred from reading, then proven
by tests that fail on base).

Confirmed and fixed:

1. G16 P1. `prepare_turn_handoff` (crates/goat2-host-core/src/core/actor/begin_run_helpers.rs) built
   a `Ready` item after every successful preparation, but attached the context only when the thread's
   effective `contextAwareness` was true, or folded it into the bot brief. The `Ready` item clears
   `fold.pendingHandoff` (crates/goat2-thread-store/src/fold.rs), so the switch's context was lost on
   (a) threads under a ceiling without `contextAwareness` (spawned workers, side chats, forks, remote
   launches, unlinked Slack threads) and (b) bot threads without personal-memory access (organization,
   template or external trust), whose `apply_restricted_brief` has no handoff note.
2. G16 P2. `steer_now` (core/actor/steer.rs) steered a message into the new provider's empty session
   while the handoff waited behind a deferred bare `/compact` turn. That message never got the context.
3. E-RACE host. `refuse_start_gate` (core/host_runs.rs) refused only a `Waiting` gate. When
   `TurnStarted` had already bound the run and the start then ended Declined, Refused or Unknown (the
   Claude wake replay followed by a refused or failed prompt write), `rt.active_run` kept the run
   until `end_unstarted_run` took the fence, so an MCP call could get a `Caller` for a run the log
   records as never started.
4. E-RACE Codex. On a direct goal resume (crates/goat2-engine-codex/src/engine/actor_internal.rs,
   `DirectGoalControlAnswered`), a `turn/started` drained before the `thread/goal/set` answer adopted
   the run's hold and was announced. On a non-active answer the turn was either kept owned and
   unreported (`resumed_turn_id: None`), or, if it had also completed in the drain and been re-held,
   dropped with no `TurnFinished`.

Checked and left unchanged: Claude `interrupt("")` during a start waits on `stop_gate` until
`start_turn` returns, then `begin_run` interrupts the real turn id, and a gate bound while
`stopping` keeps `stopping` (calls need `!stopping`). Codex `complete_goal_control` emits
`TurnStarted` without the `interrupting` check, but a Stop finishes the goal dispatch first, so a
late answer is ignored. Codex `announce` and Claude `report_turn_started` both run once, before turn
content.

## Decisions
- The handoff is the thread's own history, which the previous provider already saw. `contextAwareness`
  guards the person's personal context (composer context records, screen hints), so it no longer gates
  the handoff, which matches v1 `ContextHandoffDelivery`. Bot consolidation needs personal-memory
  access, the same predicate that chooses `apply_brief` over `apply_restricted_brief`; otherwise
  the generic prepend runs before the restricted brief wraps the message.
- While `handoffPending` is set, a steer stays queued for the next turn, which delivers the handoff.
- `refuse_start_gate` unbinds a bound run (active run, slot, screen turn and hints) when it still
  names that run.
- On a non-active goal answer, Codex follows the active branch's rule: an unstarted hold is dropped
  silently, an announced one is released (`TurnFinished`), and an adopted turn is reported.
- crates/goat2-host-core/src stays net negative (-1 line).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part2-g16-erace | Part 2 G16/E-RACE lane | 4 fixes + 5 tests | see the pushed tip (2026-12-09) |

## Verification Proofs
On the branch tip's working tree, fixes stashed, then restored:
- `cargo test -p goat2-host --test provider_handoff_delivery`: 3 failed on base (two "ready handoff
  never reached the engine", one "steered into the empty session"), 3 passed with the fix.
- `cargo test -p goat2-engine-codex --test engine direct_goal_resume_reports_a_turn_adopted...`: failed
  on base (`resumed_turn_id` None), passed with the fix.
- `cargo test -p goat2-host-core --lib late_start_gate_binding_preserves_stopping_run`: failed on base
  ("declined run stayed active"), passed with the fix.
- `cargo test -p goat2-host-core --lib`: 1417 passed, 3 ignored.
- `cargo test -p goat2-host --test provider_switch --test provider_handoff_delivery --test core_behaviour
  --test bot_runtime`: 18, 3, 310, 102 passed.
- `cargo test -p goat2-engine-codex --no-fail-fast`: every target passes except tests/items.rs, where
  `goat_direct_goat_call_extracts_target_and_preserves_screen_and_secret_redaction` and
  `nested_goat_calls_survive_screen_redaction_only_when_route_is_known_non_screen` fail the same way on
  base 2804afd956 (`goat_call` vs `goat_screen_run`); they predate this work and are outside its scope.
- `cargo clippy --no-deps -p goat2-engine-codex -p goat2-host-core -p goat2-host --all-targets -- -D
  warnings`: clean. `cargo check --workspace --all-targets`: ok. `cargo fmt --all --check`: ok.
- `pnpm check:ratchets`: pass (host-core-src-lines lowerable). `node scripts/check-discipline.ts
  2804afd956 HEAD`: 0 findings.
- NOT RUN: `python3 scripts/v1-lift.py --check`. The pinned v1 commit 916b5ccc1b2 is not fetchable from
  this machine's origin ("not our ref"). No touched file is listed in scripts/v1-lift.d or v1-lift.py.
- NOT RUN: the 50-run CPU-load proof (no test here starts a fake child bounded by a deadline), and the
  full workspace `cargo test`.

## Open Gaps
- Residual E-RACE window (90_gaps.md E-RACE): a call from an older turn that arrives within
  `turn_started_hold` before the new turn's `TurnStarted` still counts for the new run. This work
  does not change it.
- ACP, Pi and the SDK helper do not report `TurnStarted` and keep the early publish.
