import type { EnvironmentId } from "@goat2/contracts";
import { remoteMachineKey } from "../../lib/fleetMachineKey";

export { machineTransportId, parseRemoteMachineKey, remoteMachineKey } from "../../lib/fleetMachineKey";

export function threadMachineKey(thread: {
  readonly environmentId: EnvironmentId;
  readonly id: string;
  readonly source?: { readonly remoteMachine?: { readonly nodeId: string } };
}): EnvironmentId {
  const machine = thread.source?.remoteMachine;
  if (machine) return remoteMachineKey(thread.environmentId, machine.nodeId);
  const match = /^goat2-remote:([^:]+):.+$/.exec(thread.id);
  if (match) {
    try {
      return remoteMachineKey(thread.environmentId, decodeURIComponent(match[1]!));
    } catch {
      // Malformed IDs remain attributable to their transport.
    }
  }
  return thread.environmentId;
}

export function isRemoteMachineThread(thread: {
  readonly environmentId: EnvironmentId;
  readonly id: string;
  readonly source?: { readonly remoteMachine?: { readonly nodeId: string } };
}): boolean {
  return threadMachineKey(thread) !== thread.environmentId;
}

export function threadMachineLabel(
  thread: { readonly source: { readonly remoteMachine?: { readonly name: string } } },
  pairedLabel: string | null,
): string | null {
  return thread.source.remoteMachine?.name ?? pairedLabel;
}
