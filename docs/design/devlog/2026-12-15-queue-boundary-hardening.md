# Queue boundaries, follow-up coalescing and hold protection

## Goal

A queued `/goal` or `/compact` always reaches the engine as the only input of its turn. A person's
queued follow-ups share one run as separate inputs. An agent's explicit Followup or Collect send
waits in the queue as asked. Routine pull request progress does not interrupt a turn a person
started. Host wakes never undo a person's Stop, never start a run under an open usage limit, and
never drop that limit's retry. An unsure steer waits for a person's Resend or Drop, also after a
restart.

## Baseline and findings

Baseline `6d9cc461a3` (origin/goat2, 2026-12-15). Inferred from reading code, then shown by the
red tests below:

- `crates/goat2-host-ports/src/core/queue_policy.rs` split only `/compact` out of a batch, and
  only without attachments or context records; `/goal` inside a collect run reached the codex
  engine with more than one input, where `crates/goat2-engine-codex/src/engine/actor_dispatch.rs`
  recognises `/goal` only for a single input. Every person Followup ran alone.
- `crates/goat2-host-core/src/core/actor/writes.rs` had two selectors (`batch_from` and
  `batch_after_continuation_rule`) used by different callers.
- `agent_send_mode` (`crates/goat2-host-connectors/src/provenance.rs`) and `accept.rs` turned an
  agent's Followup and Collect into Steer.
- `handle.rs` steered every non-final pull request watch update into any steerable turn.
- `accept.rs` released a Stop hold for every non-automatic System input; process exit wakes,
  background wait completions, wait matches, routed decisions, host answers and routines are such
  inputs (F20).
- `switch.rs` `maybe_start` blocked only on a partial usage-limit retry, so a host wake started a
  run under an open usage limit, and `finish.rs` withdrew the limit when that run ended, dropping
  the person's retry (F24). Auto-resume skipped whenever anything was queued.
- An unsure steer (`SteerResult::Unknown`) already stayed held across a restart (F25): pinned by a
  test, no change needed.

## Decisions

- One pure selector `queue_policy::next_batch` used by begin_run, permits, start withdrawal and
  `maybe_start`: interrupt first alone; bot person > child > system; control boundaries (`/goal`,
  `/compact` with or without attachments and context records, persistence resume, continuation,
  one-reply model override, usage-limit retries with their own run's retries only) run alone; a
  person's plain Followups adjacent in the real queue coalesce up to 8 inputs or 32 KiB, each
  keeping its own input id, attachments, context records and delivery.
- Under an open usage-limit hold only a person's own non-retry message may start (chosen from the
  whole queue); a queued start of anything else is refused; auto-resume lets a partial retry
  finish first, skips only for a waiting person's message, and starts the waiting inputs after a
  clear.
- Stop release: a person's input or an agent's explicit send (System with an agent author);
  never automatic inputs, continuations, merge-back or answers (admitted with a request
  resolution). Host-built System inputs never release.
- Pull request progress waits for the end of a turn whose first input was a person's message
  (recorded once when the run begins); failed checks and a watch's end still steer.
- Plan audit by gpt-6.1-terra (two rounds, FAIL then FAIL with four open items); all open items
  were folded with tests: partial retry precedence, queued start refusal, a fixed person-start
  flag, and the answer discriminator.

## Evidence

Red commit `6c3cb45b38` on the baseline: 3 queue_policy tests, the agent_send_mode table, 7
core_behaviour `queue_holds` tests and the pull request watch person-turn test failed for the
intended reasons (the restart test only at its coalescing step).

## Open

- Routines and other host System inputs now stay queued behind a person's Stop until the person
  resumes; agent answers and a person's answer no longer release it.
