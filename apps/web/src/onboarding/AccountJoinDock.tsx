// Local desktop dock for approving or denying a new machine signing into the same GOAT account on
// a locked Pen 2 mesh (`host_status.accountJoinApprovals` -> `account_join_answer`).
// Zero useEffects: uses `useSyncExternalStore` over `client.watchHostStatus`.
import { useState, useSyncExternalStore } from "react";
import type { AccountJoinApprovalRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";
import { phoneAccountAdmitsStore } from "./phoneAccountAdmitsStore.ts";

const NO_APPROVALS: ReadonlyArray<AccountJoinApprovalRequest> = [];
type ApprovalsStore = {
  readonly subscribe: (cb: () => void) => () => void;
  readonly get: () => ReadonlyArray<AccountJoinApprovalRequest>;
};
const stores = new WeakMap<HostClient, ApprovalsStore>();
const NONE: ApprovalsStore = { subscribe: () => () => {}, get: () => NO_APPROVALS };

function approvalsStore(client: HostClient): ApprovalsStore {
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

export function AccountJoinDock() {
  const client = useOptionalHostClient();
  const store = client ? approvalsStore(client) : NONE;
  const requests = useSyncExternalStore(store.subscribe, store.get, store.get);
  const phoneAdmits = useSyncExternalStore(
    phoneAccountAdmitsStore.subscribe,
    phoneAccountAdmitsStore.getSnapshot,
    phoneAccountAdmitsStore.getSnapshot,
  );
  const [answered, setAnswered] = useState<Readonly<Record<string, "allow" | "deny">>>({});
  const [absentIds, setAbsentIds] = useState<ReadonlySet<string>>(() => new Set());

  const answer = async (id: string, accept: boolean) => {
    if (client === null) return;
    setAnswered((prev) => ({ ...prev, [id]: accept ? "allow" : "deny" }));
    const result = await client.accountJoinAnswer(id, accept);
    if (!result.ok) {
      setAnswered((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    } else if (result.value.state === "absent") {
      setAbsentIds((prev) => {
        const next = new Set(prev);
        next.add(id);
        return next;
      });
    }
  };

  const answerPhoneAdmit = async (id: string, accept: boolean) => {
    setAnswered((prev) => ({ ...prev, [id]: accept ? "allow" : "deny" }));
    const result = await phoneAccountAdmitsStore.answer(id, accept);
    if (!result.ok) {
      setAnswered((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    } else if (result.state === "absent") {
      setAbsentIds((prev) => {
        const next = new Set(prev);
        next.add(id);
        return next;
      });
    }
  };

  const visibleRequests = requests.filter((request) => !absentIds.has(request.id));
  const visiblePhoneAdmits = phoneAdmits.filter((request) => !absentIds.has(request.id));
  if (client === null || (visibleRequests.length === 0 && visiblePhoneAdmits.length === 0)) return null;

  return (
    <div
      data-account-join-dock=""
      style={{
        position: "fixed",
        right: 20,
        bottom: 20,
        zIndex: 905,
        display: "flex",
        flexDirection: "column",
        gap: 12,
        maxWidth: 380,
      }}
    >
      {visibleRequests.map((request) => (
        <HomeAdmissionCard
          key={request.id}
          request={{
            id: request.id,
            machineName: request.name,
            platform: "",
            source: "account",
            sasCode: request.id,
            accountEmail: request.email ?? null,
            fingerprint: request.fingerprint,
          }}
          pendingAction={answered[request.id] ?? null}
          onAllow={(id) => void answer(id, true)}
          onDeny={(id) => void answer(id, false)}
        />
      ))}
      {visiblePhoneAdmits.map((phoneReq) => (
        <HomeAdmissionCard
          key={`phone-${phoneReq.id}`}
          request={{
            id: phoneReq.id,
            machineName: phoneReq.deviceName,
            platform: phoneReq.platform,
            source: "account",
            sasCode: phoneReq.code,
            accountEmail: phoneReq.email ?? null,
            fingerprint: phoneReq.fingerprint,
          }}
          pendingAction={answered[phoneReq.id] ?? null}
          onAllow={(id) => void answerPhoneAdmit(id, true)}
          onDeny={(id) => void answerPhoneAdmit(id, false)}
        />
      ))}
    </div>
  );
}
