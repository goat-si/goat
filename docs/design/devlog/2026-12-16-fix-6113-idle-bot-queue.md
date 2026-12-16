# #6113 · Keep bot input moving while another bot is busy

Refs #6113, backend only. The mobile queue control is separate. #6135 owns Hub replication, transfer and history internals.

## Plan and baseline

Branch `goat2_fix_6113_idle_bot_queue` started at `6dd28c99779c777e038fead0cda9426963de8ef5`. The issue reports idle sends waiting 7–21 minutes and a false busy notification after 20 seconds. The coordinator separately reported an UpdateBot holding the global command lock for 151 seconds. The old timing log omitted the rejection reason, so it cannot identify the original failing check.

One C3 cycle covers the actor, command admission and acknowledgment, guard timers and diagnostics. Preserve Stop, resend and ownership checks, request deduplication and same-bot ordering. Keep the existing wire schema and the 91,495 host-core ceiling. The initial ratchet measurement was 91,485.

## Audit at 6dd28c9977

- `crates/goat2-host-core/src/core/commands/admission.rs:58-85` validates a Hub owner before cached replies. A stale generation must not replay a successful receipt. `send_owner.rs:41-83` validates destination, generation, roster and bot membership. `execute_2_3.rs:688-817` rechecks after mention routing and can reject onboarding, policy, archive or workspace violations before append. A mailbox refusal can precede the old dequeue timing mark in `actor/spawn.rs:222-245`.
- `actor/writes.rs:209-261,405-469` distinguishes eligibility from acceptance. Collect, queue order, holds, limits, preparation, fences and scheduler capacity can legitimately leave an input queued. The false start flag withdraws a predicted start. It does not cancel the message. `actor/steer.rs:25-33,177-205` routes an idle steer to the next turn, requeues a declined steer and drops an unowned one.
- `actor/switch.rs:380-467` posts an immediate permit to the mailbox. `actor/bot_write.rs:81-185` retained the original write but attempted another reservation for that permit. Refusal withdrew the start, failed parked receipts and left the actor idle. `actor/handle_permits.rs:342-359` only reclaimed engines. A missing, nonresumable or already reclaimed engine does not guarantee another idle timer.
- `commands/create.rs:76-114` waited for a protected turn's receipt after the actor had already accepted the input. A late finish error could therefore surface as a rejected send. UI acknowledgment should confirm the local input. Explicit protected operations still require their own finish result.
- `commands/admission.rs:716-744`, `commands/bot_writes.rs:102-140` and `bot/commands/roster.rs:333-360` missed UpdateBot in the unlocked paths. The lock covered write admission, the model or runtime change in `bot/commands.rs:336-518` and the seal. Plan audit selected the existing detached in-flight path for cancellation and dedupe, with serialization specific to a bot. No new cross-restart journal.
- `crates/goat2-host-bot/src/bot/guards.rs:599-601,789-840` treated an unbound input as queued behind work. `crates/goat2-host-core/src/core/commands/ws_host.rs:425-456` marked errors without a reason for desktop and phone alike.
- GOAT 1 at `bd37d35b33`, `apps/server/src/orchestration-v2/EffectWorker.ts:310-359`, retained message identity on demotion. `apps/server/src/channels/ChannelBotMembers.ts:690-706` serialized profile edits. The Rust actor, retained write and command lock have no direct v1 implementation to lift.

## Regression evidence

The pre-fix guard binary failed `stranded_input_does_not_get_queued_fallback` on the expected wait assertion. The idle guard wrote a line instead.

The pre-fix actor binary also failed both targeted assertions (0 passed, 2 failed). `immediate_permit_reuses_protected_turn_write` lost protection. `idle_check_starts_stranded_queue_and_respects_holds` never reached WaitingPermit.

At `bb63a67f5c` with the next regressions added, the host-core test binary failed three more tests. The second bot's send timed out while the first bot's UpdateBot was held at its mailbox. A UI follow-up timed out despite appearing in the durable queue of a running protected turn. Frozen admission returned the correct wire code and reason but skipped the dequeue trace. The combined bot and mesh tests also failed on a stale runtime row and a synthetic lowercase private value that survived character filtering. The first trace test in the initial slice had only shown an absent method at compile time. The latter two runs exercised actual behavior.

