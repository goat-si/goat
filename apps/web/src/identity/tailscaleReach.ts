// Part 10 (PRD part10 identity.md "첫 실행", index.md done condition 2): without a GOAT account Tailscale is how machines
// on different networks reach each other, so a screen that connects machines says so while Tailscale is off on this
// machine. It names Tailscale as the way across networks without claiming nothing else works (the same network still
// connects directly). Nothing shows before the host answered or once the mesh has an account.
import type { MachineIdentityState } from "./machineIdentity.ts";

export type TailscaleOffKey = "fleet.add.tailscaleOff" | "fleet.add.tailscaleMissing";

export function tailscaleOffKey(state: MachineIdentityState): TailscaleOffKey | null {
  if (state.status !== "ready" || state.identity.account !== "anonymous") return null;
  if (state.identity.tailscale === "stopped") return "fleet.add.tailscaleOff";
  if (state.identity.tailscale === "missing") return "fleet.add.tailscaleMissing";
  return null;
}
