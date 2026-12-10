// How reachable a terminal's machine is (MUX-3 §3.1): this window's host connection, then for another machine the
// fleet's word on it. A terminal opens only on its own machine, so an offline machine refuses and an unknown or
// waking one waits (@goat2/client decideRemoteSpawn); nothing ever falls back to this machine. Pure.
import type { TerminalHostReach } from "@goat2/client";
import type { FleetMachines } from "./fleetGuard.ts";

export function terminalHostReach(input: {
  readonly connection: "connecting" | "open" | "closed";
  /** The thread's machine; null for this host. */
  readonly nodeId: string | null;
  readonly fleet: FleetMachines;
}): TerminalHostReach {
  if (input.connection !== "open") return "reconnecting";
  if (input.nodeId === null) return "online";
  if (!input.fleet.known) return "waking";
  if (input.fleet.online.has(input.nodeId)) return "online";
  return "offline";
}
