# Decommission: OpenCodex Child detach and Home revoke before the machine leaves

## Goal

`machine.decommission` retires a machine that may be an ephemeral OpenCodex Child linked over Pen 2
(`opencodex.child_link/1`, #6245; OpenCodex `link.ephemeral/1`, OpenCodex #9736). Today the pipeline tears the machine
down and removes it from the mesh while `ocx-child` may still be attached and the Home still lists the link: the
Child keeps retrying a link whose forward is gone, and the Home keeps a lease record until it expires (up to 30 days).

After this change the hub, before it asks the machine to tear itself down or leave, best effort:

1. asks the machine's GOAT host for its Child link (`opencodex_child_link` `status`) and, when this hub is the Home
   that attached it, detaches it (`detach { linkId }`): `ocx-child detach --expect-link` runs there and the supervised
   `goat2-pen forward` stops;
2. revokes this machine's own OpenCodex Home link(s) to it (`ocx link revoke --link-id <id> --json`, plain: no
   `--force`, no `--purge`), only for ephemeral lease links;
3. records a non-secret summary in the stage receipt (`data.opencodex`).

Neither step blocks the decommission: an unreachable, outdated or refusing machine, a missing OpenCodex or a failed
revoke is recorded and the stage goes on.

## Class

C4: machine decommission (destructive pipeline), a new caller of a peer RPC that starts and stops processes on another
machine, and a new local mutation of OpenCodex Home state. No wire schema changes: the peer RPC, its capability and
`MachineDecommissionRecord` are unchanged (stage `data` is already free JSON).

## Baseline and audit evidence

- Baseline `origin/goat2` `14dfcd596e` (2026-12-17), with #6245.
- Stages: `crates/goat2-host-control-runtime/src/control/decommission/stages.rs` `run_stage` (drain, wait_runs,
  uninstall_wipe = `stage_finalize`, pen_leave, fleet_forget, poweroff_hook). The machine leaves the mesh on its own once
  the hub has read its hand-off receipt inside `stage_finalize` (`machine_side.rs`: reading `plan` is the sign to
  leave); with `uninstall_wipe` skipped, `stage_pen_leave` asks it to leave through `stage_finalize`. So the Child must be
  detached before `stage_finalize` first runs, not at `pen_leave`.
- Raft stale learner removal (#6212): `stage_fleet_forget` -> `forget_control`. Untouched: the cleanup runs before the
  stage body and never changes its outcome or its `raft_member_remaining` failure.
- Child side (#6245): `crates/goat2-host-ports/src/opencodex_child_link.rs` `serve`: status answers the link id only
  to the owner (`owned_by_caller`, verified node, device and proven Noise key); detach needs the owner and the exact link
  id, is idempotent (no session: `detached`) and holds new-work admission (`busy` while runs are active).
- Peer call without host-core: `goat2_host_core::mcp::remote_dispatch::{open_and_handshake_peer_rpc, rpc_round_trip}`
  and `PeerRpcClient::capabilities` are public; `Host::remote_dispatch()` is public. `host-core-src-lines` is at its
  max (91495 / 91495), so no line is added to `goat2-host-core`.
- OpenCodex Home (`opencodex` `origin/dev` `59db2752c`): `structure/remote-link.md` "Ephemeral leases": "No step of
  issue, renew, replacement, expiry or revoke runs SSH, writes a tombstone ... `ocx link revoke --link-id <id>` removes
  such a link through the ordinary client-initiated path". `src/cli/link.ts` `runRevoke`: plain revoke is
  `DELETE /api/link/<id>`, prints `{"linkId"}`, and a link already gone (`link_not_found`) is success.
  `ocx link status --json` lists rows `{id, alias, ..., lease?: {instanceId, generation, expiresAt}}` (the CLI asks
  `?lease=1`, and adds leases offline too). A lease record's alias is its instance id.
- The hub's own OpenCodex is found the way the fleet updater finds it for `home_link_status`
  (`fleet_updater/live_backend_ops.rs`: runtime probe, the install whose command is `ocx`).

## Design

### When

`plan::opencodex_cleanup_stage(options)` (pure, `goat2-fleet::decommission`): the first enabled stage of
`uninstall_wipe`, `pen_leave`, `fleet_forget`, `poweroff_hook`. `run_stage` runs the cleanup at the start of that
stage, before its own body, and merges the summary into the stage outcome's `data` (`opencodex` key; an outcome without
data gets `{"opencodex": ...}`). A retried stage runs it again (every step is idempotent). With none of those stages
enabled (drain only) the machine stays in the mesh and nothing runs. Dry runs change nothing and do not call it.

### Child side (`opencodex_child_link` over Pen 2)

`ChildLinkAnswer` = `Status(OpenCodexChildLinkStatus)` | `Refused(reason)` | `Outdated` | `Unreachable` | `Unknown`
| `TimedOut`. The real call (control-runtime): dial with `open_and_handshake_peer_rpc`, require the answering device to
be the machine, require the capability `opencodex.child_link/1` in its hello (else `Outdated`, nothing sent), one
`rpc_round_trip`, bounded close. Every call is bounded by the hooks' `opencodex_child_wait` (default 90 s: the Child's
own `ocx-child detach` deadline is 60 s).

