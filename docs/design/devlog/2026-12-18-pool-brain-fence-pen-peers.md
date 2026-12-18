# Main bot remote writes refused on every Pen 2 peer (#6312)

## Goal

The Pool's main bot dispatches remote writes (`task.create`, `thread.launch`, remote send, stop,
cancel) to every machine of a Pen 2 fleet while it holds a live brain lease, and a stale or
foreign fence is still refused before anything runs (split-brain safety unchanged).

## Baseline & Audit Evidence

Baseline `origin/goat2` `f33db24edf`. Issue #6312 reported both refusals on Nightly
`0.1.0-nightly.20261217.2`. Inferred from reading code, then reproduced (observed) by the tests below:

- **`brain_fence_mismatch` on a Raft voter.** `crates/goat2-host-core/src/mcp/remote_dispatch/peer_entry.rs:476`
  passed the Pen-authenticated `peer.node_id` to `verify_peer_fence`, while the sender's
  `PeerBrainFence.machine` is its GOAT device id (`HeldBrain.machine` = the lease holder machine;
  this machine's id comes from `goat2_fleet::identity::device_id`,
  `crates/goat2-host-core/src/core/host_background.rs:616`). `verify_fence_with` compared them
  (`crates/goat2-host-bot/src/bot/pool_brain.rs:857`) and never matched in production.
  `fleet_hub.rs:130` already maps a Pen node to its bound device. The existing brain tests used one
  string for both ids.
- **`brain_fenced` on a non-voter.** A fleet machine outside the Pool's Raft record (its own solo
  automatic record, or none) has no copy of the sender's lease. In automatic mode
  `auto::accepts_peer` (`pool_brain_auto.rs:388-419`) needs the receiver's own Hub to name the
  sender as main and the receiver as a reservation, so it returned None and
  `pool_brain.rs:912` refused `Fenced { holder: None }` ("no machine holds the Pool's brain").

## Wiring (four layers)

| Layer | Site (PR head) | Before (`f33db24edf`) | After |
|---|---|---|---|
| Wire | `goat2-host-peer/src/peer.rs:368` | no way to confirm a fence remotely | capability `remote_dispatch.brain_fence_confirm/1`, advertised |
| Wire | `goat2-host-peer/src/rpc/body.rs:588` | none | `PeerRpcBody::BrainFenceConfirm { fence }` (`brain_fence_confirm`) |
| Wire | `goat2-host-peer/src/rpc.rs:87` | none | reply `BrainFenceConfirmation`: `live { remainingMs }` or `fenced { holder }` |
| Wire | `goat2-host-peer/src/rpc.rs:256`, `access.rs:519` | none | not an agent write, needs `RemoteDispatch` (like origin reports back) |
| Stream gate | `goat2-host-ws/src/ws/peer/rpc.rs:127,361` | none | known op for diagnostics, cut when its stream closes (a read) |
| Host core | `remote_dispatch/peer_entry.rs:476` | hook with the Pen node, 14-line refusal mapping | bot runtime with the Pen node, `refusal.wire()` |
| Host core | `bot/hooks/pool_brain.rs:85` | mapping inlined in peer_entry | `PeerFenceRefusal::wire` shared by both answers, one-line hook removed |
| Host core | `remote_dispatch/peer_dispatch.rs:984` | none | serves `brain_fence_confirm` through `BotRuntime::confirm_own_fence` |
| Host core | `bot/runtime.rs:232` | none | trait method, default refuses `PoolOff` (no bot services) |
| Bot | `goat2-host-bot/src/bot/pool_brain_peer.rs:22` | Pen node compared with the device id | sender resolved, machine match first, then one of two paths |
| Bot | `pool_brain_peer.rs:70` | none | Pen node -> bound device only if bound, authorized and resolving back |
| Bot | `pool_brain_peer.rs:96,119` | own record only, so `brain_fenced` outside it | record lists sender -> `verify_in_record` (unchanged), else `confirm_with_sender` |
| Bot | `pool_brain_peer.rs:148,231` | none | `ask_sender` (hello device, capability, bounded wait), `confirm_own_fence` (own fence only) |

## Decisions

- The receiving logic lives in goat2-host-bot (`pool_brain_peer.rs`), keeping `pool_brain.rs`
  under 1000 lines and goat2-host-core under its `host-core-src-lines` budget. Host core only
  routes the new body. `PeerFenceRefusal` (with its `wire()` mapping), `BrainRefusal` and
  `BrainPermit` are pure and moved verbatim to `goat2-host-ports/src/bot/brain_fence.rs`. They stay
  re-exported at `goat2_host_core::bot::pool_brain`.
