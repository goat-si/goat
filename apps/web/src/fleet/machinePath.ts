// What GOAT 2 can truly say about how the host reaches a machine (PRD part10 done condition 4; lane
// goat2_ts_p10_onboarding_flows slice 2). goat2-host sets MachineStatus.path for every connected remote and falls back to
// "direct" when it never learned the path (crates/goat2-host-mesh/src/pen_links.rs fleet machines:
// active_path_for_node(..).unwrap_or(Direct); production never records a relay or a route), so "direct" alone is not a
// report. A direct link counts only with its route (directRoute lan / tailscale); "relay" is set only from a relay the
// host recorded. Until Pen reports the live path (lane goat2_pen_connection_path_join) a connected machine reads
// "Connected", as GOAT 1's Fleet legend names a link it has no route words for (fleetConnection.ts:94 @ 916b5ccc1b2).
import type { MachineStatus } from "@goat2/contracts-rs";

export type KnownMachinePath = "relay" | "lan" | "tailscale";

export function knownMachinePath(status: Pick<MachineStatus, "path" | "directRoute">): KnownMachinePath | null {
  if (status.path === "relay") return "relay";
  if (status.path !== "direct") return null;
  if (status.directRoute === "lan") return "lan";
  if (status.directRoute === "tailscale") return "tailscale";
  return null;
}
