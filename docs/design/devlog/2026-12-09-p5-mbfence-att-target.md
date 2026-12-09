# P5 MB-FENCE and MCP-ATT-TARGET re-audit

## Goal
Confirm on the current `goat2` tip that MCP `thread.merge_back` cannot land outside the calling run or
while its source is mid-run (MB-FENCE), and that MCP `thread.send_attachments` cannot reach, leak or
take another thread's uploads (MCP-ATT-TARGET). Surgical fixes only; `crates/goat2-host-core/src` net
lines <= 0.

## Baseline & Audit Evidence
Baseline `989a6c43d7` (origin/goat2, 2026-12-09). All findings inferred from reading code at that
commit unless marked observed.

MB-FENCE (landed in `9b3d75ef66`, P5-K; the gap row was still marked open):

- Caller run: `thread.merge_back` passes `CallerRun` into the merge input
  (`crates/goat2-host-core/src/core/mcp_ops/thread_actions.rs`, `mcp_thread_merge_back`). The target
  actor evaluates `caller_live` inside `append_recovery_decided` under the target's store slot lock
  (`crates/goat2-host-core/src/core/actor/accept.rs`); an ended, stopping, fenced or older-generation
  caller gets passing `no_active_run` and the admitting receipt is released
  (`crates/goat2-host-core/src/core/commands/merge_back.rs`). Self-target checks the actor's own phase.
- Source mid-run: `merge::prepare` refuses an explicit run that has not finished (`run_not_completed`),
  a latest-stable point whose run is not completed, and any `RunStarted`/`RunAccepted` after the
  selected point (`stale_run`) (`crates/goat2-host-core/src/core/fork/merge.rs`).
- Target mid-run: the merge input is a checked `Followup`; it queues behind the running turn and never
  steers into it. Merge-back runs no git and touches no worktree: it writes one summary input.
- Residual (documented in the gap row): for a caller on another thread the check reads the published
  runtime; `finish_run` clears `active_run` before the end append
  (`crates/goat2-host-core/src/core/actor/finish.rs`).
- Residual on the source: `merge_back` reads the source log once (epoch checked before and after) and
  admits without the source's lock, so a source run that starts after that read does not refuse the
  merge; the summary is still the completed point it selected.
- Existing tests: `merge_back_caller_ends_after_admission_releases_receipt`,
  `merge_back_stopping_caller_releases_receipt` (`core/commands/dedupe_tests.rs`),
  `merge_back_to_child_refuses_ended_caller` (`crates/goat2-host/tests/mcp_fork.rs`), stale/incomplete
  source cases in `crates/goat2-host/tests/core_behaviour.rs`.

MCP-ATT-TARGET (open by design):

- Any target other than the caller's own thread answers `not_available`
  (`Unshipped::CrossThreadAttachment`) in the call pipeline before a key is reserved
  (`crates/goat2-host-mcp/src/mcp/call_pipeline.rs`) and again in the host
  (`attachment_target`, `crates/goat2-host-core/src/core/mcp_ops.rs`), before and after the fence.
- An upload minted for thread A lives in A's record; a send from thread B resolves against B's record
  and the draft area only, so A's upload id answers `attachment_not_uploaded` and nothing is marked
  (`resolve_unlocked`, `crates/goat2-host-assets/src/assets/uploads.rs`). `pending` and `discard` match
  `madeBy`.
- The lane AT path (`thread.send` with file paths, `crates/goat2-host-core/src/mcp/agent_attachments.rs`)
  builds attachments from uploads the host itself made into the receiving thread; no caller-supplied id.
- A free draft upload (made with no thread) can be bound by any send. v1 does the same:
  `resolveAttachmentReferences` accepts any pending upload or one the target already owns
  (`apps/server/src/mcp/toolkits/attachment/handlers.ts:23-40` @`916b5ccc1b2`). Ids are random and
  returned only to their creator. Kept as v1 parity.

## Decisions
- No host code change: both seams behave as required; changing draft binding would diverge from v1.
- Add the one missing assertion: a stranger thread can neither send another thread's upload into the
  owner's thread nor into its own, and nothing is written (`crates/goat2-host/tests/mcp_attachments.rs`,
  `an_upload_prepared_over_mcp_reaches_the_engine`).
- Mark MB-FENCE closed in `docs/structure/90_gaps.md`; MCP-ATT-TARGET stays open (a claim handoff
  between thread records is feature work, outside this surgical slice).
- Review round 1 (Codex `gpt-6.1-terra` xhigh; the requested `xai/grok-4.7` run failed at once with the
  provider's usage balance exhausted) on `6198542823`: FAIL with two P1s, both the residuals above.
  Answered, no code change: (a) the caller check reads the published runtime under the target's slot
  lock and `finish_run` clears it before the end append, so a merge admitted on a live read is
  ordered before the run end; this window was reviewed and accepted with `9b3d75ef66`. (b) a source run
  starting after the snapshot does not change the completed point merged and touches no worktree.
  Closing either needs a second thread lock (forbidden lock order; deadlock when target == caller).
  P3 (unfilled proofs) fixed below.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p5-mbfence-att-target` | P5 MB-FENCE/ATT-TARGET audit | test + docs | see push (2026-12-09) |

## Verification Proofs
Filled in below as checks run.

## Open Gaps
- MCP-ATT-TARGET: cross-thread `send_attachments` (v1 parity) needs a one-lock-at-a-time claim handoff
  between thread records (lane E + P5-M).

