# Restore automatic Hub ownership and bot writes (#6135)

## Plan and baseline

The reporter traced queued Windows bot messages to the upgrade from `ef7689aa7cf5` to `4419c0aa5074`. The rollback kept the control directory. Auto Hub arrived in `f228f8aa9b`. The Mac report included a five-voter leader with ongoing renewals and no durable freeze. Neither report establishes that the lease expired.

Starting from `6dd28c9977`, exercise solo and multi-machine Pools under concurrent reads, writes and restart. Follow exact owner sends through status, roster projection, cards, brain permits, actor completion, timer watermarks and replica receipts. Preserve explicit transfers and distinguish unavailable authority from expired leases. Keep host-core under 91,495 production lines.

## Audit

- At baseline, `crates/goat2-control/src/store.rs:194-200` serialized every reader with apply. `crates/goat2-host-core/src/core/commands/ws_host/pool_status.rs:42` and `crates/goat2-host-mesh/src/control_plane/roster.rs:170` treated a busy record as missing. The roster path serves both individual lookups and the cards snapshot. The owner tuple must still match at send admission.
- `crates/goat2-host-bot/src/bot/auto_hub/transfer.rs:330-350` required a drained writer gate even for a solo finish without a reserved revision. In `crates/goat2-host-scheduler/src/runner/dispatch.rs:65-74` a failed finish withholds the advanced claim. `crates/goat2-host-core/src/core/actor/bot_write.rs:175-186` waits for finish before returning to the mailbox. Reported stall durations do not establish which await consumed the time. Global command locking was referred to the #6113 lane.
- `475f44f014` already leaves absent local routes at source. A partial or unsafe database, an active conversation and a missing authorized receipt cannot prove a complete replica. GOAT 1 scoped channel exports at `916b5ccc1b2:apps/server/src/channels/channelBotPackages.ts:76-126`. There is no equivalent automatic Raft owner there.
- Design consultation identified a lost grant reply as a counterexample to unconditional thaw. A replayable seal can outlive a process. Preserve uncertain retirement and let only the authorized owner progress.

## Red evidence

The initial solo probe recorded 80 false lease failures in 200 checks and an overlapping finish returned `Hub writes still active`. A broad early return made those probes pass but failed `solo_must_drain_and_verify_the_exact_seal_before_retirement` at `crates/goat2-host-bot/src/bot/auto_hub/transfer/tests.rs:174`. Keep strict drainage for explicit flushes.

With the new fixtures and pre-fix host behavior, the library selection had 18 failures and two passing safeguards. The 256-yield workaround still missed a nested read in `applied_reader_does_not_hide_the_record_from_other_readers` and the solo fixture lost 161 of 200 checks. The owner and a concurrent turn both needed a working lease. An enrolled restart failed with a stale refusal. The busy and cancelled joins left admission frozen. The multi-voter timer ran its claim callback once before it reported contention. A disconnected Slack installation without the optional managed table, a dangling imported reference and an idle provider switch each stopped export. Lost grant recovery and an already supported missing route passed before the fix.

Both `fleet_auto_hub` cases failed the active `BotChanged` snapshot assertion. A second applied-state reader made the cards subscription return zero bots while both the solo and transferred owners advertised two IDs. The test uses the production WebSocket router and also checks a stale tuple, exact-owner sends and individual lookups.

## Build decisions

- Hold the applied-state lock only for a version reference or a synchronous update. Readers pin one version. Apply uses copy-on-write if a reader still needs that version. Raft snapshots compress outside the lock. The synchronous roster, status, forward authorization and permit paths all read an applied version.
- Reconcile the installed owner before peer discovery. A roster change invalidates its stamped permits without revoking the owner. Renew a lapsed local grant once under quorum, then confirm its fence and recheck the owner. The automatic lease lasts 120 seconds, covering a reported 100-second gap with room for the 5-second check margin. Manual leases remain 15 seconds. A deliberate move can wait for the old lease to expire and then one more lease interval on the incoming owner's clock.
- A failed pre-grant drain can reopen the gate it closed. Leave a previous grant, an uncertain seal or unreadable evidence fenced. On restart, verify the local solo record and absence of adoption evidence before releasing an interrupted drain.
- Admission invalidates the old clean revision before local effects. Ordinary completion leaves the existing coordinator to copy the durable revision. Its immutable sender snapshot and per-revision receipt checks allow subsequent writes to supersede an in-flight background copy. Roster publication, timers and channel acknowledgments require explicit sealing.
- An idle switch already selected the new model. Keep the handoff on the source and restore the selected model without provider-local state. Leave unroutable channel history and its dependent rows on the original machine. Partial databases, active runs, conflicting routes and damaged history still stop export.
- The independent plan audit required pre-claim exclusion and identified a separate active-turn receipt wait. By coordination with #6113 that lane handles actor receipt timing and the global command lock. This lane handles the work an ordinary finish awaits.

