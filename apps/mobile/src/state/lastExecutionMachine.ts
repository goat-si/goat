import { normalizeLastExecutionMachine } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { defaultHotShellKvStore } from "../persistence/hot-shell-store";
import { parseRemoteMachineKey } from "../lib/fleetMachineKey";

const listeners = new Set<() => void>();
export function subscribeLastExecutionMachine(notify: () => void) {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
}

const key = (primary: string) => "goat.lastExecutionMachine.v1." + primary;

export function lastExecutionMachine(primary: string | null): string | null {
  if (primary === null) return null;
  try {
    return normalizeLastExecutionMachine(defaultHotShellKvStore.getStringSync(key(primary)));
  } catch {
    return null;
  }
}

// Phone environment ids are node ids. Store the node, never the relay's composite key.
export function rememberExecutionMachine(primary: string | null, environmentId: EnvironmentId) {
  if (primary === null) return;
  const nodeId = parseRemoteMachineKey(environmentId)?.nodeId ?? environmentId;
  try {
    defaultHotShellKvStore.setStringSync(key(primary), nodeId === primary ? "" : nodeId);
  } catch {
    // Device storage is best effort. Never retry a successful start on account of it.
    return;
  }
  for (const listener of listeners) listener();
}
