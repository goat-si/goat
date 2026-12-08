# Fleet-wide machine drain and hidden machines (#4438)

## Goal
`machine.drain`, `machine.cordon`, `machine.uncordon` and `machine.complete_drain` on one hub change the drain
state on the target machine itself, so every hub in the fleet stops (or resumes) placing work there. Retired or
powered-off machines can be hidden from a hub's fleet views (thread lists across hosts, `host.status`, placement,
pickers) and shown again, without forgetting them. #4437 (full decommission) stays out of scope.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `3d5b73bc3f` (2026-12-08).
- Inferred from code at baseline: drain/cordon wrote only the calling hub's registry
  (`crates/goat2-host-core/src/control/machine.rs` `drain_scope_label`: `outbound_only` for a remote nodeId); the
  catalog entries were `hostRoutable: false` (`crates/goat2-host-mcp-catalog/src/catalog/control.json`).
- Inferred: every host already reports its own registry as `PeerHostStatus.drainState` once bound
  (`crates/goat2-host-peer/src/access.rs` `reported_drain_state`; `crates/goat2-host/src/server.rs` binds it), and hubs
  cache it per device (`crates/goat2-host-mesh/src/pen_links/host_status.rs`). So the missing piece was a way for a
  hub to change the target's own registry.
- Inferred: `thread.list` with `allHosts` asks every bound Pen member
  (`crates/goat2-host-core/src/mcp/remote_dispatch/remote_list.rs`), so offline members always land in
  `unavailableHosts`; `machine.forget` drops the binding but nothing hides a machine that may come back.
- GOAT 1 parity: v1 `host.cordon` / `host.drain` / `host.uncordon` (`packages/v1/contracts/src/agentSurface/entries/host.ts`)
  stored state in the hub's fleet database (also hub-local); GOAT 1 had no hide.

## Decisions
- Ordering (review round 2): every remote drain change is a compare-and-set on the target's drain fence, so a request
  that arrives after a later change is refused instead of undoing it.
- New Pen 2 RPC `PeerRpcBody::MachineDrain { action }` (capability `fleet.machine_drain/1`), gated by
  `PeerCapability::ManageSettings` (owner-trusted full peers, same as remote settings writes). The target applies it
  to its own registry; its next host status carries the new `drainState` to every hub.
- `host` (device id, Pen node id, unique name or `local`) added to the four drain tools, `nodeId` now optional;
  `hostRoutable: true`, reconcile `host.status` (host-routable read). Answers carry `scope` (`local` / `fleet` /
  `outbound_only`), `fleetWide` and on fallback `fallbackReason` (`remote_outdated`, `peer_unreachable`, `unknown_outcome`).
- A bound remote nodeId without `host` also goes fleet-wide (the HTTP Fleet controls use nodeId); unbound ids keep
  the old local/outbound behaviour.
- Older or unreachable peers keep the hub-local outbound exclusion. After a fleet-wide success the hub drops its own
  outbound entry for that machine, since the target is authoritative and a stale local entry would mask an undrain
  from another hub.
- Reverse states: `machine.uncordon` reverses cordon, drain and complete_drain (fleet-wide too); `machine.unhide`
  reverses `machine.hide`.
- Hide is a per-hub view flag kept in the binding (`hidden: true` beside `enabled` in the mesh cache), so
  `machine.forget` drops it with the binding. Hidden machines are skipped by the `thread.list` fan-out, `host.status`
  (named in `hiddenHosts`), `machine.placement`; `machine.status` and `FleetMachine.status.hidden` show them.
  An explicit `host` on a call still reaches a hidden machine.
