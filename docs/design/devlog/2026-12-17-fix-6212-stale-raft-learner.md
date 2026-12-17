# Recover a solo Pool after a refused join or forgotten learner (#6212)

## Plan and baseline audit

C4 on `goat/62cc3149`, base `e75a058c83d63bc06a51027a034fbab2add833a6`. The issue reports a stuck bot send and repeated timer failures. Reading the base shows the following.

1. Compare `crates/goat2-host-mesh/src/control_plane/transport.rs:352` with `crates/goat2-host-bot/src/bot/auto_hub/formation.rs:327`. Reuse the live route check before admission and retry existing learners. Roll back failed replication under the automatic membership gate in `crates/goat2-control/src/node/membership/auto.rs:260`. Preserve all voters and pending intents.
2. Release the final protected Hub revision with the current lease before removing a learner. Recheck under the gate. Preserve the two-member rule in `crates/goat2-control/src/state/hub/transition.rs:174`, receipt rules and wire formats across mixed versions. Reject removal of an active owner, target or grantee.
3. Use eligible membership for solo writes and timers in `crates/goat2-host-bot/src/bot/auto_hub/transfer/replication.rs:95`. Recover old installs by pruning unbound learners on leader ticks. Skip detached Pen and retain bound, temporarily offline peers.
4. Follow local, peer and explicit forget through the control handle. Report residual membership from `crates/goat2-host-control-runtime/src/control/decommission/stages.rs:335` so the stage can retry.
5. Bound admission and replication in `crates/goat2-host-core/src/core/actor/bot_write.rs:99` and bot answers including receipts in `crates/goat2-host-core/src/core/commands/create.rs:89`. Distinguish pre-write refusal from uncertain delivery.
6. Prove failures first with isolated Raft and host fixtures and paused mailbox time. Run the five affected suites, Clippy, formatting, ratchets, discipline and whitespace checks. Independent review and publication stay with the coordinator.

GOAT 1 comparison at `916b5ccc1b2` found no Rust matches for `add_learner` or `HubCommand`.

## Red proofs on the base

Observed with new fixtures on the unchanged implementations. The control fixture used OpenRaft RemoveNodes directly to demonstrate the consequence of dropping the last replica. The coordinator fixture called the old tick before the injectable binding check existed. The final tests exercise the checked API and the injected binding states.

- `cargo test -p goat2-control -p goat2-host-mesh --lib --no-fail-fast 6212` exited 101. Control had two failures and mesh had one.
- The bot, decommission and core test executables built for `cargo test -p goat2-control -p goat2-host-mesh -p goat2-host-bot -p goat2-host-control-runtime -p goat2-host-core --lib --no-fail-fast 6212` also failed directly with filter `6212` (two, one, three respectively). The combined run exited 101. It reached the rebuilt mesh binary after the route fix, so the separate two-package run supplies the policy failure.

| Regression | Red line |
| --- | --- |
| `refused_join_6212_rolls_back_and_leader_keeps_committing` | `refused learner retained: leadership not confirmed: timeout after 30s when auto learner reached membership` |
| `removal_6212_releases_protected_dirty_and_preserves_voter` | `last replica remains protected` |
| `policy_6212_refuses_join_before_membership` | `unauthorized learner appended` |
| `timers_6212_ignore_non_hub_learner` | `"Hub writes still active"` |
| `prune_6212_keeps_bound_and_restores_solo_writes_after_forget` | `unbound learner retained` |
| `fleet_forget_6212_removes_learner_and_keeps_voter` | `forgotten learner still present` |
| `admission_6212_times_out_before_mutation` | `bot send still waiting: Elapsed(())` |
| `finish_6212_times_out_with_uncertain_delivery` | `bot send still waiting: Elapsed(())` |
| `receipt_6212_never_arrives` | `bot send still waiting: Elapsed(())` |

## Decisions

- Automatic removal checks the leader, membership and intent under the format gate. When release is needed, it drops the guard before proposing Dirty and repeats all checks under a fresh guard. This extra initial guarded read avoids proposing for a voter or pending transition. Rollback compares both the leader and the membership log ID and rechecks replication progress. A retried Join skips only voters.
- The handle calls the same route policy as the transport. Durable Pen bindings drive leader pruning. The loss of a watch or a transient authorization refusal cannot evict an existing bound machine by itself.
- Peer forget now awaits removal through the existing asynchronous runtime port. The initiator allows three seconds for local removal or a membership notification from another leader. Voters keep their vote. No changes to persisted commands or state-machine apply rules.
- The 30-second deadline covers the whole mailbox admission, including both ownership checks. The 60-second finish deadline reports uncertainty to retained receipts. A single 120-second budget covers bot answer and receipt. Non-bot sends retain their original wait. Paused-time fixtures inject stalls per host without a child process.

