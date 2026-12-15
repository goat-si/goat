// Bot Inspector board handoffs (Cycle 06): which of a bot's tasks joined the bot's own board as a non-owner member, as
// threadId -> memberId. One members read per inspector subscription while host_status.boardWs is on; any refusal (no
// board yet, an older host) is an empty map. Read with useSyncExternalStore, no effect.
import { useSyncExternalStore } from "react";
import type { HostClient } from "../../host/client.ts";

type HandoffStore = { readonly subscribe: (notify: () => void) => () => void; readonly snapshot: () => ReadonlyMap<string, string> };

const empty: ReadonlyMap<string, string> = new Map();
const stores = new WeakMap<HostClient, Map<string, HandoffStore>>();

function createHandoffStore(client: HostClient, id: string): HandoffStore {
  let value = empty;
  let generation = 0;
  const listeners = new Set<() => void>();
  let stop: (() => void) | undefined;
  const publish = (next: ReadonlyMap<string, string>) => { value = next; listeners.forEach((listener) => listener()); };
  const start = () => {
    generation += 1;
    let requested = false;
    let enabled = false;
    stop = client.watchHostStatus((status) => {
      enabled = status?.boardWs === true;
      // Boards switched off: forget the answer, and read again if they come back.
      if (!enabled) { requested = false; generation += 1; if (value !== empty) publish(empty); return; }
      if (requested) return;
      requested = true;
      // Only the newest request may publish: an older one settling late is ignored.
      generation += 1;
      const current = generation;
      void client.boardAction({ action: "members", input: { boardId: "brd_" + id, includeInactive: false } }).then((answer) => {
        if (current !== generation || !enabled) return;
        const result = answer.ok ? answer.value?.boardAction : undefined;
        publish(result?.action === "members" ? new Map(result.result.members.filter((m) => m.active && m.origin !== "owner").map((m) => [m.threadKey, m.memberId])) : empty);
      }, () => { if (current === generation) publish(empty); });
    });
  };
  return {
    snapshot: () => value,
    subscribe: (notify) => {
      listeners.add(notify);
      if (listeners.size === 1 && id) start();
      return () => {
        listeners.delete(notify);
        if (listeners.size) return;
        generation += 1;
        stop?.();
        stop = undefined;
        value = empty;
      };
    },
  };
}

function handoffStoreFor(client: HostClient, botThreadId: string | null | undefined): HandoffStore {
  let byThread = stores.get(client);
  if (!byThread) { byThread = new Map(); stores.set(client, byThread); }
  const id = botThreadId ?? "";
  let store = byThread.get(id);
  if (!store) { store = createHandoffStore(client, id); byThread.set(id, store); }
  return store;
}

export function useBoardHandoffs(client: HostClient, botThreadId: string | null | undefined): ReadonlyMap<string, string> {
  const store = handoffStoreFor(client, botThreadId);
  return useSyncExternalStore(store.subscribe, store.snapshot, () => empty);
}