## Implementation and review

- `bb63a67f5c` restored immediate-permit admission reuse and the first bounded idle retry. Its focused actor and routing run passed 10 tests and the trace run passed 5. The next cases above motivated extra checks at the publication and logging boundaries.
- `f5c1afd56e` checks an unbound guard against the same card the line would land on and reserves the fixed working line for bound inputs. A UI send awaits its actor result without parking an extra replica receipt. Other writes keep their protected receipts and calling-turn deadlock guard. A rejected Hub admission reports a safe reason. WebSocket logs carry a typed code and an allowlisted reason, with unknown strings mapped to `unknown`.
- A refused permit re-arms the idle timer. Only a scheduler request spends one of three retries for a given queue head. The actor still uses the normal start checks. A new head has its own budget.
- Local profile edits and lifecycle operations use the existing detached first-poll path. Same-bot updates, notes, resets and tab changes acquire the bot lifecycle mutex ahead of the protected write. Archive, restore and delete retain their lifecycle locks. Reusing the existing `is_pr_write` predicate removes two identical variant lists in command cancellation handling.

Terra high reviewed `6dd28c9977..f5c1afd56e` locally. No P0 or P1 findings. Both P2 notes were addressed in `20435516d6`. A timer refused during write admission also consumes its three-attempt budget. An unbound input at the fixed deadline waits for binding without a false working line. The regression also drives a fresh mailbox from its real idle timer to a fake-engine turn without another user send.

The receipt contract here is local input acceptance. The separate #6135 change owns the duration of the ordinary Hub finish itself. No client or Hub implementation changes are included.

## Combined checks

The first combined bot suite had 305 passes and two failures in the three-voter tests. After a successful send and RunFinished those tests immediately attempted an exclusive seal while the actor still held the write. `781538f10d` makes that fixture wait for the admission tickets to drain, with its existing bounded wait. The assertions on lost acknowledgments, revisions and replicas are unchanged. This adjustment is test-only.

The local gate covers the four affected library suites, the host admission, bot runtime, provider switch and queue/receipt integration tests, workspace formatting, affected-crate Clippy with warnings denied, pnpm ratchets and the added-line discipline check. This checkout provides `scripts/check-discipline.ts`. Verification results are attached to the PR for its exact head.

NOT RUN: live customer data reproduction, Windows smoke or mobile UI. The regressions use isolated hosts and fake engines.

The first full `bot_runtime` run also reproduced the misleading line during a slow start, including the Korean case. At `6dd28c9977`, `crates/goat2-host-core/src/core/actor/begin_run.rs:142-150,339` writes RunStarted before binding the receipt guard. That run already carries the input. Checking only for an active run mistook it for a blocker. The guard now requires a queued input outside the active run's batch and rechecks the same blocker at publication. The regression holds the binding gap open explicitly.

The same Terra reviewer found one further P1 on the second and final round. A steer can remove the queued input between the snapshot and the receipt append while the run ID stays the same. The final check uses the atomic card-and-fold snapshot and verifies its epoch and applied sequence inside the existing publication transaction. A deterministic test appends InputSteering between those steps and expects no receipt. A stale observation retries on the normal guard cadence.

## Base update

At `1a785f2e57` the four Rust library suites passed 1,540 tests with two external-binary smoke tests ignored. All 150 focused host integration tests passed serially after the parallel silent-session test hit its timing assertion. Formatting, Clippy, discipline and ratchets passed (91,493 host-core lines).

PR #6141 conflicted when #6139 landed on `goat2` at `b53ae30317`. Merged that base into the PR branch. Kept the new BotWrite Clone implementation and separate finish/seal paths from #6139, using Clone at the immediate permit. The three-voter test now waits for release after both the main and the new member turn. No Hub transfer internals changed in this PR.

## Follow-up: persistent retry and queued-send diagnosis

Plan: keep bounded retry state and its monotonic clock in `crates/goat2-host-kit/src/stranded_queue.rs`; have the host actor rearm idle checks only for eligible stranded heads, including refused bot admission; add a fixed, payload-free queued-reason allowlist to `crates/goat2-host-mesh/src/send_trace.rs` and report start admission decisions from the actor. Desktop and phone commands both finish the trace in `crates/goat2-host-core/src/core/commands/ws_host.rs`. Preserve existing hold and admission semantics.