- Map the sender by `PeerDialer::bound_peer_identity` and accept the device only when
  `is_bound_peer` holds and `resolve_ui_device(device)` resolves back to the same Pen node, the
  two-way binding `fleet_hub.rs` requires. Otherwise keep the Pen node id, which a fence naming a
  device never matches, so the request is refused as before.
- A receiver whose record lists the sender (voter or learner in `metrics_view`) keeps the strict
  local check, including every automatic Hub authority check. A receiver outside it cannot read the
  lease, so it asks the sending machine for a fresh quorum check of its own fence. The sender runs
  the same `verify_in_record` a member runs and answers what its permit has left. The receiver
  counts that from before it asked and caps it at one lease (`AUTO_BRAIN_TTL_MS`), the rule
  `permit_of` uses, so its deadline ends no later than the sender's own permit. A stale fence is
  refused by the record's quorum. No answer, an older sender without the capability, or a late
  answer all refuse (`brain_unverified`). Nothing runs unconfirmed.
- Trust: the sender answers for its own lease. A full peer could already send an agent write with
  no fence, so the fence exists to stop a stale brain from acting twice. The design doc
  (`docs/design/2026-12-14-fleet-control-plane-auto-hub.md`) assumes honest admitted voters.
- Pool-off receivers (`GOAT2_POOL=0`) still refuse fenced writes (`brain_unverified`), as before.
- Not changed here: the manual-Pool replica push (`peer_dispatch.rs` `PoolReplicaPush` passes
  `peer.node_id` to `pool_sync::receive`) compares the same two namespaces. Automatic Hubs refuse
  version 1 replicas, so it does not affect #6312. It is listed under Open Gaps.

## Review round 1 (gpt-6.3-astra, high, default tier) on `bc2587a4d4`

Verdict BLOCK, 0 P0 / 2 P1, both receiver deadline gaps that existed before this change and became
reachable once fenced writes stopped being refused on every peer:

1. P1, fixed: a remote force stop sent `Msg::ForceStop` without `Msg::Fenced`, and its 500 ms
   fallback tore the session down without checking the deadline
   (`remote_dispatch/peer_thread_ops.rs`). It now goes out fenced (the actor drops it after the
   deadline), the fallback runs only while the deadline holds, and a stop the actor dropped is
   answered `brain_fenced`.
2. P1, fixed: a keyed launch and a direct organize checked the deadline before writing their
   receipt, then acted (`peer_launch.rs`, `peer_send.rs`). Both check again after the receipt
   write. A refused organize removes its receipt and a refused launch keeps its pending receipt,
   so a retry of the same key works.
3. P2, fix forward: the fallback to the raw Pen node id relies on Pen node ids and device ids never
   being equal. Device ids are UUIDs with dashes, and Pen node ids use an alphabet without them.
   A stricter rule (require a binding) would change the existing brain tests' fixtures.

RED for the round-1 fixes (observed): with only the three new checks removed (pause points kept),
`cargo test --locked -p goat2-host-mcp-dispatch --lib issue_6312` failed 3 of 5. The late launch
created a thread, the late organize answered `sequence 3` (pinned), and the late force stop
answered `stopped`. With the checks, 5 of 5 pass. The tests run the deadline out at the exact
point with `brain_deadline::test_clock` and `RemoteDispatchService::pause_at`, without sleeps.

## Review round 2 (same reviewer) on `f9d55c2ca0`

Verdict BLOCK, 0 P0 / 2 P1, both narrower than round 1 and none caused by the round-1 edits:

1. P1, fixed: the force stop fallback checked the deadline once and did not check the named run, so
   a stop naming a run that already ended could tear down a newer run's engine. It now follows the
   local force stop's rule (`still_targeted`: the live session, and the named run still running and
   not ending) and checks the deadline before each of its two teardown steps.
2. P1, fixed: the post-receipt checks still came before real waits (worktree staging, the thread's
   write lock). The commit points check now: thread creation after staging and right before
   `host.create` (a staged workspace is rolled back), and a direct organize inside its
   `append_decided` closure under the publish lock, also for each cascaded side chat.
3. P2, fix forward: a remote force stop answered `pending` keeps no settlement after its wait
   (`peer_thread_ops.rs`), as before this change. P2 raw Pen fallback unchanged (round 1 item 3).

The deadline check stays out of the generic `append_decided`, because the actor scopes the deadline
while it handles a fenced message (`actor/spawn.rs:250`) and would then refuse its own writes.

RED for the round-2 fixes (observed): with the four production files of `f9d55c2ca0` restored,
`cargo test --locked -p goat2-host-mcp-dispatch --lib issue_6312` failed 3 of 8. A thread was
created after the deadline, a direct organize pinned after it, and a stop for an ended run tore the
current run down (1 `force_shutdown`). With the fixes, 8 of 8 pass.

