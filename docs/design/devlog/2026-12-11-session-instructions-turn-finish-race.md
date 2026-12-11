# session_instructions turn-finish race (ci:full host-it-2-of-3)

## Goal
`cargo test -p goat2-host --test session_instructions` passes every time under CI load. Today
`inter_agent_thread_start_and_send_receive_sender_notes_distinct_from_user` fails at random with
`expected 2 turn(s) for <child>, got 1` (ci:full run 48713540332, `Rust tests (host-it-2-of-3)`).

## Baseline & Audit Evidence
Baseline `d476065719fc` (origin/goat2, 2026-12-11).

- Inferred from code: `FakeEngine::finish_turn` (`crates/goat2-host-engines/src/engine/fake/control.rs:791`)
  only queues `TurnFinished` for the thread actor. The test sent its MCP `thread.send` right after it.
- Inferred from code: agent and MCP input becomes a steer whenever the engine steers
  (`crates/goat2-host-core/src/core/actor/accept.rs:500`), and `steer_now`
  (`crates/goat2-host-core/src/core/actor/steer.rs:25`) steers it into a run that is still `Running`.
  The fake's `steer` (`crates/goat2-host-engines/src/engine/fake/session.rs:358`) returns `Accepted`
  without checking that the turn is still active. When the run ends, the unread steer is held
  behind a Resend request (`crates/goat2-host-core/src/core/actor/finish.rs:281`), so turn 2 never starts.
- Observed now: a temporary probe (send the follow-up, then `finish_turn`) reproduced it on every run:
  `steers=1 turns=1 open_requests=["Resend"]`. The probe was removed afterwards.
- Inferred from code: production is safe. Codex declines a steer into a stopping or ended turn
  (`crates/goat2-engine-codex/src/engine/actor_dispatch.rs:646`). Claude covers the same case in
  `steer_into_an_ended_turn_is_declined` (`crates/goat2-engine-claude/tests/v1_replay.rs:487`).
  A `Declined` steer goes back to the queue as a follow-up and starts the next turn.
- Inferred from code: `child_completion_wake_never_expands_skill_mentions_from_untrusted_summary` has the
  same gap. The child's completion wake is agent input that can be steered into the parent's finishing turn.

## Decisions
- Fix the test synchronization only. Both tests now wait for the persisted `run.finished`
  (`wait_runs_finished`) before the next agent input. The host is unchanged.
- The fake steering into an ended turn is a fidelity gap. Changing it reaches every fake-engine
  suite, so it stays out of scope here and is listed under Open Gaps.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-session-instructions-race | session-instructions race lane | test-only fix + this entry | c4e5e4102863 (2026-12-11), entry commit on top |

## Verification Proofs
On `c4e5e4102863`:
- The suite binary ran 20 times back to back with `RUST_TEST_THREADS=4` and 16 busy loops (load 16): 20/20 passed, 8 tests each.
- `cargo clippy -p goat2-host --test session_instructions -- -D warnings`: clean.
- `cargo fmt --check`: clean.
- `node scripts/check-ratchets.ts`: exit 0.
- `node scripts/check-discipline.ts`: 0 findings.

Review round 1 (Codex gpt-6.1-terra, high): PASS, no P0/P1. Its P3 (the comment named all engines;
Pi can start a new call from a late steer) was fixed in fcb86129ea. Suite rerun after it: 8 passed.

NOT RUN: the full goat2-host integration suite, the cross-platform full CI.

## Open Gaps
- P3: `FakeEngine::steer` accepts a steer into a turn that is not active. Real engines decline it.
  Next step: make it return `Declined` when `turn_id` is not the active turn, then run every
  fake-engine suite to see which tests depend on the current behavior.
