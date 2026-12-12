# ACP steered turns: step boundaries, folded replies and the code mode summary

## Goal
On an ACP agent that answers a steer inside the running turn, every reply a person needs stays visible once the turn
folds: the reply written before the steer, the answer to the steer, and any substantive reply an engine sent without a
`phase`. A steer settles as read only on proof (a reply after the step that had it, or its prompt's clean end with no
request open), never on output the step before it could have produced, and a declined permission still cancels it.
Two or more Code Mode calls are summarized as Code Mode runs.

## Baseline & Audit Evidence
Baseline `da5f0d84b23`; at C-Gate round 3 the branch is one commit on `origin/goat2` `c8b18153751` (round 2 ran on
`d85132c38ab`; #5514 in between touches other crates' tests and a Clippy fix, no file of this branch). The base changes
before round 2 touch `engine.rs`, `shared_requests.rs`, `test_support.rs`, `flavor.rs` and
`antigravity.rs` (a strict MCP sandbox that refuses every permission outside its memory MCP tools) and other
`goat2-host-ws` files; the rebase merged cleanly and the gates below ran on the result. The intermediate base
`16b6fb7d646` failed two ratchets on its own (`loop-string-concat` 221/217, `web-components-dir-files` 715/713, no
file of this branch involved); `86f767ced8f` (#5509) fixed them.

Wire contract for Antigravity: `agy` emits `sessionUpdate: "usage_update"` at the end of each model step and sends no
`phase` on `agent_message_chunk`. Other ACP agents may report usage mid-stream. Inferred from the code at baseline:

- `crates/goat2-engine-acp/src/items/projector/updates.rs:39-43`: an `agent_thought_chunk` closed the open assistant
  segment unphased, so a finished reply written before the agent went on thinking folded away.
- The projector appends unnamed text to the open segment, so text of the step that read a steer merged into the
  pre-steer reply (one message, first RED below), and a later tool call closed the answer to a steer unphased.
- `crates/goat2-engine-acp/src/engine/shared_rpc.rs:743-757`: only assistant text settled a read steer; a tool-only
  step left it pending, and `settle` of a failed prompt then cancelled it (the host requeues a cancelled steer).
- `crates/goat2-engine-acp/src/engine/shared_settle.rs:61-82`: a superseded prompt that finished cleanly completed its
  steer without closing the reply it ended.
- `crates/goat2-host-ws/src/ws/replay_fold.rs:85-120` kept only the last answer (plus one substantive message before a
  thin last answer), and the web, mobile and demo-host folds kept only `final_answer`.
- `packages/shared/src/goatMcpToolPresentation.ts:29-33` mapped `goat_run` to `environment-update`, so two runs read
  "Updated environment preferences 2 times".

## Decisions
- One substantive-reply rule: `is_substantive_assistant_reply_text` in
  `crates/goat2-contracts/src/turn_item/assistant_reply.rs` (moved from `replay_fold.rs`: 260 trimmed characters, or a
  heading, fence, table row, list or numbered item) and its mirror `isSubstantiveAssistantReplyText` in
  `packages/shared/src/assistantReplyText.ts`, both tested on the same cases. Both trim the same characters at the
  ends and at every line start (Rust `char::is_whitespace` plus U+FEFF, JavaScript `\s` plus U+0085) and break lines
  at `\n`, `\r\n` and a lone `\r`.
- Engine: `TurnProjector` tracks whether the step's latest output is assistant text. A thought closes a finished
  substantive reply as `FinalAnswer` on every flavor; narration ("Checking files.") stays unphased.
- Step boundaries only where `usage_update` ends a step: `AcpFlavor::reply_ends_with_usage_update` (default `false`,
  `true` for Antigravity), read once into the turn's `SteerSteps` when the turn starts. On such an agent, at
  `usage_update` every written steer is marked `step_ended_after_send`, and in a turn with a steer a step that ended on
  a finished reply (not held, no unfinished markdown, no running tool except turn-holding timers) closes it as
  `FinalAnswer`. On other agents `usage_update` stays a usage report and ends nothing. It is never activity: the
  deferred-finalize generation is not bumped.
- A steer written mid-step: the turn tracks `step_open`, true from the start of the turn (its first prompt is
  dispatched, inference is under way), set again by every dispatched steer and by any root text, reasoning, `tool_call`
  or `tool_call_update`; only a step-ending `usage_update` clears it. A steer written while it is open gets
  `needs_step_end`: no reply counts as reading it until a `usage_update` ends that step, so the pre-steer step's
  delayed or trailing text cannot complete an unread steer. `step_open` is not reset at a prompt boundary: when an
  earlier prompt answers, the step reading the steer may already be streaming.
- Steer read proof: assistant text (the existing rule, now also subject to `needs_step_end`), or the steered prompt's
  clean end. Reasoning and tool calls never prove a steer read: a delayed call of the step before the steer can arrive
  after `usage_update`, so a tool-only step leaves the steer pending and a later failure cancels it (the host requeues
  it). Nothing settles a steer while any permission, elicitation or question waits for the person (`state.pending`):
  not a reply, not a superseded or deferred prompt's clean end, and a turn that ends with a request open cancels its
  remaining steers instead of completing them.
- Declines are atomic: `answer_request` takes the request out of `pending` and applies the person's answer to the turn
  (`Shared::resolve_permission_answer`: a decline, cancel or refusal taints the turn's steers; an accept clears the
  decline) under one lock, so no root update or prompt settle sees the request gone before the decline is recorded.
  GOAT's own refusals are recorded in the critical section that decides them: an approval whose tool identity is
  missing or contradicted (`approval_identity::resolve`) and any tool outside the strict MCP sandbox
  (`Shared::strict_mcp_step`) in the first lock of `on_permission`, a runtime policy denial in the lock where the
  flavor's `permission_disposition` runs, and a screen call without a complete identity in the lock that would open
  the request. The notice and the agent's decline go out only after that lock drops. No shipped flavor denies by
  policy today; a test flavor covers that branch.
- A superseded prompt that finishes cleanly closes its reply (`close_segments_for_prompt_boundary`) before its steer
  completes, unless assistant text arrived after its `session/prompt` answer was read off the wire (recorded in
  wire order); that text belongs to the newer prompt and is never split.
- Folding (host replay, demo host, web, mobile): keep every `final_answer` reply and every finished unphased
  substantive reply; the thin-last rule no longer keeps explicit commentary; explicit commentary and thin unphased
  narration still fold. Replay folding (host and demo host) also drops a trailing explicit commentary when the turn
  already kept an answer; a commentary-only turn keeps its message. Mobile keeps its own folding of thin progress
  notes: porting the web's contiguous trailing backscan would reverse the mobile regression tests for settled progress notes
  (`apps/mobile/src/lib/threadActivity.test.ts` "folds progress messages while keeping the final assistant answer
  visible" and "folds progress even when a response has no tool calls"), so that part is left for an owner decision.
- `goat_run` gets its own `code-run` summary action ("Ran code mode 2 times"; web catalogs "Code Mode runs: {count}"
  in all nine languages).

## Active Branches/SHAs
| Branch | Scope | Baseline |
|---|---|---|
| `fix/acp-steer-folded-replies` | ACP engine, host replay fold, web/mobile folds, code mode summary | `c8b18153751` |

## Verification Proofs
Round 0 RED (tests written first, run against the baseline code):

- `cargo test -p goat2-engine-acp --lib` (the new tests): 6 failed, 2 guards passed. The pre-steer reply and the answer
  to the steer came out as one message `"Pre-steer reply.Answer to the steer."`; the answer before a wakeup tool was
  `None`; tool-only and reasoning steps settled nothing (`left: []`; round 2 keeps it that way on purpose); the
  thought-closed report was `None`; the
  superseded prompt emitted no reply item.
- `cargo test -p goat2-host-ws --lib replay_fold`: 2 failed (`item:pre folded`; commentary kept by the thin rule).
- Vitest: shared code mode test (`"environment-update"`), `summarizeToolGroup` returned "Updated environment preferences
  2 times", demo-host fold dropped `a-report`, web showAll and zen hid the report, the steer test showed
  `['Start the work', 'STEER', 'Answer after']`, mobile hid `report` and `main`.

Round 1 RED (C-Gate R1 findings; new tests run with the round 1 fixes reverted to the round 0 behaviour):

- `a_usage_update_from_an_agent_that_does_not_end_steps_with_it_ends_nothing` failed: a Grok `usage_update` split the
  reply into `("Partial answer", Some(FinalAnswer))` and `(" continues here.", None)`.
- `a_steer_written_mid_step_is_read_only_after_that_step_ends` failed: the pre-steer step's trailing text completed the
  unread steer. The guard `a_steer_written_between_steps_is_read_by_the_next_reply` passed.
- `cargo test -p goat2-engine-acp --test antigravity a_pending_permission_after_a_step_end` failed:
  `SteerUpdated { status: Completed }` was emitted right before `RequestOpened` for the permission.
- `a_trailing_commentary_folds_when_the_turn_already_kept_an_answer` (host) and the demo-host twin failed: the trailing
  commentary was kept. The Unicode parity tests failed on both sides (Rust: `"\u{FEFF}# Summary"` thin; Vitest: the
  U+0085 list item thin).

Round 2 RED (C-Gate R2 findings; new tests run against the round 1 source):

- `a_steer_written_before_the_first_output_is_read_only_after_the_first_step_ends` failed: a steer written before the
  first prompt's first output got no `needs_step_end` (`assertion failed: turn.steered_inputs[0].needs_step_end`).
- `a_tool_only_step_after_the_steer_leaves_it_pending_so_a_later_failure_cancels_it` and
  `reasoning_and_calls_after_a_step_end_never_read_a_steer_only_a_reply_does` failed: a delayed tool call or reasoning
  after `usage_update` completed the steer.
- `an_open_request_keeps_a_cleanly_finished_superseded_prompts_steer_pending` failed: a superseded prompt's clean end
  completed its steer while a permission waited; `a_turn_that_ends_while_a_request_is_open_cancels_its_steer` failed
  with `[([InputId("in-2")], Completed)]`.
- `a_lone_carriage_return_starts_a_line_like_the_client_rule` (Rust) and its Vitest twin failed on `"a\r# heading"`.
- `a_declined_permission_leaves_pending_and_taints_the_steer_in_one_critical_section` checks the invariant inside the
  one guard (request gone, decline recorded) and through `answer_request`; the two-lock window of round 1 cannot be
  hit deterministically, so this test has no RED run.

Round 3 RED (C-Gate R3 finding: refusal paths that released the state lock between deciding and recording):

- `a_policy_denial_is_recorded_under_the_lock_that_decides_it` failed against the round 2 source: its test flavor
  denies every tool and probes the state lock while deciding, and the policy decided with the lock free
  (`left: [false]`, `right: [true]`); the decline was recorded in a later lock acquisition.
- `a_strict_sandbox_refusal_taints_the_steer_before_the_agent_hears_it` and
  `a_refused_permission_taints_the_steer_before_the_agent_hears_the_refusal` (a screen call without identity) guard
  the behaviour (decline recorded before the agent hears the refusal, the steer cancelled when the prompt ends with no
  reply) and passed before the fix as well: the window between two lock acquisitions cannot be hit deterministically.

GREEN after round 3, the branch as one commit on `c8b18153751`:

- `cargo test -p goat2-contracts -p goat2-engine-acp -p goat2-host-ws --no-fail-fast -- --skip
  timeout_kills_grandchild_process_group`: exit 0, 183 test binaries, 2233 passed, 0 failed, 1 ignored (contracts lib
  141, engine lib 677, host-ws lib 391). The four skipped `*timeout_kills_grandchild_process_group` tests hang in the
  full parallel run on this Mac on the base too (recorded in earlier devlog entries); run alone
  (`cargo test -p goat2-contracts -p goat2-engine-acp -p goat2-host-ws -- timeout_kills_grandchild_process_group`):
  4 passed.
- `cargo fmt --all --check`: exit 0. `cargo clippy -p goat2-contracts -p goat2-engine-acp -p goat2-host-ws --all-targets
  --no-deps -- -D warnings`: exit 0.
- Vitest: `pnpm --filter @goat2/shared test` 115 files, 1773 passed; `pnpm --filter @goat2/client exec vitest run
  src/work-log` 102 passed; `pnpm --filter @goat2/client-runtime exec vp test run src/work-log` 186 passed;
  `pnpm --filter @goat2/web exec vitest run --project unit src/components/chat src/timeline src/threads src/host` 264
  files, 1657 passed, 1 skipped; `pnpm --filter @goat/mobile exec vp test run --project unit src/lib
  src/features/goat-bot` 159 files, 1405 passed.
- `pnpm --filter <package> typecheck` exit 0 for `@goat2/shared`, `@goat2/client`, `@goat2/client-runtime`,
  `@goat2/web` and `@goat/mobile`.
- `pnpm check:ratchets` exit 0 (`rust-production-unwrap-expect` 1937 / 1943); `node scripts/check-web-i18n.ts` exit 0
  (0 missing keys, 0 problems); `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: a live Antigravity session (the step-end ordering of `usage_update` is the wire contract above, exercised
through the offline mock agent), the iOS simulator and Electron app, and the full web and mobile suites.

## Open Gaps
- A steer read by a step that only calls tools stays pending; if the turn then fails, it is cancelled and the host
  requeues it, so the agent can see the same message twice. STEER-01 prefers that to losing a message.
- If `agy` did not report `usage_update` for a step a steer interrupted, a steer written mid-step would settle only when
  its prompt finishes, not at the next reply.
- Mobile parity for thin unphased replies right before a run's last reply (the web's trailing backscan) is open.
