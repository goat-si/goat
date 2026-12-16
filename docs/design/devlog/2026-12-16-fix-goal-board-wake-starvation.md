# Board wakes during long runs: one queued row per board, steer only urgent wakes and goal runs

## Goal
A board wake never piles up as "Queued (3): Board update" rows. A /goal run (Codex, or a person's
/goal prompt on any engine) gets board wakes while it works instead of only when it ends. A normal
working turn is not interrupted by routine board updates: they wait for the turn to end. Urgent
wakes still go in at once. Holds (Stop, usage limit, open request) are never bypassed.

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
- Owner (2026-12-16, final, "Option 1"): after reviewing Antigravity's own swarm (working turns are not
  interrupted and an unread board wakes the agent once at the turn end), and earlier ACP regressions
  where forced steers folded replies and mixed topics, the owner chose this contract.
  1. One queued row per board for delivery wakes. An urgent wake makes the row urgent. A board.wait
     wake (matched or timed out) keeps its own row.
  2. An urgent wake steers into a running turn when nothing holds it, and is retried later if it
     was held or deferred.
  3. A routine wake steers only into a goal run. In a normal turn it waits in the queue for the turn
     to end, and an idle thread starts a run as before.
  4. A mid-turn "unread board" hint is added only if a channel exists that touches neither tool
     output schemas nor the timeline.
- Superseded: an earlier version of this branch (0de829e782..c1744ebf27) steered every wake into any
  running turn, as the owner asked first. The owner then reversed that for normal turns.
- (lead) "Nothing holds it": no Stop hold, no open usage limit, no open request, and wake_steers_now
  (a started, unstopped turn on an engine that steers, not a bot thread, no resend hold).
- (lead) A goal run is a card with a busy provider goal (Codex, goal_busy) or a running run that
  carries a person's own "/goal <objective>" or "/goal resume" (thread_rules::starts_goal: source
  User, person-authored, recorded when the input joins the run). This covers an Antigravity or Claude
  /goal prompt with no provider goal state. Coordinator (2026-12-16): a live Antigravity agent
  entered /goal from "/goal" text inside an untrusted child report. Report, child, system and
  other-thread inputs therefore never count here (unit test, and an integration test for a child
  whose task text is "/goal ...").
- (lead) Retry: after each EngineEvent::ItemCompleted or TokenUsage while a run is going
  (Actor::on_engine), queued board wakes that may steer (urgent rows, or every row in a goal run) go
  in when nothing holds them. Urgency of a queued row is kept in the actor (urgent_wakes) and
  is not kept across a restart. After a restart no run is going, so the queue starts a run anyway.
- (lead) A board wake steer runs with steering_watch_wake, as PR watch wakes do: an engine
  RefusedUnowned becomes Declined, and the wake goes back to the queue instead of being dropped
  after the board confirmed it.
- (lead) Coalescing reads the board from the delivery wake text ("Board <id> has event ..."), the only
  board reference a queued entry keeps across a restart (goat2_board::wake::wake_joins). Bot
  conversations keep their own board flow and never join rows.
- (lead) Mid-turn hint: not added. The existing ways to reach a running turn are a steered input
  (a timeline row, as remote reports use) or the agent's own board.read. No host channel annotates
  tool results without changing MCP response shapes. Routine updates therefore wait for the turn
  end, and the agent can still call board.read at any time.
- (lead) Ratchet: goat2-host-core stays under its line budget by moving the pure
  restart_recovery_helpers module to goat2-host-ports (re-exported at its old path).
- Reviews: Codex gpt-6.1-terra audited the first plan (3 rounds) and reviewed the first
  implementation (2 rounds: wait wakes must keep their own row, and a declined steer must not add a
  second row; both kept here).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_goal_board_wake_starvation | board wake lane | board wake steering, retry, coalescing, tests | (filled at PR) |

## Verification Proofs
On c36c8f991e (code identical to 3354ab27f7; the later commit adds devlog notes), observed 2026-12-16:
- Red on base: with the production files of the merge base 56bd48cd95 and the new tests,
  cargo test -p goat2-host --test board_actor_wake fails 9 of 26: routine wakes wait in one row per
  board, both goal-run cases (Codex goal and a person's /goal turn), the urgent row upgrade, the
  open-request, Stop-hold, decline, unowned-retry and no-steer cases.
  an_urgent_board_wake_steers_into_a_normal_turn also passes on base, because urgent fast-path
  steering already existed there. a_goal_command_from_another_thread_does_not_make_a_goal_run is a
  guard added later.
- cargo test -p goat2-host --test board_actor_wake: 27 passed (3 runs in a row).
- cargo test -p goat2-host --test core_behaviour 360, bot_runtime 113, board_bot_collab 11, board_mcp
  9, board_cycle08 4 (4 ignored), prd_part2_queue_goals_precompact 3: all passed.
- cargo test -p goat2-engine-codex (all targets, goal suite included), -p goat2-host-core --lib 633,
  -p goat2-host-ports 371+1, -p goat2-board: all passed.
- cargo fmt --all --check exit 0. cargo clippy -p goat2-board -p goat2-host-ports -p goat2-host-core
  -p goat2-host -p goat2-engine-codex --all-targets -- -D warnings exit 0.
- node scripts/check-discipline.ts origin/goat2 HEAD: 0 findings. node scripts/check-ratchets.ts exit
  0, host-core-src-lines 91468 / 91495.
- NOT RUN: cargo test --workspace, opt-in CI suites (the owner asked for fast CI only), and a live
  Antigravity or Codex session.

## Open Gaps
- A routine board update reaches a normal 1-2 hour turn only when the turn ends, unless the agent
  calls board.read itself. That is the owner's choice for normal turns. A non-intrusive mid-turn
  hint needs a new channel (see Decisions).
- A person who cancels a queued board wake row also drops the later deliveries that joined it. The
  events stay on the board and the next board.read returns them.
- A joined row's text names its first event only. The agent reads the rest with board.read.
- A goal run started by an agent's message (not a person's) with "/goal" text is not detected on
  engines without a provider goal. That is deliberate (see Decisions).
- Review P2, to fix later: a joined wake returns the row's input id and records no line of its own.
  If its board confirmation fails and the board hands it over again after that row already ran,
  prior_wake cannot recognize it, so the agent gets one extra board wake. That is a duplicate, never
  a lost wake. Fix: record the joined request id durably.
