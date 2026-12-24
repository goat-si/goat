// What the recovery screens need from this computer's own host: whether it takes machine invites, and how many bots it has.
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";

interface Source<T> {
  readonly subscribe: (notify: () => void) => () => void;
  readonly get: () => T;
}
const NO_INVITES: Source<boolean> = { subscribe: () => () => {}, get: () => false };
const NO_BOTS: Source<number> = { subscribe: () => () => {}, get: () => 0 };
const inviteSources = new WeakMap<HostClient, Source<boolean>>();
const botSources = new WeakMap<HostClient, Source<number>>();

function inviteSource(client: HostClient): Source<boolean> {
  let source = inviteSources.get(client);
  if (!source) {
    let enabled = false;
    source = {
      subscribe: (notify) =>
        client.watchMachineInviteCapability((value) => {
          enabled = value === true;
          notify();
        }),
      get: () => enabled,
    };
    inviteSources.set(client, source);
  }
  return source;
}

function botSource(client: HostClient): Source<number> {
  let source = botSources.get(client);
  if (!source) {
    source = { subscribe: (notify) => client.subscribe(notify), get: () => Object.keys(client.getSnapshot().state.bots).length };
    botSources.set(client, source);
  }
  return source;
}

export function useRecoveryHost(): { readonly client: HostClient | null; readonly canInvite: boolean; readonly botCount: number } {
  const client = useOptionalHostClient();
  const invites = client ? inviteSource(client) : NO_INVITES;
  const bots = client ? botSource(client) : NO_BOTS;
  return {
    client,
    canInvite: useSyncExternalStore(invites.subscribe, invites.get, invites.get),
    botCount: useSyncExternalStore(bots.subscribe, bots.get, bots.get),
  };
}
