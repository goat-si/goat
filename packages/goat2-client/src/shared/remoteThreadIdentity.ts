import type { MachineRef } from "@goat2/contracts-rs";
import { decodeRemoteMachineThreadId } from "../threadIdentity.ts";

// The runtime id codec lives in `@goat2/client` threadIdentity; re-exported for the goat2 runtime's importers.
export {
  REMOTE_MACHINE_ID_PREFIX,
  decodeRemoteMachineThreadId,
  encodeRemoteMachineThreadId,
  scopeRemoteTurnItem,
} from "../threadIdentity.ts";

const machines = new WeakMap<object, Map<string, MachineRef>>();

export function rememberRemoteMachine(wire: object, machine: MachineRef | undefined): void {
  if (!machine) return;
  let refs = machines.get(wire);
  if (!refs) { refs = new Map(); machines.set(wire, refs); }
  refs.set(machine.nodeId, machine);
}

export const wireThread = (id: string, wire?: object) => {
  const remote = decodeRemoteMachineThreadId(id);
  return remote
    ? { threadId: remote.threadId, machine: (wire ? machines.get(wire)?.get(remote.nodeId) : undefined) ?? { nodeId: remote.nodeId, name: remote.nodeId } }
    : { threadId: id };
};
