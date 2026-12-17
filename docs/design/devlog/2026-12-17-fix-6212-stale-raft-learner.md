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