## Implementation and audit

Local commit `1d1c59bdc3cfde362426cf5bf25ea94f572a1c3c` on `goat/62cc3149`. The shared remote-tracking branch advanced during verification. The branch retains the requested merge base.

| Boundary at that commit | Checked behavior |
| --- | --- |
| `crates/goat2-control/src/node/membership.rs:180`, `crates/goat2-control/src/node/membership/auto.rs:323` | Manual removal preserves voting sets. Automatic removal revalidates the applied view and excludes pending promotions, joint voters, prepared targets and grantees. |
| `crates/goat2-host-mesh/src/control_plane/handle.rs:411`, `crates/goat2-host-bot/src/bot/auto_hub/formation.rs:328` | Admission consults the transport policy. Removal resolves the current binding and refreshes membership watchers. |
| `crates/goat2-host-bot/src/bot/auto_hub.rs:611`, `crates/goat2-host-bot/src/bot/auto_hub/transfer/replication.rs:95` | A bound learner is retained. An unbound final replica is released before eviction. A solo owner can take timer claims while another write guard is live. |
| `crates/goat2-host-control-runtime/src/control/decommission/stages.rs:404`, `crates/goat2-host-core/src/mcp/remote_dispatch/peer_dispatch.rs:294` | Both peer operations require settings access. The control record remains unchanged for a grant machine, the stage fails with `raft_member_remaining`, and a retry after abort removes it. |
| `crates/goat2-host-core/src/core/actor/bot_write.rs:25`, `crates/goat2-host-core/src/core/commands/create.rs:67` | A stalled admission is refused. Lost completion evidence yields an unknown outcome. |

The first ratchet check measured 91,532 host-core lines against the 91,495 cap. Consolidating the duplicate decommission and forget dispatch paths and sharing the unavailable response brought the count to 91,488 without changing the ceiling. There were no other users of the two crate-private forwarding functions. The internal runtime trait now awaits peer forget. The wire request is unchanged.

The first focused finish run exposed a fixture race with asynchronous disk work. The final send tests wait for entry to the stalled runtime or the active in-process fake turn before pausing time. The ineligible learner fixture now uses a durable worker marker because startup can advertise its format independently. The stage test waits for committed membership and covers grant refusal before a successful retry. Initial Clippy flagged `.err().expect()` in the fixture and an intermediate compile flagged a temporary borrowed by the commit wait. Both were corrected.

## Verification on the implementation commit

These checks use the same five packages.

```sh
packages=(-p goat2-control -p goat2-host-mesh -p goat2-host-bot -p goat2-host-control-runtime -p goat2-host-core)
```

