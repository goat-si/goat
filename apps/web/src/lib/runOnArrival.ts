import type { DraftSshDestination } from "./draftSshDestination";
import type { EnvironmentOption } from "../components/BranchToolbar.logic";
import { uiText } from "./uiText.ts";

/** How a project gets onto a machine that does not have it yet, picked from Run on. */
export type MachineArrival =
  | { readonly kind: "clone"; readonly remoteUrl: string; readonly destinationPath: string }
  | { readonly kind: "ssh"; readonly destination: DraftSshDestination }
  | { readonly kind: "unavailable"; readonly reason: string };

export interface MachineWithoutProject extends EnvironmentOption {
  readonly arrival: MachineArrival;
}

/**
 * The project's git remote comes first, since a clone leaves a normal project on that
 * machine. Without one, a saved SSH host for that machine copies this device's checkout.
 */
export function resolveMachineArrival(input: {
  readonly connected: boolean;
  readonly canClone: boolean;
  readonly remoteUrl: string | null;
  readonly destinationPath: string;
  readonly sshDestination: DraftSshDestination | null;
  readonly sshBlockedReason: string | null;
}): MachineArrival {
  if (input.connected && input.remoteUrl && input.canClone) {
    return { kind: "clone", remoteUrl: input.remoteUrl, destinationPath: input.destinationPath };
  }
  // SSH reaches the host itself, so it does not need this machine's GOAT connected.
  if (input.sshDestination) {
    return input.sshBlockedReason
      ? { kind: "unavailable", reason: input.sshBlockedReason }
      : { kind: "ssh", destination: input.sshDestination };
  }
  if (!input.connected) return { kind: "unavailable", reason: uiText("fleet.graph.connUnreachable") };
  return {
    kind: "unavailable",
    reason: input.remoteUrl ? uiText("appError.arrivalNoProjects") : uiText("appError.arrivalNoRemote"),
  };
}

export function machineArrivalLabel(arrival: MachineArrival): string {
  switch (arrival.kind) {
    case "clone":
      return uiText("appError.arrivalClone", { path: arrival.destinationPath });
    case "ssh":
      return uiText("appError.arrivalSsh");
    case "unavailable":
      return arrival.reason;
  }
}
