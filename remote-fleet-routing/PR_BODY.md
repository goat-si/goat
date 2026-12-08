## Summary

Fleet already lists and manages every machine of the mesh. Its one per-machine setting surface is the Routing tab's Remote MCP Connect band, and that band only reached this host's local `/api/fleet/remote-mcp/*` routes, so another machine's Remote MCP Connect could only be set up in GOAT on that machine.

With this change the Routing tab gets a "Remote MCP Connect on" choice. For another machine, the band reads and changes that machine's Remote MCP Connect from the home window: status, on/off, default scope, client tokens, revoke, and disconnect & revoke all. That machine makes and keeps its tokens. A new client token is shown here once, for the person to copy into their MCP client.

- **Contracts:** a closed `fleet_routing` frame carries a `FleetRoutingRequest` (`remoteMcpStatus`, `remoteMcpSettings`, `remoteMcpGrant`, `remoteMcpRevoke`, `remoteMcpRevokeAll`) and `machine`. The answer is `fleetRouting`, the route's JSON. Adds `host_status.remoteFleetRouting` (also listed in `packages/goat2-client` `remoteCaps.ts`) and regenerated TS and schema.
- **Capability `ui_remote_settings.fleet_routing/1`:** the home host sends the frame only to an owner that advertises it. Older owners get `remote_outdated` before anything is sent.
- **Owner side:** `PeerRpcBody::UiSettings` calls the same `WsHost` Remote MCP functions as the routes. These calls skip the request-key store, so a new token is never kept there. Every string of the answer passes the peer filter except the new token, which goes back once.
- **Trust:** `ManageSettings` plus `ControlThreads`, because a client token gives an MCP client that machine's threads. Phones get `LocalUiOnly`. A frame without `machine` is refused, because this machine uses its own routes.
- **Web:** `RemoteMcpMachineScope` points the Remote MCP store at the chosen machine through a fetch that maps each route to one `fleet_routing` frame. It switches back to this host when the tab closes. The band's existing hosted-browser-session lock is unchanged. An older home host or an offline machine shows a notice in all nine languages.

Not in this PR: the Tailscale proxy and CLI proxy toggles of the Routing tab for another machine. They read this host's Tailscale probe inside `goat2-host-ws` (`fleet_routing_http.rs`), which the peer executor in `goat2-host-core` cannot reach; serving them needs that probe and the routing validation moved below the ws layer first.

## Verification

- `cargo test -p goat2-host --test remote_fleet_routing`: 5 passed, two hosts over loopback Pen 2.
  - Status answers from B.
  - A scope change from A lands on B and not on A.
  - B's own refusal to make a token without a GOAT cloud account comes back, with no token.
  - Without `ControlThreads` or `ManageSettings`, the frame is refused.
  - Workers, voters and phones are refused, and the frame is `LocalUiOnly` on a phone socket. An owner without the capability answers `remote_outdated`.
- `goat2-contracts`, `goat2-host-peer`, `goat2-host-core --lib remote`, `command_value_stays_small`, `goat2-host-ws`, and `goat2-host` `remote_secrets`, `remote_bots`, `remote_settings` and `admission`: pass. `cargo clippy ... --all-targets -- -D warnings` is clean.
- `apps/web` unit tests for `src/fleet src/settings src/host src/providers`: pass. `RemoteMcpMachineScope.test.tsx` (5) is red on base, where the component doesn't exist; its vanished-selection, late-answer and action-after-vanish tests are red without the review fixes.
- `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- **Local Terra xhigh review:**
  - Round 1 found three P1s in the web layer, all fixed. A chosen machine that drops out of the fleet list stays chosen and reads as unavailable, so this machine's controls never appear in its place.
  - Every Remote MCP store operation is bound to the target and its transport, so a late answer from another machine is dropped.
  - The band is keyed by the chosen machine, so a revealed token is gone after a switch.
  - Round 2 found one more P1, fixed: a revoke confirmed after the chosen machine vanished could reach this host. The band now records the store target before every confirmation and stops if it changed, and an unreachable chosen machine points the store at a target that refuses everything. A test proves this host's routes are never called. Per the two-round cap there is no round 3.

NOT RUN: a live two-machine run in the packaged app with a signed-in GOAT cloud account (minting a real token); the full workspace suite.
