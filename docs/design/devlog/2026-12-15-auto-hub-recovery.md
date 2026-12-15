# Auto Hub recovery during rolling upgrades

The owner reported blocked local Bot input, 225 ms AppendEntries timeouts over relay and a missing Slack mapping aborting every replication on the December 15 nightly. Baseline inspected at `198f9b300c1cb683302c3d3812d37555c088d702`.

## Plan and safety audit

* `crates/goat2-host-bot/src/bot/auto_hub/archive.rs:214-245,338-360` includes channel cards outside tabs and requires a route for every such chat. Leave unbound history on its source, exclude it before collecting dependent records and preserve strict validation of files, rows and digests. GOAT 1 at `916b5ccc1b2:apps/server/src/channels/channelBotPackages.ts:76-126` exports scoped fields only.
* `crates/goat2-host-mesh/src/control_plane/handle/config.rs:319-340` disallows static Auto peers and selects direct from an empty iterator. Pen observations at `crates/goat2-host/src/pen_service.rs:993-1010` arrive after OpenRaft starts. Choose relay-safe automatic startup across founder and learner. Preserve explicit presets and complete direct voter configurations.
* `crates/goat2-host-core/src/core/commands/create.rs:78-114` waits for the mailbox receipt. Both admission and finish must work. The peer handshake at `crates/goat2-host-core/src/mcp/remote_dispatch/fleet_hub.rs:376-395` requires the Fleet Hub capability. A mesh connection alone does not prove protocol support or admission. A slow probe can consume the 30 second RPC budget. The reported older peers' actual handshake results are unknown.
* `crates/goat2-control/src/state/hub/transition.rs:174-191,311-377` permits an empty target set only for a sole voter and one learner. Reuse existing nonempty Dirty commands, commit before effects and require fresh receipts to clean. No replicated rule or wire change. The live owner can remain the only copy until recovery, during which offline takeover must stay unavailable. Keep roster publication, explicit moves and background discovery strict.

## Reproduction

Observed with isolated fixtures on the baseline. `cargo test --locked --no-fail-fast -p goat2-host-bot -p goat2-host-mesh --lib -- auto_hub_orphan auto_hub_cold` failed with `no matching channel mapping` and 225 rather than 2250 ms.

`cargo test --locked -p goat2-host-bot --lib auto_hub_owner_accepts` failed on a real SendInput with `brain_fenced` and `no independent Hub replica available` after three OpenRaft voters formed with no Fleet Hub application route.

## Implementation and evidence

Regression commit `f9846b8b37` preceded the implementation at `aeab4bc1f2`. On that implementation, `cargo test --locked -p goat2-host-bot -p goat2-host-mesh --lib -- auto_hub_orphan auto_hub_cold auto_hub_owner_accepts` passed all three cases. The owner test shut down one non-owner, held the other voter's application RPC offline, completed two local turns under one Dirty revision, interrupted a sender seal and required a new revision for the third turn. The surviving receiver then certified a copy containing all three messages. An unconfirmed old seal with only one legal receiver remains fenced until recovery. New and duplicate external input receipts must still observe a sealed fence.

Automatic formation has no fleet-wide direct path proof at startup. One machine's later Pen observations cannot establish every voter pair. Automatic nodes therefore use the longer election window even on a LAN unless supplied with direct path evidence or an explicit transport setting. Older direct-timed voters may campaign during a rolling upgrade. Run matching presets across voters. The control state machine, entry format and OpenRaft presets are unchanged.

NOT RUN: production fleet deployment, live connector access, and a rolling mixed-binary election on real machines. The fixture separates Raft and application connectivity using current binaries.

## Review follow-up

Independent review of `abaec45225` identified three additional refusal paths. On the pre-fix code, `cargo test --locked -p goat2-host-bot --lib -- auto_hub_owner_accepts auto_hub_follower_owner auto_hub_writer_waits` failed three times. A real leadership transfer left the owner unable to reach the new leader's application endpoint. Dropping the final acknowledgment returned UnknownOutcome. Admission immediately failed while the exclusive seal was held. Regression commit `b46cc4475a` records those cases.

Ordinary producers can wait for an exclusive seal. The editor and migration paths still use nonblocking exclusive acquisition. A follower owner may forward only a Dirty reservation through the authenticated Raft channel if application admission is unavailable. The leader checks voter identity, lease and current Hub, the replicated transition validates the reservation and the owner waits for local application before any effect. A lost completion can accept the local turn only after reconfirming the live lease, node, term and exact pending revision. No missing receipt authorizes a clean copy. Older leaders that reject forwarded Dirty still require the original Fleet Hub route.

## Lost replies and queued permits

The second review at `21d4cd2a1e` found that a seal could outlast an actor permit. A dropped Reserve or Complete response could also arrive after the leader had already applied the operation. At `8e62de76dd` the new fixture expired the cached permit while holding the real gate and dropped Complete after dispatch. The sends failed with BrainFenced and UnknownOutcome respectively. The test also drops Reserve on its next turn.

The actor now refreshes only an expired local permit under the original fence. Revocation, caller deadlines and changed authority remain refusals. For uncertain follower RPCs, an indexed quorum fence check and a local apply barrier provide the state used for retry. Only the exact manifest digest, revision, operation, fence and receiver receipts can confirm a lost clean response. An earlier host integration run refused a Fleet Hub switch at `crates/goat2-host/tests/fleet_auto_hub.rs:316`. On `21d4cd2a1e`, the isolated test and the combined host run both passed. The underlying cause of that transient refusal remains unconfirmed.

## Receiver change during reply loss

At `1a955babeb`, dropping the first Complete reply when only one of two receivers returned made `cargo test --locked -p goat2-host-bot --lib auto_hub_follower_owner` fail with `Hub revision changed`. The leader had committed the new target set. Reconcile the exact next revision under the same operation and live fence using the applied quorum index, then run the bounded reseal. The test requires a fresh receipt on that successor from the surviving receiver. Any further churn remains pending for reconciliation.