## Review

The first code review found three P1s. A timer could lose its occurrence if a new producer superseded its snapshot before the receipt arrived. An owner-local connector could commit deduplication after accepting a turn without a clean receipt. A founder could lose write admission as soon as it reserved an invitation, even if no learner joined. The tests block a receiver, disconnect the replica service while retaining Raft quorum, and hold a joiner's ticket through the invitation.

A separate authorized peer test sent a stale switch. It returned `Fleet Hub authorization unavailable` even though the remote service reported `hub_refused`. The caller should distinguish that fixed refusal after verifying the sender and grant, without forwarding peer-supplied text.

All three first-round regressions failed before the changes. A pending invitation produced `no independent Hub replica available`, the timer let a writer in during the copy, and a delivery succeeded without a verified replica. Use actual membership for a solo owner without a grant or pending revision. Only background replication releases its writer gate immediately after capture. A strict seal holds it through replacement, fence confirmation and the Clean check. The owner-local connector seals the accepted input before reporting success.

The second and final review found three more P1s. New tests confirmed each at runtime.

- Two retries after a lost acknowledgment produced three accepted inputs. Check the persisted request key, source and text inside the serialized mailbox. A matching retry can finish the seal without starting another turn. Conflicting content fails.
- The first Telegram message had no persisted route when the sink ran. Reserve the conversation with the existing SQLite insert-or-get operation before delivery. Only commit the deduplication keys after successful delivery to that thread.
- The follower owner returned at applied index 31 while its leader had confirmed the timer fence at 32. Wait for the committed check index using the existing owner confirmation before reading Clean on a follower.

GOAT 1 references for this review were `916b5ccc1b2:apps/server/src/channels/ChannelGateway.ts:523-528,579-585` and `916b5ccc1b2:apps/server/src/scheduledTasks/ScheduledTaskService.ts:917-929`.

## Verification

The implementation commit is `32be9fc28f4150a6b0a312351bfb13617a07b332` on base `6dd28c99779c777e038fead0cda9426963de8ef5`. Focused reruns passed for the blocked receiver, busy invitation, owner without receiver RPC, leader and follower timer claims, concurrent local redelivery and first Telegram mapping.

The WebSocket tests checked exact ID sets and counts before catch-up, matched individual lookups to each profile, rejected a stale roster revision and sent through both bots on the exact revision. They passed on a new solo owner, after reopening the same control directory with an unfinished journal, and after a two-desktop move. The board transfer suite also passed all 11 tests.

With the host integration features enabled, the in-process three-voter network overflowed the caller's stack in the follower-owner test. The trace showed `seal_once`, peer dispatch, receipt verification and another peer dispatch on one stack. Test-only commit `79a44eea01303231ca88280c8903dff40bce84a8` dispatches each peer on its own Tokio task, as a network receiver would. The follower-owner test passed on the default stack.

The concurrent run missed the existing 500 ms scheduler shutdown deadline and received a queued message before the expected fixed Korean response in `bot_runtime`. The scheduler rerun passed 66 tests. A second run of `bot_runtime` passed the language check and timed out waiting for two per-message receipts. These tests use short wall-clock deadlines. Their assertions and deadlines are unchanged. The final `bot_runtime` binary passed all 113 tests together. The full host-bot suite passed all 326.

- Across 22 Rust test binaries, 2,104 passed, zero failed and three were ignored. This includes seven libraries, the four control integration targets, both channel integration targets and the nine host suites below. All seven doc-test targets ran with zero examples.
- The host suites were `board_bot_collab`, `board_mesh_hub`, `bot_model_policy_status`, `bot_provider_fixes`, `bot_runtime`, `fleet_auto_hub`, `mcp_schedule`, `real_bot` and `remote_bots`. The real-provider case was ignored.
- Built with `cargo test --locked --no-run` and ran the resulting test executables through the configured kache runner. After the test-only change, compared executable SHA-256 hashes and reran every changed binary. The totals count each suite once. Ran both channel integration suites separately with `cargo test --locked`.
- `cargo fmt --all --check` passed. `cargo clippy --locked --all-targets` with `-D warnings` passed for control, host, host-bot, host-channels, host-core, host-mesh and host-scheduler.
- `pnpm check:ratchets` passed. Host-core measured 91,492 of 91,495 production lines. The ceiling did not change.
- `scripts/check-layers.py` passed for all 67 crates from both the manifests and Cargo metadata. `scripts/check-discipline.ts` reported zero findings against the base. These are the layer and discipline entry points on this branch.

## Open gaps

NOT RUN: The three ignored tests require a real herdr-core binary, a built Pen service or a signed-in Codex CLI.

NOT RUN: A packaged Windows upgrade and the reporter's physical phone and multi-machine Pool. The local integration tests use isolated data directories. This change does not alter the active-turn receipt wait or the global command lock tracked by #6113.
