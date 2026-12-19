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
| `goat2_w3_b14_unshipped_unlocks` | W3-B14 | cross-thread attachment delivery | `22e22a84b9` (2026-12-18) |

## W3-B14 cross-thread delivery (2026-12-18)

Baseline `a8a8b7db1a`. The earlier MCP-ATT-TARGET gap is closed by copying caller-owned staged
uploads into an authorized local target through `thread.send`'s existing path-attachment machinery.

### Decisions

- `crates/goat2-host-assets/src/assets/uploads/forward.rs` reads finished uploads from the caller's
  record, checks `made_by`, metadata and unsent state, and permits a replay only for the same derived
  request key. Its lock ends before target admission or delivery begins.
- `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/attachments_requests.rs` derives one stable command
  key, passes the stored blob paths through `thread.send`, restores the original upload metadata only
  after path admission, and marks the source records sent after target acceptance. Original names and
  declared types also receive the existing secret-path and per-type size checks.
- `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs` keeps ordinary sends unchanged. Its
  staged-send variant drops the caller fence immediately before awaiting the target actor. Target
  authorization, approval refusal, runtime ceilings, keyed replay and input mode all come from
  `thread.send` itself.
- Same-thread `thread.send_attachments` retains its original actor path. Upload preparation, pending
  listing and discard remain caller-only. The args have no `host` field, so remote targets remain
  invalid rather than gaining a new remote path.
- `Unshipped::CrossThreadAttachment` is removed. Catalog and TypeScript surface text now describe the
  `thread.send` authorization boundary and byte copy.

### Verification proofs

- Red first on the unmodified implementation: `RUST_TEST_THREADS=4 cargo test -p goat2-host --test
  mcp_attachments` -> 4 passed, 3 failed. `a_parent_sends_an_upload_to_its_child_once` and
  `an_upload_prepared_over_mcp_reaches_the_engine` returned `not_available` where
  `attachment_not_uploaded` was asserted; `a_cross_thread_send_uses_thread_send_authorization`
  returned `Unavailable` where the plain `thread.send` refusal was `Conflict`.
- Red first: `RUST_TEST_THREADS=4 cargo test -p goat2-host-mcp
  attachment_calls_check_keys_and_targets_before_the_host` -> 1 failed at `thread_writes.rs:410`,
  `left: String("error")`, `right: "ok"`.
- Green after implementation: the host attachment suite -> 7 passed. After two later parallel runs
  hit the existing 10-second fake-engine startup timeout under compile load, each new regression and
  the same-thread end-to-end test also passed in isolated runs with `RUST_TEST_THREADS=4`.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-mcp` -> 325 passed. `goat2-host-ports` -> 394 passed.
  `goat2-host-mcp-catalog` -> 36 passed. `goat2-host-api` -> 44 passed. `goat2-host-assets` -> 294
  passed plus 13 and 6 in its other test targets.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-mcp-dispatch` -> 624 passed, 2 failed, 1 ignored. The
  failures are `control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift`
  and `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist`,
  both the existing `modelFavorites` settings drift outside this diff.
- `cargo clippy -p <each touched crate> --all-targets -- -D warnings` -> pass for `goat2-host-api`,
  `goat2-host-assets`, `goat2-host-mcp-dispatch`, `goat2-host-mcp`, `goat2-host-ports`,
  `goat2-host-mcp-catalog` and `goat2-host`.
- `pnpm --filter @goat2/contracts test` -> 152 files, 1098 tests passed. Its `typecheck` and `node
  scripts/mcp-catalog-codegen.ts` passed. `pnpm check:ratchets` reports `rust-file-lines-over-1000`
  at 135/134. No modified production file newly crosses 1000 lines; the two expanded dispatch files
  remain below it. `unwired-stub-placeholders` improved to 25/27.
- `cargo fmt --all` and `git diff --check` -> clean. `target/debug/deps` contains zero `.dSYM`
  bundles.
- `cargo check --workspace --all-targets --locked` -> pass.

NOT RUN: independent review, remote CI, push/PR, and full workspace `cargo test`.

## Verification Proofs
All observed on this branch (base `989a6c43d7`, test commit `6198542823`) on a Linux lane VM, 2026-12-09:

- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test mcp_attachments` -> 5 passed (new assertions green).
- Mutation: `attachment_target` cross-thread refusal disabled -> `an_upload_prepared_over_mcp_reaches_the_engine`
  failed at `mcp_attachments.rs:488` (`attachment_not_uploaded` != `not_available`); restored. The upload
  record still refused the foreign id with the guard off.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --no-fail-fast` -> 141 targets ok, 3 failed, none touched by
  this branch (the branch changes only `mcp_attachments.rs` and docs, so these binaries equal the base's):
  `control_cli` `cli_controls_running_host_without_leaking_credentials` (config keys 47 vs expected 46, base
  drift); `service_cli` `service_install_is_enabled_without_opt_in` (no systemd user manager on this VM);
  `card_order_tests::heartbeat_pings_between_live_cards_are_answered_and_skipped` (flaky: passed in the first
  full run and 5/5 alone).
- `cargo fmt --all --check` -> ok. `cargo clippy -p goat2-host --all-targets --no-deps -- -D warnings` -> ok.
  `cargo check --workspace --all-targets --locked` -> ok.
- `pnpm check:ratchets` -> pass. `python3 scripts/v1-lift.py --check` -> 0 problems.
  `node scripts/check-discipline.ts 989a6c43d7` -> 0 findings.
- `crates/goat2-host-core/src` net lines vs base: 0.
- Review: Codex `gpt-6.1-terra` xhigh, round 1 FAIL (two P1 residuals, answered above), round 2 PASS on
  `77bbc9e8c6`.

NOT RUN: macOS/Windows host run; runtime race reproduction of the two residuals; full workspace `cargo test`
(only the touched crate, per the slice).

## Open Gaps
- None for MCP-ATT-TARGET. The dispatch settings drift and ratchet baseline mismatch above are outside
  this slice and remain visible in their respective gate results.

