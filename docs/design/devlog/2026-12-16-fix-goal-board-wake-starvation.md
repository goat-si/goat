# Board wakes reach long-running turns (Codex /goal, Antigravity, any engine)

## Goal
A [board wake] (a board.wait match or timeout, a routine or urgent board event) reaches a thread while
its current turn is still working, on every engine. Before this change a non-urgent wake waited in
Queued until the run ended. A Codex /goal run, an Antigravity /goal prompt, or any single turn can work
for one to two hours, and the owner saw "Queued (3): Board update" stacked on an Antigravity thread.
Wakes that must wait (Stop hold, usage limit, open request, an engine that cannot steer) keep at most
one queued row per board.

## Baseline & Audit Evidence
Baseline origin/goat2 b53ae30317 (2026-12-16).

- Inferred from code: crates/goat2-host-core/src/core/actor/board_wake.rs:154-160 (b53ae30317) steered
  only urgent wakes. Every other wake was InputMode::Followup in queued_inputs, and queued follow-ups
  start only from an idle actor (switch.rs:380 maybe_start).
- Inferred from code: Codex /goal keeps one GOAT run across goal turns. The engine holds the run when a
  turn completes with the goal active and adopts the next goal turn under the same host turn id
  (crates/goat2-engine-codex/src/engine/actor_notifications.rs:90-115, 217-241). The host's run.turn_id
  is set once at TurnStartResult::Accepted (begin_run.rs:655-705, started.rs:457-494).
- Inferred from code: a steer sent while a Codex run waits between goal turns is held by the engine
  and sent when the next goal turn starts (actor_dispatch.rs:763-779, actor_notifications.rs:105-114).
- Inferred from code: only Codex reports a provider goal (EngineEvent::GoalUpdated). Claude runs
  /goal as one prompt in one turn (crates/goat2-engine-claude/src/engine/inner_control.rs:425-431). The
  ACP engine emits TokenUsage once per turn, at its end (crates/goat2-engine-acp/src/engine/turn.rs:465).
  Reported (owner, 2026-12-16): an Antigravity thread with no goal state stacked three board wakes.
- Inferred from code: the board merges wakes only for the same event (crates/goat2-board/src/wake.rs
  merge_wakes), so each new event on a board added one queued row.

## Decisions
- Owner (2026-12-16, correcting the first, /goal-only plan): every board wake is steered into the
  running turn when nothing holds it, whatever its urgency and whether or not a goal runs.
- (lead) "Nothing holds it": no Stop hold, no open usage limit, no open request, and
  wake_steers_now (a started, unstopped turn on an engine that steers, not a bot thread, no resend
  hold). Bot conversations keep their own board flow (crates/goat2-host-bot board_collab).
- (lead) A wake that had to wait is steered in after the next EngineEvent::ItemCompleted or TokenUsage
  while a run is going (Actor::on_engine). Items finish on every engine during a turn (a tool call, a
  message), and a steer is read only at the next model call, so this delivers as early as a trigger
  on the moment a hold clears would. A retry the engine declines keeps the wake's place in the queue.
- (lead) A board wake steer runs with steering_watch_wake, as PR watch wakes do. An engine
  RefusedUnowned becomes Declined, and the wake goes back to the queue instead of being dropped
  after the board confirmed it.
- (lead) Coalescing: on a non-bot thread, a delivery wake (a board event addressed to the thread)
  that arrives while a delivery wake for the same board is still queued joins that row: no new row,
  the existing input's ack is returned, the board confirms the new wake, and the row is tried as a
  steer at once. One board.read reads every new event of the board. The wake of a parked board.wait
  (matched or timed out) keeps its own row, because its text tells that wait's own outcome. The board
  is read from the wake text, the only board reference a queued entry keeps across a restart.
- Code review (Codex gpt-6.1-terra, two rounds). Round 1 P1: a wait timeout could disappear into a
  queued delivery row. Fixed, wait wakes never join. Round 1 P2: a declined steer plus a new wake made
  two rows. Fixed, a waiting row is joined first. Round 2 P1: a matched wait could join a delivery row.
  Fixed, only deliveries join. The note that a joined row names only its first event is accepted.
  board.read returns every new event, which is the reason a board keeps one row.
- (lead) Msg::BoardWake no longer carries the urgent flag, because steering no longer depends on it.
  The board still records urgency on its events and deliveries.
- (lead) Ratchet: crates/goat2-host-core stays under its line budget by moving the pure
  restart_recovery_helpers module to goat2-host-ports (re-exported at its old path).
- Plan audit: three rounds with Codex gpt-6.1-terra on the first, /goal-only design. The liveness
  findings shaped the retry trigger. The owner's correction then replaced the goal condition.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_goal_board_wake_starvation | board wake lane | board wake steering, retry, coalescing, tests | (filled at PR) |

## Verification Proofs
- Red on base: the 7 new board_actor_wake tests fail with the production files of b53ae30317 (timeouts
  waiting for the steer or the single row); the other 16 pass.
- Green: cargo test -p goat2-host --test board_actor_wake: 23 passed, 3 runs in a row.
(further gates filled at Check)

## Open Gaps
- A steer the engine accepts but the turn ends before reading follows the existing steer rules
  (Codex cancels unread steers and the host requeues them; other engines as for a person's steer).
- A person who cancels a queued board wake row also drops the later deliveries that joined it. The
  events stay on the board and the next board.read returns them.
- A joined row's text names its first event only. The agent reads the rest with board.read.