1. `status {}`: `Detached` -> `not_attached`; attached but `owned_by_caller == false` -> `not_owner` (another Home's
   link: never touched); owned with a link id -> 2.
2. `detach { linkId }`: `Status` -> `detached`; `Refused(r)` -> `failed` with `r` (e.g. `busy` while runs are
   interrupted, `detach_residual`); no answer -> `unreachable`/`unknown`/`timed_out`.

### Home side (this hub's OpenCodex)

`HomeLinksRead` = `NoOpenCodex` | `Links(json)` | `Unreadable`. Candidates are lease rows only (row has `lease`) whose
`id` is the link id the Child reported to its owner, or whose `lease.instanceId` equals the machine's device id
(convention for the Home-side orchestration, next PR: it issues a GOAT machine's ephemeral link with
`--instance-id <deviceId>`). Non-lease rows are never revoked (a plain revoke of an SSH link may contact it over SSH).
Each candidate: `ocx link revoke --link-id <id> --json` (stdin null, bounded by the fleet command timeout); exit 0 with
`{"linkId": <id>}` counts as revoked. Home outcome: `no_opencodex` | `unreadable` | `none` | `revoked` | `partial` |
`failed`, plus `revoked`/`failed` link id lists.

### Summary (stage `data.opencodex`), non-secret by construction

`{"child": {"outcome", "reason"?, "linkId"?}, "home": {"outcome", "revoked": [...], "failed": [...]}}`. Only fixed
tokens, link ids (`lnk_` + 16 hex, validated) and a peer refusal reason reduced to a short token (`[a-z_]{1,64}`, else
`other`). No peer or process text (messages, stderr, `lastError`), no key, token, key id, port or pid is kept. Nothing
is logged beyond `tracing::info!` of outcome tokens and link ids.

### Seams

- `DecommissionHooks` (already "effects outside this host's own state; tests replace them"): new defaulted methods
  `opencodex_child_link(host, device_id, request) -> ChildLinkAnswer` (real Pen 2 call),
  `opencodex_home_links(host) -> HomeLinksRead` and `opencodex_home_revoke(host, link_id) -> Result<(), ()>` (this
  machine's `ocx` through the fleet updater), `opencodex_child_wait()`.
- `FleetBackend`: defaulted `local_home_link_status()` and `local_home_link_revoke(link_id)`, implemented by
  `LiveFleetBackend` like `home_link_status` for the local target; `FleetUpdater` exposes both.
- Pure parts (classification, candidate matching, summary) in `goat2-host-ports::control::decommission` with unit tests.

### Not changed

- `machine.forget` and another hub's `MachineForget`: the machine stays a Pen member there or has already left; once
  its binding is gone the Child's own owner check stops the forward (`owner_revoked`, #6245), and another Home's lease
  record expires on its own (OpenCodex sweep). Covering other Homes needs the Home-side orchestration (next PR).
- `goat2-host-core`, contracts, web and mobile.

## Tests (each fails before the change)

goat2-host `pen_links_two_hosts::fleet_decommission` (hub A decommissions B; fake hooks record calls in order with B's
`start_finalizer` and `pen_leave`):

1. Online Child attached to A: `status` then `detach(lnk)` then Home revoke of `lnk`, all before B's finalizer and leave;
   record `done`, `uninstall_wipe` data `opencodex.child.outcome == "detached"`, `home.revoked == [lnk]`.
2. Child gone (unreachable) and Child hanging (no answer within `opencodex_child_wait`): no detach, Home revokes the lease
   row whose instance id is B's device id; record `done` (the pipeline is not blocked), child `unreachable` / `timed_out`.
3. No link: Child `detached`, Home has no matching lease (and a non-lease row with the same alias is left alone), and a
   hub without OpenCodex: no detach, no revoke, record `done`, home `none` / `no_opencodex`.
4. Secrets: the fake Child refuses with a message holding an `ocx_data_` key and a bearer-like token, its status carries
   a `lastError` with one, and the revoke fails with one: neither the run's answer nor the saved records file contains
   them.
5. Real Pen 2 path: hub A's real `opencodex_child_link` call reaches B's `/mesh/rpc` (B answers `not_pen_member` in this
   harness, which has no Pen delivery): child `refused`/`not_pen_member`, Home revoke still runs, record `done`.
6. Forget-only decommission (`uninstall: false, leaveMesh: false`): the cleanup runs at `fleet_forget`, before the forget,
   and the #6212 control-record outcome is unchanged.

Unit: `opencodex_cleanup_stage` for every option mix; candidate matching (lease only, id or instance id, malformed JSON);
reason token reduction.

## Verification plan

`cargo test -p goat2-fleet decommission`, `-p goat2-host-ports` (decommission), `-p goat2-host-service` (fleet_updater),
`-p goat2-host --test pen_links_two_hosts fleet_decommission`; clippy `-D warnings` on those crates and
goat2-host-control-runtime; `cargo fmt --all --check`; `node scripts/check-ratchets.ts`;
`node scripts/check-discipline.ts origin/goat2 HEAD`; `git diff --check`.
