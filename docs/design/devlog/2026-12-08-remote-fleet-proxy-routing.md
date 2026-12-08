# Remote Fleet > Routing proxy toggles over Pen 2

Follow-up to the Fleet > Routing Remote MCP Connect slice (devlog `2026-12-08-remote-fleet-routing.md`), closing its
"not in this slice" item.

## Design

- The routing logic of `/api/fleet/runtime-status` and `/api/fleet/routing-settings` (endpoint validation, the status
  payload, the fail-closed routing update) moves from `goat2-host-ws` `fleet_routing_http.rs` into
  `goat2-host-kit` `fleet_routing.rs` as pure functions over the settings store and a Tailscale read. The local routes
  call them unchanged (same JSON, same refusals; the ws module re-exports the public names).
- `FleetRoutingRequest` gains `runtimeStatus` and `routingSettings` (an empty `cliProxyEndpoint` clears it). The owner
  answers them with the same kit functions, its own settings and its own Tailscale read, under the same
  `ui_remote_settings.fleet_routing/1` trust (`ManageSettings` plus `ControlThreads`).
- Web: the machine choice moves to the top of the whole Routing section (`RoutingMachineScope`): one choice points both
  the runtime store and the Remote MCP store at that machine (generation-guarded, captured transport, an unreachable
  choice refuses everything), and the section body with its band remounts per choice. The fetch adapter maps the two
  routing routes as well.

## Check

- `cargo test -p goat2-host --test remote_fleet_routing`: 6 passed; the new test reads B's runtime status from A,
  turns B's CLI proxy on with a loopback endpoint (B changes, A does not), has B refuse a non-loopback, non-Tailscale
  endpoint, clears it with an empty endpoint, and refuses a change without `ControlThreads`.
- `goat2-host-ws` fleet routing route tests pass on the moved logic.
- `apps/web` `src/fleet/RoutingMachineScope.test.tsx`: 6 passed (the section reads B's routing through `fleet_routing`).
