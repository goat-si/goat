// host_status.accountJoinApprovals as an external store per client: the computers that wait for this person's answer.
import type { AccountJoinApprovalRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";

const NO_APPROVALS: ReadonlyArray<AccountJoinApprovalRequest> = [];
type ApprovalsStore = {
  readonly subscribe: (cb: () => void) => () => void;
  readonly get: () => ReadonlyArray<AccountJoinApprovalRequest>;
};
const stores = new WeakMap<HostClient, ApprovalsStore>();
const NONE: ApprovalsStore = { subscribe: () => () => {}, get: () => NO_APPROVALS };

export function approvalsStore(client: HostClient | null): ApprovalsStore {
  if (client === null) return NONE;
  let store = stores.get(client);
  if (!store) {
    let requests: ReadonlyArray<AccountJoinApprovalRequest> = NO_APPROVALS;
    store = {
      subscribe: (cb) =>
        client.watchHostStatus((status) => {
          const next = status?.accountJoinApprovals ?? NO_APPROVALS;
          if (JSON.stringify(next) !== JSON.stringify(requests)) {
            requests = next.length === 0 ? NO_APPROVALS : next;
          }
          cb();
        }),
      get: () => requests,
    };
    stores.set(client, store);
  }
  return store;
}
