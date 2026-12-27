// host_status.codeJoins as an external store per client: the machines that wait to join this fleet with a six-digit code.
import type { CodeJoinRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";

const NO_REQUESTS: ReadonlyArray<CodeJoinRequest> = [];
type WaitingStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => ReadonlyArray<CodeJoinRequest> };
const stores = new WeakMap<HostClient, WaitingStore>();
const NONE: WaitingStore = { subscribe: () => () => {}, get: () => NO_REQUESTS };

export function codeJoinRequestsStore(client: HostClient | null): WaitingStore {
  if (client === null) return NONE;
  let store = stores.get(client);
  if (!store) {
    let requests: ReadonlyArray<CodeJoinRequest> = NO_REQUESTS;
    store = {
      subscribe: (cb) =>
        client.watchHostStatus((status) => {
          const next = status?.codeJoins ?? NO_REQUESTS;
          if (JSON.stringify(next) !== JSON.stringify(requests)) requests = next.length === 0 ? NO_REQUESTS : next;
          cb();
        }),
      get: () => requests,
    };
    stores.set(client, store);
  }
  return store;
}
