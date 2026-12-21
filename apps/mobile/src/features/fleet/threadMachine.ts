import type { EnvironmentId } from "@goat2/contracts";
import { threadMachineKey } from "../../lib/fleetMachineKey";

export {
  machineTransportId,
  parseRemoteMachineKey,
  remoteMachineKey,
  threadMachineKey,
} from "../../lib/fleetMachineKey";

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
