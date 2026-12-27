// Whether this computer may be offered another GOAT machine on the tailnet (CodeJoinGate.tsx): what the host can do, whether the
// computer is alone in its fleet, and whether the person put the offer away.
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client";
import type { MachineIdentityState } from "../identity/machineIdentity.ts";

export const CODE_JOIN_DISMISSED_KEY = "goat2.codeJoin.dismissed";

export function readCodeJoinDismissed(): boolean {
  try {
    return globalThis.localStorage?.getItem(CODE_JOIN_DISMISSED_KEY) === "1";
  } catch {
    return false;
  }
}

export function identityIsAlone(state: MachineIdentityState): boolean {
  return state.status === "ready" &&
    !state.identity.needsConfirmation &&
    state.identity.account === "anonymous" &&
    state.identity.machines <= 1 &&
    state.identity.machineName != null;
}

type CapabilityStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => boolean };
const capabilityStores = new WeakMap<HostClient, Record<string, CapabilityStore>>();
const NONE: CapabilityStore = { subscribe: () => () => {}, get: () => false };

/** host_status.codeJoin / tailnetPeers as an external store per client (as useAddMachine reads sshConnect). */
function capabilityStore(client: HostClient, field: "codeJoin" | "tailnetPeers"): CapabilityStore {
  const byField = capabilityStores.get(client) ?? {};
  capabilityStores.set(client, byField);
  const existing = byField[field];
  if (existing) return existing;
  let enabled = false;
  const store: CapabilityStore = {
    subscribe: (cb) => {
      const watch = field === "codeJoin" ? client.watchCodeJoinCapability.bind(client) : client.watchTailnetPeersCapability.bind(client);
      return watch((value) => {
        enabled = value === true;
        cb();
      });
    },
    get: () => enabled,
  };
  byField[field] = store;
  return store;
}

export function useCodeJoinCapability(client: HostClient | null, field: "codeJoin" | "tailnetPeers"): boolean {
  const store = client ? capabilityStore(client, field) : NONE;
  return useSyncExternalStore(store.subscribe, store.get, store.get);
}