## Review round 3 (same reviewer, focused confirmation) on `8a26051c95`

The round-2 RED cases were confirmed fixed. Verdict BLOCK, 0 P0 / 2 P1 on narrower timing paths:

1. P1, fixed: the force stop fallback checked the deadline before `still_targeted`, which takes the
   session and runtime locks. The deadline is now checked last, after `still_targeted`, before each
   teardown step. NOT RUN: a deterministic test of this order. It needs the fallback blocked inside
   `still_targeted` on a std mutex, which no pause point can observe without a timed sleep.
2. P1, fixed: a remote reparent or unparent (`set_thread_parent` -> `commit_display_parent`)
   bypassed the organize commit check. Its `append_decided` closure now refuses after the deadline
   (`Reason::BrainFenced`). RED observed with `host_publish.rs` of `8a26051c95`: the late move
   landed (`sequence 2`). GREEN with the fix.
3. P3, fixed: the launch maps only the explicit deadline refusal from thread creation to
   `brain_fenced`. Other store errors keep their internal error.

Round 3 goes past the repository's two-round default because the owner's brief requires
0 P0 / 0 P1 before the pull request.

## Review round 4 (same reviewer, focused confirmation) on `205059d3b0`

Force stop resolved, no new P0/P1. One P1 remained, now fixed: the display move checked the deadline
before `display_parent::decide`, which reads ancestor cards through store slot locks. The check now
follows `decide` and comes right before the change event. NOT RUN: a deterministic test that expires
the deadline inside those ancestor reads (no seam reaches the store's slot locks). The organize and
cascade closures were checked: `Decision::events` and `Cascade::side_change` are pure functions of
the card they are given.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/3485bf5b` | #6312 lane | regressions, fix, this entry | regression `546f1097e4`, fix: see the PR head (2026-12-18) |

## Verification Proofs

- RED on the baseline plus the regression commit `546f1097e4` (observed):
  - `cargo test --locked -p goat2-host-bot --lib issue_6312`: FAILED,
    `a_machine_outside_the_hub_record_confirms_the_owners_fence_with_the_owner` panicked with
    `Fenced { holder: None }` (`brain_fenced`, automatic solo record outside the Hub).
  - `cargo test --locked -p goat2-host-mcp-dispatch --lib issue_6312`: 2 FAILED, both with
    `PermissionDenied` / `brain_fence_mismatch` "the request carries the brain fence of m-solo, not
    of the machine that sent it" (a receiver in the sender's record, and a manual-record receiver
    outside it, where the machine check runs before the record lookup).
- GREEN on the reviewed code `9072852a24` (observed): `cargo test --locked -p goat2-host-mcp-dispatch
  --lib issue_6312` 9 passed; `cargo test --locked -p goat2-host-bot --lib issue_6312` 1 passed.
- Focused suites on `9072852a24` (observed): goat2-host-peer 82 passed, goat2-host-ports 393 passed,
  goat2-host-ws `peer` 62 passed, goat2-host-bot `pool` 112 passed, goat2-host-core
  `remote_dispatch` 48 passed, goat2-host-mcp-dispatch `brain_tests` 19 passed.
- `cargo clippy --locked -p goat2-host-peer -p goat2-host-ports -p goat2-host-ws -p goat2-host-core
  -p goat2-host-bot -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings`: clean.
  `cargo fmt --check`, `python3 scripts/check-layers.py --manifests` and the cargo-metadata mode,
  `pnpm check:ratchets` (host-core 91465 of 91495, files over 1000 lines 134 of 134),
  `node scripts/check-discipline.ts f33db24edf HEAD` (0 findings) and `git diff --check`: pass.
- Whole lib suites of goat2-host-core and goat2-host-mcp-dispatch on the shared lane Mac at load
  average 12 to 53 failed with start and wait timeouts in areas this change does not touch (idle
  reclaim, computer-use desk, model policy and others). Run alone (`RUST_TEST_THREADS=2`), the
  failing groups pass on `9072852a24`: mcp-dispatch `pool_brain`, `thread_groups` and the screen
  parity test 33 passed, host-core `model_policy`, `idle_reclaim`, `external_mcp_session` and
  `memory_withdraw` 42 passed. NOT RUN: the whole lib suites on an idle machine.
- Review: gpt-6.3-astra (high, default tier), five rounds, final round 0 P0 / 0 P1 on `9072852a24`.

## Open Gaps

1. P3: `pool_sync::receive` (manual Pool replica push) compares a replica's device id with the
   Pen node id. Next step: resolve the sender with `sender_machine` there, with its own regression.
2. NOT RUN: a live multi-machine Nightly fleet (voter plus non-voters). Covered here by in-process
   hosts over real `/mesh/rpc` WebSockets only.