Verification in progress against base `ab65a85801ca5cbfe03329efee7580b7f08a64e1`.

Red first: `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-kit --lib stranded_queue::tests::retry_does_not_give_up_on_same_head` failed on the base implementation with `same head must eventually be retried` (0 passed, 1 failed); after the backoff change it passed (1 passed, 0 failed).

The first `pnpm check:ratchets` found `rust-file-lines-over-1000` 135/134, `rust-production-unwrap-expect` 1945/1943 and `host-core-src-lines` 91525/91495. The second resolved the unwrap count but still failed the file-size and host-core line limits (135/134 and 91520/91495). Further changes after that run require a fresh gate.

The host-core bot-write binary ran six focused tests successfully (6 passed, 0 failed); the full library command exited 0 before the final WebSocket regression was added. A full Clippy run also exited 0 before subsequent edits; both need reruns on the final code. The integration gate and the new WebSocket regression are running.

The final-source `cargo fmt --all --check` and `cargo clippy --locked -p goat2-host-kit -p goat2-host-core -p goat2-host-mesh -p goat2-host --all-targets -- -D warnings` exited 0. The focused `idle_bot_ws_sends_start_without_queue_reason` regression passed (1 passed, 0 failed) for Steer and Followup; this guards behavior already addressed by #6141. The previous integration run passed 24 admission, 113 bot runtime and 11 queue/receipt tests (0 failures). A prior library run passed 632 host-core, 292 kit and 312 mesh tests; the host-core and mesh runs each ignored one environment-dependent smoke test.

The latest `pnpm check:ratchets` still failed: `rust-file-lines-over-1000` 135/134 (`crates/goat2-host-core/src/core/actor/accept.rs`, 1001 lines) and `host-core-src-lines` 91510/91495. The unwrap/expect ratchet passed at 1943/1943. No ratchet limit was changed. The final-source library and integration suites were started after these measurements.

GOAT 1 comparison: `apps/server/src/orchestration-v2/Orchestrator.ts:5680` at `916b5ccc1b2` chooses queued versus start based on blocking runs and dispatch mode; the new retry deadline and payload-free queued diagnostics are GOAT 2 host behavior, not a copied v1 implementation.

Final-source integration gate: `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test bot_runtime --test admission --test orch_v2_queue_and_receipts` exited 0 (24, 113 and 11 passed; 0 failed, 0 ignored each). The final-source library gate passed host-core (632 passed, 1 ignored) and kit (292 passed), then failed mesh (310 passed, 2 failed, 1 ignored): `three_voters_on_disk_fail_over_and_the_old_leader_rejoins_with_every_committed_entry` saw `ForwardToLeader` with no leader; `three_voter_cluster_enforces_switch_takeover_confirmation_and_step_down` saw `no_leader`. Each failed test passed alone using the just-built mesh test binary (1 passed each). The full library gate is being rerun without the concurrent integration gate; the failed run remains recorded.

NOT RUN: an end-to-end held-person-send trace assertion and a refused-admission retry after its full backoff deadline. Ordinary new person sends release a Stop hold (`crates/goat2-host-ports/src/core/queue_policy.rs:234`), so that requested case needs a hold-preserving input fixture. The frozen-admission test currently proves rearming through the deferred fourth check; the kit test proves the deadline and repeated capped retry separately. The immediate-send regression does not independently assert that its engine session remains alive.

The full library rerun without concurrent integration exited 0: host-core 632 passed / 1 ignored, kit 292 passed / 0 ignored, mesh 312 passed / 1 ignored, all with 0 failures. The ignored tests require `GOAT2_HC_SMOKE_BIN` and `GOAT2_PEN_E2E_BIN` respectively. Both Raft tests that failed in the prior run passed in this rerun.

NOT RUN: independent review. The size ratchets remain red and this implementation is not ready to land. The previous `admits_start` helper was replaced by `start_block` rather than retained as a wrapper; reconcile that with the requested interface before delivery.
