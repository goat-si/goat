# Remote Fleet > Routing (Remote MCP Connect) over Pen 2

## Goal

Owner direction (coordinator page split, last page): Fleet works for any machine of the mesh from the home window.
Fleet already lists and manages every machine; its one per-machine setting surface is the Routing tab, whose Remote
MCP Connect band (status, on/off, default scope, client tokens, revoke) only reached this host's local
`/api/fleet/remote-mcp/*` routes.

## Design

- Contracts: a closed `fleet_routing` frame with a `FleetRoutingRequest` (`remoteMcpStatus`, `remoteMcpSettings`,
  `remoteMcpGrant`, `remoteMcpRevoke`, `remoteMcpRevokeAll`) and `machine`; answer `fleetRouting` (the route's JSON).
  `host_status.remoteFleetRouting`, also listed in `packages/goat2-client` `remoteCaps.ts`.
- Capability `ui_remote_settings.fleet_routing/1`, `RemoteMachineSurface::FleetRouting`, `remote_outdated` before send.
- Owner: `PeerRpcBody::UiSettings` with `ManageSettings` and `ControlThreads` (a client token gives an MCP client
  that machine's threads). It calls the same `WsHost` Remote MCP functions as the routes, outside the request-key
  store, so a new client token is never kept there; the token goes back once, every other string passes the peer
  filter. Phones: `LocalUiOnly`. A frame without `machine` is refused (this machine uses its routes).
- Web: the Routing tab gets a machine choice above the band. For another machine the Remote MCP store reads and
  changes it through a fetch that maps each route to one `fleet_routing` frame. The hosted browser session lock stays.
  An older home host or an offline machine shows a notice.

## Review

Terra xhigh round 1, three P1s in the web layer, fixed: a chosen machine that drops out of the fleet list stays
chosen and reads as unavailable (never this machine's controls); every Remote MCP store operation is bound to the
target generation and its captured transport, so a late answer from another machine is dropped (A -> B -> A too);
the band is keyed by the chosen machine, so a revealed token is gone after a switch.

Round 2, one P1, fixed: a revoke confirmed after the chosen machine vanished could reach this host. The band now
records the store target before every confirmation and stops if it changed, and an unreachable chosen machine points
the store at a target that refuses everything (a test proves this host's routes are never called). Two-round cap: no
round 3.

## Not in this slice (done in the follow-up, devlog `2026-12-08-remote-fleet-proxy-routing.md`)

The Tailscale proxy and CLI proxy toggles of the Routing tab read this host's Tailscale probe inside
`goat2-host-ws` (`fleet_routing_http.rs`); the peer executor in `goat2-host-core` cannot reach it. Serving them for
another machine needs that probe and the routing validation moved below the ws layer first.

## Check

- `cargo test -p goat2-host --test remote_fleet_routing`: 5 passed (status answers from B; a scope change from A lands
  on B, not on A; B's own refusal to make a token without a GOAT cloud account comes back with no token; without
  `ControlThreads` or `ManageSettings` refused; roles refused; `LocalUiOnly`; older owner `remote_outdated`).
- `apps/web` `src/fleet/RemoteMcpMachineScope.test.tsx`: 5 passed, red on base (the vanished selection, the late answer and the action after the machine vanished are
  red without the review fixes).
