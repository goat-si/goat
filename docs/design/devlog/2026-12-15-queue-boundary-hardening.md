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
  whole queue), and begin_run withdraws the limit when that run starts; a queued start of anything
  else is refused; auto-resume lets a partial retry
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
- A person's new message no longer clears an open usage limit when it arrives; the limit stays
  open until a run starts, and the hold picks the person's message before any host work.

## Evidence

Observed with commands run in the lane worktree:

- Red commit `6c3cb45b38` on the baseline production code: 3 queue_policy tests, the
  agent_send_mode table, 7 core_behaviour `queue_holds` tests and the pull request watch
  person-turn test failed for the intended reasons (the restart test only at its coalescing step:
  the unsure steer already stayed held across a restart).
- Review round 1 (gpt-6.1-terra, high): P1 a person's message cleared the usage limit at once,
  so a host wake already waiting ran first. Fix `0300d63a11`; test
  `a_persons_message_runs_before_a_waiting_host_wake_under_a_usage_limit` red with the fix
  backed out, green with it.
- Review round 2: P1 a child report arriving while the person's message waited for a run slot
  still ran first. Fix `5958e9608d` keeps the limit open until a run starts (begin_run
  withdraws it with run.started); test
  `a_childs_report_arriving_later_does_not_pass_a_persons_message_under_a_usage_limit` red on
  `0300d63a11`, green on `5958e9608d`. No third review round (two-round cap).
- At `5958e9608d`: `cargo fmt --all --check` 0; `cargo clippy -p goat2-host-ports -p
  goat2-host-core -p goat2-host-connectors -p goat2-host-mcp-dispatch --all-targets -- -D
  warnings` 0; `cargo test`: goat2-host-ports --lib 332 passed; goat2-host-core --lib 621 passed
  (1 ignored); goat2-host-connectors --lib 6 passed; goat2-host core_behaviour 359 passed,
  orch_v2_queue_and_receipts 11, remote_dispatch_pen2 136, prd_part2_queue_goals_precompact 3;
  goat2-host-mcp-dispatch --lib 591 passed, 1 failed:
  `thread_groups::tests::force_stop_answers_when_the_engine_never_stops`, which fails the same
  way 3 of 3 times on the baseline production code under the same filter and passes alone (load
  dependent, not this change). `pnpm check:ratchets` 0 (host-core-src-lines 91490 / 91495);
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Before the final fixes, at `ccf5522e42`: goat2-host bot_runtime, plan_children, provider_switch,
  pr_card_state, mcp_interrupt, mcp_schedule, admission, agent_grants, bot_provider_fixes,
  bot_model_policy_status, provider_lock, thread_actions, secret_answer, worktree_threads,
  inbox_feed, get_turn_item, mcp_part5_ops, serve_first, session_instructions and
  remote_attachments_pen2 all passed.

Existing tests changed to the new contract: the declined-steer and non-steerable FIFO tests (one
coalesced run in FIFO order), the agent send mode table and the local and remote send-mode tests
(explicit Followup and Collect queue; on the wire they go as asked, and an older peer coerces them
on receipt), the structured `/compact` case (now runs alone), the fork-guard "ordinary send releases
the Stop hold" fixture (an agent-authored send), the send_idle reorder test (a collect message goes
first; a new test covers reordering coalesced follow-ups) and the orch_v2 b5 fixture (the first
human message waits as a collect message so the reorder guards keep it).

NOT RUN: `cargo test --workspace` and the other goat2-host integration binaries after
`ccf5522e42`; goat2-host-bot, goat2-host-cua and goat2-host-scheduler suites; Windows; the
live app.

## Open

- Routines and other host System inputs now stay queued behind a person's Stop until the person
  resumes; agent answers and a person's answer no longer release it.
- A coalesced second follow-up keeps `startsRun: false` until its run starts, like collect and child
  batches.
- GOAT 1 turns a cross-thread explicit queue mode into steer-when-ready; GOAT 2 now keeps an
  explicit Followup or Collect as asked (lane brief).
