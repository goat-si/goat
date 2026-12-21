import type { EnvironmentId } from "@goat2/contracts";

// A machine of a paired host's Pen 2 fleet, as the phone keys it: the paired host (transport) that relays it and the
// machine's node id. Fleet lists (features/fleet) and New Thread (features/threads) share these keys.
const PREFIX = "goat2-fleet-remote:";

export function remoteMachineKey(environmentId: EnvironmentId, nodeId: string): EnvironmentId {
  return `${PREFIX}${encodeURIComponent(environmentId)}:${encodeURIComponent(nodeId)}` as EnvironmentId;
}

export function machineTransportId(key: EnvironmentId): EnvironmentId {
  if (!key.startsWith(PREFIX)) return key;
  const separator = key.indexOf(":", PREFIX.length);
  if (separator < 0) return key;
  try {
    return decodeURIComponent(key.slice(PREFIX.length, separator)) as EnvironmentId;
  } catch {
    return key;
  }
}

export function parseRemoteMachineKey(key: EnvironmentId): { environmentId: string; nodeId: string } | null {
  if (!key.startsWith(PREFIX)) return null;
  const separator = key.indexOf(":", PREFIX.length);
  if (separator < 0) return null;
  try {
    return { environmentId: decodeURIComponent(key.slice(PREFIX.length, separator)), nodeId: decodeURIComponent(key.slice(separator + 1)) };
  } catch {
    return null;
  }
}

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