- `scripts/disk-preflight.sh` passed before builds. The initial check reported 590 GB free and kache 2.4.0 ready. `pnpm install --frozen-lockfile --ignore-scripts` completed from the shared store.
- `RUST_TEST_THREADS=4 cargo test "${packages[@]}" --lib --no-fail-fast -- 6212 peer_forget_and_teardown` passed all nine regressions above and `peer_forget_and_teardown_require_settings_access`. Counts in execution order were 2, 2, 2, 3 and 1, with zero failures and zero ignored.
- `cargo clippy --locked --all-targets "${packages[@]}" -- -D warnings` exited 0, `Finished dev profile`. `cargo fmt --all --check`, `git diff --check` and `git diff --check origin/goat2...HEAD` exited 0. `node scripts/check-discipline.ts origin/goat2 HEAD` reported `discipline: 0 finding(s)`.
- The first `cargo test "${packages[@]}" --no-fail-fast` completed with 1,474 passes and two pre-existing ignores. Some fixture edits landed during the first build, so the final gate is a separate run.
- `RUST_TEST_THREADS=4 cargo test "${packages[@]}" --no-fail-fast` exited 0 on the committed code. A scan of every test result found 1,474 passes, 0 failures and 2 ignored. Control passed 145 unit tests and 23 + 3 + 3 + 5 integration tests. Bot passed 329, control runtime 11, core 641 and mesh 314. The two ignores are listed below.
- `pnpm check:ratchets` exited 0 with `host-core-src-lines 91488 / 91495` and eight ratchets below their ceilings.
- `cargo check --workspace --all-targets --locked -j 4` exited 0, `Finished dev profile`.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test fleet_auto_hub --test pen_links_two_hosts --no-fail-fast -- earlier_founder_joins_richer_desktop fleet_decommission solo_ready_cards` exited 0. Both the solo restart/send and two-desktop Pen enrollment and ownership transfer tests passed. All 12 fleet decommission tests passed, including peer forget and self-refusal. Zero failures or ignores, with 5 and 37 other tests filtered respectively.
- `find target -name '*.dSYM' | wc -l` printed 0. The build directory occupied 13 GB.

## Review and scope

The task is local-only. The coordinator owns any independent review, PR, exact-head Rust CI and post-merge checks. No shared runtime, live data home or external machine was needed for the regressions.

NOT RUN: The ignored `real_hc_launches_the_resumed_cli_with_the_relayed_environment_and_reports_its_exit` and `a_real_node_carries_the_hosts_service_stream_with_no_pipe` smoke tests require separate herdr-core and Pen executables.

NOT RUN: The complete host facade test matrix has 160 integration targets. The selected production-path fixtures cover this change within the per-lane build budget.

NOT RUN: Independent reviewer, live fleet decommission, PR, CI and merge. The implementation assignment excludes dispatch and publication.

## Round two plan and independent review

The coordinator's review of `72a8492472` reported zero P0, six P1 and three P2 findings. Reproduce each against the first implementation before fixing it.

1. Exercise cancellation after commit in `control_plane/handle.rs:445`, lagging retries in `node/membership/auto.rs:289` and manual joint membership in `node/membership.rs:190`. Keep the join task and lifecycle guard alive across RPC cancellation and condition manual removal on the checked membership.
2. Exercise pruning across leadership, binding failures and abandoned joins in `bot/auto_hub.rs:611`. Use a grace period scoped to the leader and recheck live evidence. Reconnect a format-4 learner after claiming timers offline in `auto_hub/transfer.rs:357`.
3. Preserve the existing log format. Use the roster CAS in `state/hub/transition.rs:121` to retire a clean replica. Verify roster edits, flush, connector acknowledgment and recovery after restart. Test the explicit refusal of a roster edit over an unprotected dirty revision.
4. Exercise `control/machine.rs:940` on retry and partial failure. Restrict the timeout in `core/commands/create.rs:113` to an accepted tool send waiting for the Hub. Check delayed scheduled and UI inputs, keeping admission and finish bounds.
5. Repeat the round-one five-package, integration, workspace and hygiene gates on the final code. Local commits only. The coordinator owns independent re-review.

The coordinator observed one load-sensitive round-one mesh failure in `three_voter_cluster_enforces_switch_takeover_confirmation_and_step_down` at `hub_ops_tests.rs:538` (not_current_home vs hub_not_online). It passed three of three isolated reruns. Leave that test untouched.

## Round two fail-first evidence

The first membership run used `cargo test --locked -p goat2-control -p goat2-host-mesh --lib --no-fail-fast -- manual_6212 retry_6212 cancelled_6212` and exited 101 with three failures. The focused rerun with `refused_join_6212` added passed three control tests and one mesh test. The two timeouts took 20.33 s in parallel and the dropped join rolled back in 20.28 s. The code landed locally in `077011da3036`.

The sender run used `cargo test --locked -p goat2-host-core --lib 6212`. Cargo reported two passes and three failures. The other run used `cargo test --locked "${packages[@]}" --lib --no-fail-fast -- clean_6212 dirty_6212 offline_6212 prune_6212 machine_forget_6212` and exited 101 with seven bot failures and one control-runtime failure. The old binding-only callback observed a broken store as empty. The final callback represents unreadable or detached Pen explicitly. The forget fixture extracts the authorized implementation after the existing validation and write gate and exercises the real command and Pen binding table.

| Test | Failure before the corresponding fix | Final run |
| --- | --- | --- |
| `cancelled_6212_join_still_rolls_back` | `cancelled join left committed learner` | Passed |
| `manual_6212_refuses_joint_learner_removal` | `flattened joint configuration` | Passed |
| `retry_6212_retains_lagging_established_learner` | `removed established learner` with an empty learner list | Passed |
| `scheduled_6212_long_turn_records_one_input` | `scheduled turn timed out: Err(Refusal { code: UnknownOutcome` | Passed |
| `ui_6212_waits_for_actor_acceptance` | `timed out before actor acceptance` | Passed |
| `receipt_6212_never_arrives` | `timed out before actor acceptance` | Passed |
| `offline_6212_claims_during_write_and_reseals` | `Hub writes still active` | Passed |
| `clean_6212_last_replica_allows_roster_and_ack_after_restart` | `clean removal created dirty revision` | Passed |
| `dirty_6212_last_replica_allows_ack_but_refuses_roster` | `solo channel acknowledgment: "Hub channel connector unavailable"` | Passed |
| `prune_6212_keeps_delayed_binding` | `evicted without grace` | Passed |
| `prune_6212_keeps_broken_store` | `evicted without grace` | Passed |
| `prune_6212_removes_unbound_after_grace` | `evicted without grace` | Passed |
| `prune_6212_removes_bound_stranded_join` | `stranded learner survived grace` | Passed |
| `machine_forget_6212_reports_partial_and_retries_after_unbinding` | `missing partial outcome` with `Null` instead of `false` | Passed |
| `prune_6212_rechecks_binding_under_gate` | `evicted after rebind` before the additional gate check | Passed |

## Round two decisions and limitations

- The handle moves the lifecycle read guard into the join task. Dropping the RPC waiter leaves catch-up and rollback running. Host shutdown still interrupts the task. The 20-second catch-up budget leaves room inside the 30-second RPC window. A retry that has matched even an older entry cannot undo the established learner. Manual removal compares the leadership and applied membership log ID at append and refuses joint configurations.
- The coordinator remembers separate first observations for a missing binding and a missing Hub admission. Both need a readable cache and explicit unmatched replication. The ten-minute clock restarts on a change of leadership, membership or process. Pen loss clears the evidence. A missing progress sample never establishes a stalled join. The final check reads the binding and replication again. Explicit decommission and forget remain separate from this recovery rule.
- `crates/goat2-host-bot/src/bot/auto_hub/formation.rs:603` checks the local reservation and membership together. A never-matched desktop has no applied membership and falls through to locate and join with the existing assignment. A previously admitted, unbound desktop offline for the whole grace period of a later leadership may retain a stale local membership until it rejoins.
- A sole voting owner with a second offline machine takes the normal shared write path, then checks the topology again and requires the absence of a clean or protected revision before advancing the timer watermark. Receipt requirements return on reconnection.
- `crates/goat2-control/src/state/hub/transition.rs:121` increments the roster revision and clears Clean. Reusing the same mapping preserves every roster entry and tombstone. The owner watcher at `crates/goat2-host-bot/src/bot/auto_hub.rs:580` refreshes the roster permit stamp without revoking unchanged ownership. There is no new Hub command, entry version or apply rule.
- **Known limitation.** When the last learner leaves during a protected dirty write, the owner must retain an unprotected dirty revision. A lone owner can flush and acknowledge channels under its live fence. Roster edits are unavailable until a desktop receives a copy. Clearing Dirty without a receipt would require a control-format decision. See `crates/goat2-host-mesh/src/control_plane/roster.rs:35` and `crates/goat2-control/src/state/hub/transition.rs:129`.
- Only a tool input carrying a caller run waits at most 120 seconds for a Hub receipt after actor acceptance. The 30-second admission and 60-second finish bounds remain. Scheduled sends use the original retained receipt, and UI input waits for the actor so drafts cannot settle early. The scheduled regression uses the scheduler's system input shape at the mailbox and counts actual fake-engine turns.
- An authorized repeat of machine.forget can finish learner cleanup after Pen has removed the binding. Other failures still propagate. A residual learner produces a partial outcome with a retry hint. A voter keeps its vote.

## Round two implementation audit

Local commits `077011da3036`, `518c429910`, `8276ad4409` and `0a24dbb244db` cover membership, sends, forget and Hub recovery. The fixture commit `1ca641e3c211c8a351eada2c2d0348cc08adeef4` moves the connector test helper before the test module after Clippy flagged its location. A first compile exposed four existing direct tick callers. Keeping the grace history in the coordinator task beside the owner history preserved those callers unchanged.

The first focused green run of `cargo test --locked "${packages[@]}" --lib --no-fail-fast -- 6212 peer_forget_and_teardown` passed 4 control, 10 bot, 3 control-runtime, 5 core and 3 mesh tests. This included `unreadable_6212_cache_is_distinct_from_empty` with a real unreadable cache and `prune_6212_never_matched_desktop_rejoins` through the actual formation dispatcher. The delayed-binding fixture injects the prior term into the in-memory evidence and advances paused time through a leadership change.

An additional race test showed a binding could return after the immediate recheck while removal waited for the gate. `cargo test --locked "${packages[@]}" --lib --no-fail-fast -- prune_6212_rechecks scheduled_6212` exited 101 with `prune_6212_rechecks_binding_under_gate` reporting `evicted after rebind`. The strengthened scheduled check passed with exactly one matching InputAccepted event and one engine input. The removal predicate now runs again under the gate before either releasing protection or appending membership.

## Round two verification

The initial gate ran on `1ca641e3c211c8a351eada2c2d0348cc08adeef4`. Tests used isolated homes and the five-package array above. Scheduler and assets were inspected but unchanged.

- `scripts/disk-preflight.sh` exited 0 before the final builds. The initial check reported 565 GB free and kache 2.4.0 ready.
- `cargo clippy --locked --all-targets "${packages[@]}" -- -D warnings` exited 0 with `Finished dev profile` in 17.27 s.
- `RUST_TEST_THREADS=4 cargo test --locked "${packages[@]}" --no-fail-fast` exited 0. The named success lines and suite totals both gave 1,490 passed, 0 failed, 2 ignored, 0 filtered. This includes every red case listed above, the additional gate race, cache, rejoin, round-one membership, receipt and access checks. The unchanged three-voter mesh test passed in this run.

| Package | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| goat2-control | 147 unit + 23 failover + 3 hardening + 3 pool + 5 pool_brain | 0 | 0 |
| goat2-host-bot | 338 | 0 | 0 |
| goat2-host-control-runtime | 12 | 0 | 0 |
| goat2-host-core | 643 | 0 | 1 |
| goat2-host-mesh | 316 | 0 | 1 |

The first selected host integration build and workspace check failed with `queries overflow the depth limit` while computing the dry-run future layout at `crates/goat2-host/tests/pen_links_two_hosts/fleet_decommission.rs:225`. The nested membership future pushed query depth to 130. Commit `e2b92dfcd8663bdaecd2ea795a885bef2d6c69b2` boxes that future inside `forget_control` at `crates/goat2-host-control-runtime/src/control/decommission/stages.rs:420`. No compiler setting or test limit changed.

### Final source verification at e2b92dfcd8

- `cargo fmt --all --check` exited 0. `pnpm check:ratchets` exited 0 with `host-core-src-lines 91486 / 91495`, eight ratchets below their ceilings and no changed ceiling.
- `node scripts/check-discipline.ts e75a058c83 HEAD` reported `discipline: 0 finding(s)`. `git diff --check e75a058c83..HEAD` exited 0.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test fleet_auto_hub --test pen_links_two_hosts --no-fail-fast -- earlier_founder_joins_richer_desktop fleet_decommission solo_ready_cards` exited 0. Both Hub tests passed with five filtered. All 12 decommission tests passed with 37 filtered. Zero failures and zero ignores.
- `cargo clippy --locked --all-targets "${packages[@]}" -- -D warnings` exited 0 with `Finished dev profile` in 4.79 s. `cargo check --workspace --all-targets --locked -j 4` exited 0 with `Finished dev profile` in 1 m 07 s.
- `RUST_TEST_THREADS=4 cargo test --locked "${packages[@]}" --no-fail-fast` exited 0 again. All 1,490 success lines matched the suite totals in the table above. Zero failures, two ignored, none filtered. The three-voter mesh case and the guard race both passed again.
- `scripts/disk-preflight.sh` passed before each final build with 565–573 GB free. `find target -name '*.dSYM' | wc -l` printed 0. `du -sh target` reported 16 GB, over the lane's 15 GB budget. Trimming belongs to kache under the repository's disk rule.

NOT RUN: The two pre-existing ignored herdr-core and Pen smoke tests named above require external binaries. The host facade run used the requested filters. No live fleet was modified.

NOT RUN: Independent round-two re-review, push, PR, labels, CI and merge. The assignment is local-only and prohibits subagents.

## Round three: review follow-up

The second independent review (Astra 6.3, high) marked all six first-round P1s resolved and judged the lone-owner roster limitation a documented follow-up. It found one new P1 and kept P2-2 partly open.

- P1: the production MCP `thread.send` (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_send.rs`) sends `InputWithCeiling` with `caller_run: None` and `creation_source: Mcp`, so the tool-only receipt deadline never applied to it. `crates/goat2-host-core/src/core/commands/create.rs` now also treats the host-set MCP source as a tool call. Scheduled, channel and UI inputs are unchanged. `thread_send_refusal` in `crates/goat2-host-core/src/core/peer_exec.rs` maps `UnknownOutcome` to `unknown_outcome` instead of `thread_not_sendable`.
- P2-2: `auto_add_learner` rolls back only the admission this attempt appended. An existing learner that is behind (for example after an election) is reported and left to the coordinator's sustained-evidence reconciliation.
- Red line before the fix: `mcp_receipt_6212_never_arrives` (production MCP shape) panicked at `crates/goat2-host-core/src/core/actor/bot_write.rs:416` with `bot send still waiting`. It passes after the fix and also asserts the `unknown_outcome` mapping.
- Non-blocking caveat kept for follow-up: a malformed bindings cache that was moved aside counts as readable and empty, so ten minutes of unmatched replication on a new leader could still prune an established offline learner.

Verification: `cargo test --locked -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-control --no-fail-fast` passed every suite except one load flake, `goat2-host-mcp-dispatch mcp::thread_groups::tests::force_stop_answers_when_the_engine_never_stops` (`pending` vs `stopped`, a non-bot thread untouched by this change), which passed 3/3 alone. `cargo clippy --locked --all-targets -p goat2-host-core -p goat2-control -p goat2-host-mcp-dispatch -- -D warnings`, `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts e75a058c83 HEAD` (0 findings) and `git diff --check e75a058c83` passed. The five-package run on `8e18a8c574` passed 1,490 with 0 failures before this follow-up.

## Final verification after rebasing onto origin/goat2

Rebased the branch (before any push or PR) onto `ec9365eff2`, which brought #6229 (#6215). That change added a `release` callback to `transfer::claim_timers`; the two #6212 claim tests in `crates/goat2-host-bot/src/bot/auto_hub/tests.rs` now pass a callback that fails the test if a successful solo or unprotected claim is released. No conflict in production code: #6215 changes the drained branch after a failed seal, #6212 the solo and unprotected admission before it.

- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-control -p goat2-host-mesh -p goat2-host-bot -p goat2-host-control-runtime -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host-scheduler --no-fail-fast`: every suite passed except two tests outside this change. `bot::pool::tests::issue_6215::local_only_routines_never_block_the_bots_other_timers_or_copies` (`crates/goat2-host-bot/src/bot/pool_6215_tests.rs:176`, `left: []`, `right: ["retry"]`) fails identically on unmodified `ec9365eff2` in the shared review worktree, so it is a base failure from #6229. `mcp::thread_groups::tests::force_stop_answers_when_the_engine_never_stops` (a non-bot thread) failed under load and passed 3/3 alone.
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test fleet_auto_hub --test pen_links_two_hosts --no-fail-fast -- earlier_founder_joins_richer_desktop fleet_decommission solo_ready_cards`: 2 and 12 passed, 0 failed.
- `cargo clippy --locked --all-targets` with `-D warnings` on the seven packages, `cargo check --workspace --all-targets --locked -j 4`, `cargo fmt --all --check`, `pnpm check:ratchets` (`host-core-src-lines 91495 / 91495`), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) and `git diff --check origin/goat2 HEAD` passed.
- Independent review (Astra 6.3, high): round 1 0 P0 / 6 P1, round 2 0 P0 / 1 P1, round 3 confirmation APPROVE (0 P0 / 0 P1).

NOT RUN: opt-in and full CI, the other-OS run, the complete goat2-host integration matrix and a live multi-desktop Pool. Known limitation: a lone owner left with an empty-replica dirty revision refuses roster create, archive and restore until another desktop joins and receives a copy; clearing it without a receiver needs a control entry-format decision.