- Out of scope here: `goat2-pen ls` default filtering and `prune-revoked` (Go `pen/` CLI), fleet-wide forget
  tombstones (#4437 decommission).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_feat_4438_fleet_drain_forget | #4438 lane | Rust host + catalog + web and mobile Fleet | 520bf76f85 code tip (pushed 2026-12-08); PR held by the goat2 release freeze |

## Verification Proofs
Observed on the working tree over base 3d5b73bc3f (2026-12-08, Linux VM):
- Red first: with the fleet-wide branch disabled (drain always hub-local) and the hidden filters disabled, the four
  new Pen 2 tests in crates/goat2-host/tests/pen_links_two_hosts/fleet_drain.rs fail (scope outbound_only instead of
  fleet, no fallback fields, worker cordon accepted, hidden peer still asked); restored, they pass. The mobile hidden
  filter test fails with the filter disabled and passes with it.
- cargo test -p goat2-host --test pen_links_two_hosts fleet_drain: 5 passed (hub A drains B and hub C excludes B,
  uncordon/cordon reverse for every hub, cached status agrees right after uncordon; older and unreachable peers keep
  the hub-local exclusion; a lost answer is unknown_outcome with only the safe exclusion; a worker peer is refused;
  hide/unhide across host.status, placement and the allHosts fan-out).
- cargo test (no-fail-fast) over goat2-host-peer, -mesh, -mcp, -mcp-catalog, -contracts, -fleet, -engine-acp,
  -engine-claude, -engine-sdk, -host-ws, -host-api, -host-ports, -host-core, goat2-host: all pass except
  goat2-host service_cli::service_install_is_enabled_without_opt_in (needs a systemd user manager this VM lacks) and
  goat2-host-mesh remote_card_mirror::tests::after_a_dropped_change_no_later_delta_moves_the_disk_cursor_until_a_snapshot
  (flaky on its own, 1 of 5 runs; file untouched here, last changed in 6198134b1d).
- GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated: regenerated MachineStatus.ts and the four
  schemas that embed MachineStatus (hidden only).
- apps/web: vitest src/fleet src/v1/seam/goat2/fleet 19 files / 122 tests passed; tsc passed. apps/mobile:
  useFleetMachines.test.ts 18 passed; tsc passed.
- cargo fmt --all --check clean; pnpm check:ratchets passed (the Fleet control HTTP moved from goat2-host to
  goat2-host-core/src/control/fleet_http.rs, so goat2-host-src-lines dropped); node scripts/check-discipline.ts 0 findings.
- Terra (gpt-6.1-terra xhigh) review round 1: two P1 (a lost answer read as a successful fallback; a failed drop of the
  hub's own exclusion after a fleet-wide uncordon was ignored) and two P2 (stale cached drainState after uncordon;
  fallback notice wording on uncordon). All four fixed with tests above.
- Terra review round 2: P1 (host.status could not tell the target's own state from this hub's exclusion; a late
  request could undo a later change) and two P2 (kept local entry under a restrictive target state; uncordon fallback
  wording). Fixed: host.status entries carry reportedDrainState; the target's drain registry has a fence (process
  epoch + change count); the hub reads it and sends the change with ifFence on the same stream, and the target applies
  it only while the fence is unchanged (drain_changed otherwise, missing_fence without one); localExclusionKept is
  reported; the web notice for a hub-local resume is its own copy (9 locales). Red first: with the fence check
  disabled, fleet_drain::a_late_drain_request_never_undoes_a_later_change_on_the_target fails; restored, 6 of 6 pass.
- Terra verification of the round-2 fixes (not a third round) found the fence still incomplete: a no-op change did
  not move it, and local changes and the fence advance were not under one lock; and the web dropped
  localExclusionKept. Fixed: MachineDrainRegistry::apply_action checks the fence, applies, persists and advances the
  fence under the one states lock every change takes; every accepted request advances it (the background run
  observer only on a change); the web shows a local_kept notice. Tests: fleet_drain::a_no_op_change_still_moves_the_fence_so_an_older_reversal_cannot_pass
  (red with the no-op advance disabled) and fleet_drain::fenced_changes_racing_local_ones_never_both_pass_on_one_fence
  (8 threads, no two fenced changes pass on one fence); 8 of 8 fleet_drain tests pass.
- At 520bf76f85: Linux cargo clippy --workspace --all-targets --locked -- -D warnings exit 0; Windows clippy on
  DESKTOP-7ITA50E, same command, exit 0, no warnings; cargo test --no-fail-fast -p goat2-host-core -p goat2-host-peer
  -p goat2-host -p goat2-host-mcp 3193 passed, 1 failed (service_cli, systemd user manager missing on the VM);
  apps/web fleet vitest 123 passed, typecheck passed; cargo fmt --check clean; check-discipline 0 findings;
  check:ratchets passed. Terra verification of the fence fix: all earlier P1/P2 resolved, no new P0/P1.
- Windows clippy on DESKTOP-7ITA50E at 7e0dd1770a: cargo clippy --workspace --all-targets --locked -- -D warnings exit 0.
- Windows clippy on DESKTOP-7ITA50E at a6bf2fc4e4 found clippy::large_enum_variant (MachineDrainAnswer); fixed by
  boxing; Linux cargo clippy --workspace --all-targets --locked -D warnings then passed.
NOT RUN: GOAT Dev iPhone simulator check for the one-line mobile filter (Linux VM, no simulator).

## Open Gaps
- Mobile shows no Hide/Show action yet; hidden machines are only left out of its machine list (hub-side flag).
- GOAT 1 also moved goal attempts off a draining host between runs (v1 host.drain); not part of #4438.
- goat2-pen ls default filter and prune-revoked (Go pen/ CLI) and fleet-wide forget tombstones (#4437) remain open.

