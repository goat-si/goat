import type { MachineRef, TurnItem } from "@goat2/contracts-rs";

export const REMOTE_MACHINE_ID_PREFIX = "goat2-remote:";

export function encodeRemoteMachineThreadId(nodeId: string, threadId: string): string {
  return `${REMOTE_MACHINE_ID_PREFIX}${encodeURIComponent(nodeId)}:${threadId}`;
}

export function decodeRemoteMachineThreadId(id: string): { readonly nodeId: string; readonly threadId: string } | null {
  if (!id.startsWith(REMOTE_MACHINE_ID_PREFIX)) return null;
  const rest = id.slice(REMOTE_MACHINE_ID_PREFIX.length);
  const sep = rest.indexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  try {
    const nodeId = decodeURIComponent(rest.slice(0, sep));
    const threadId = rest.slice(sep + 1);
    return nodeId.length > 0 && threadId.length > 0 ? { nodeId, threadId } : null;
  } catch {
    return null;
  }
}

const machines = new WeakMap<object, Map<string, MachineRef>>();

export function rememberRemoteMachine(wire: object, machine: MachineRef | undefined): void {
  if (!machine) return;
  let refs = machines.get(wire);
  if (!refs) { refs = new Map(); machines.set(wire, refs); }
  refs.set(machine.nodeId, machine);
}

export const remoteMachineName = (wire: object, nodeId: string): string | undefined =>
  machines.get(wire)?.get(nodeId)?.name || undefined;

export const wireThread = (id: string, wire?: object) => {
  const remote = decodeRemoteMachineThreadId(id);
  return remote
    ? { threadId: remote.threadId, machine: (wire ? machines.get(wire)?.get(remote.nodeId) : undefined) ?? { nodeId: remote.nodeId, name: remote.nodeId } }
    : { threadId: id };
};

export function scopeRemoteTurnItem(item: TurnItem, threadId: string): TurnItem {
  const remote = decodeRemoteMachineThreadId(threadId);
  return remote && item.threadId === remote.threadId ? { ...item, threadId } : item;
}
