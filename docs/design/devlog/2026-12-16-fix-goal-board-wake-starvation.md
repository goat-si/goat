# Board wakes during an active Codex /goal

## Goal
A `[board wake]` (a `board.wait` match or timeout, a routine or answer wake, or an urgent wake that
could not steer when it arrived) reaches a thread whose Codex `/goal` is running while that goal
works. Before this change it waited in the queue until the goal ended or paused, which can be hours.
Normal threads, Stop holds, usage-limit holds and open requests keep their behavior.

## Baseline & Audit Evidence
Baseline `origin/goat2` b53ae30317 (2026-12-16).

- Inferred from code: `crates/goat2-host-core/src/core/actor/board_wake.rs:154-160` steers only
  `urgent` wakes; every other wake is `InputMode::Followup` in `queued_inputs`.
- Inferred from code: Codex `/goal` keeps one GOAT run across goal turns. The engine holds the run
  when a turn completes with the goal active and adopts the next goal turn under the same host turn
  id (`crates/goat2-engine-codex/src/engine/actor_notifications.rs:90-115, 217-241`). The host's
  `run.turn_id` is set once at `TurnStartResult::Accepted` (`begin_run.rs:655-705`,
  `started.rs:457-494`) and is not cleared between goal turns. Queued follow-ups start only from an
  idle actor (`switch.rs:380` `maybe_start`), so they wait for the goal to end.
- Inferred from code: a steer sent while the run waits between goal turns is held by the engine and
  sent when the next goal turn starts (`actor_dispatch.rs:763-779`, `actor_notifications.rs:105-114`;
  `steer_start_wait` 10 s, `goal_continuation_grace` 5 s). No test covered it before this change.
- Inferred from code: only the Codex engine reports a provider goal (`EngineEvent::GoalUpdated`).
  Claude runs `/goal` as one prompt in one turn
  (`crates/goat2-engine-claude/src/engine/inner_control.rs:425-431`), so it behaves as any long
  turn. The Antigravity `goat_goal_*` names are GOAT tools, and ACP has no native goal loop.
- Observed (openai/codex main, `codex-rs/ext/goal/src`): `thread/goal/updated` follows goal
  accounting on tool finish, turn stop and turn abort, but not after every tool outcome or a
  zero-delta accounting, so it cannot serve as the retry signal.

## Decisions
- (lead, audited) A board wake steers into the running turn when nothing holds it (no Stop hold, no
  open usage limit, no open request, a started and steerable turn on a non-bot thread) and it is
  urgent or the thread's provider goal is `Active` (`goat2_host_ports::thread_rules::board_wake_steers`).
  On a normal thread a non-urgent wake still waits for the turn to end.
- (lead, audited) Wakes still queued (they arrived before the goal went active, behind an open
  request, or the engine declined them) are retried on each `EngineEvent::TokenUsage` of the
  current run's turn. The Codex engine sends one per model call of the live goal turn
  (`actor_notifications.rs:621-630`), and a steer is read only at the next model call, so this
  retry delivers as early as a retry when the hold clears would. A declined retry keeps the
  wake's place in the queue.
- (lead) A board wake steer runs with `steering_watch_wake`, as PR watch wakes do: an engine
  `RefusedUnowned` becomes `Declined`, and the wake goes back to the queue instead of being dropped
  after the board confirmed it.
- Plan audit: three rounds with Codex gpt-6.1-terra. Round 1 raised actor await (withdrawn in round
  2) and missing tests (added). Rounds 2 and 3 raised liveness. The retry signal moved from
  `GoalUpdated` to current-turn `TokenUsage`. The request for an extra hold-clear trigger was
  rebutted for the reason above.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_goal_board_wake_starvation | goal board-wake lane | host-ports rule, host-core board wake, tests | (filled at PR) |

## Verification Proofs
(filled at Check)

## Open Gaps
- Claude `/goal` is one long turn with no goal state on the card. A non-urgent board wake waits for
  that turn to end, as on any long turn. Next step, if needed: mark a Claude `/goal` run on the
  card.
- A steer awaited inside the thread actor delays the actor's next message until the engine answers.
  This applies to every steer path today. For a board wake retry, the turn is live, so the engine
  answers at once.
