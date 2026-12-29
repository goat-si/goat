// The host can default to direct when the path is unknown. Require a LAN or Tailscale
// route to label a direct link. Relay paths are explicit. Unknown routes keep the
// generic Connected label (v1 fleetConnection.ts:94 @ 916b5ccc1b2).
import type { MachineStatus } from "@goat2/contracts-rs";

export type KnownMachinePath = "relay" | "lan" | "tailscale";

export function knownMachinePath(status: Pick<MachineStatus, "path" | "directRoute">): KnownMachinePath | null {
  if (status.path === "relay") return "relay";
  if (status.path !== "direct") return null;
  if (status.directRoute === "lan") return "lan";
  if (status.directRoute === "tailscale") return "tailscale";
  return null;
}
