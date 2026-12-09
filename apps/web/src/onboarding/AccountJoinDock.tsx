// Local desktop dock for approving or denying:
// 1) a new machine signing into the same GOAT account on a locked Pen 2 mesh
//    (`host_status.accountJoinApprovals` -> `account_join_answer`), and
// 2) a mobile phone signing into the same GOAT account via OAuth
//    (`host_status.phoneAccountApprovals` -> `POST /api/account/phone-pending/{approve,deny}`).
// Machine and phone approvals stay strictly separated end-to-end: a phone request can never
// call `account_join_answer` or enter `mesh.AdmitAccount`.
// Zero useEffects: uses `useSyncExternalStore` over `client.watchHostStatus`.
import { useState, useSyncExternalStore } from "react";
import type { AccountJoinApprovalRequest, PhoneAccountApprovalRequest } from "@goat2/contracts-rs";
import { answerPhoneAccountApproval } from "../auth/cloudAccountClient.ts";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";

type ApprovalsSnapshot = {
  readonly machines: ReadonlyArray<AccountJoinApprovalRequest>;
  readonly phones: ReadonlyArray<PhoneAccountApprovalRequest>;
};

const EMPTY_SNAPSHOT: ApprovalsSnapshot = { machines: [], phones: [] };

type ApprovalsStore = {
  readonly subscribe: (cb: () => void) => () => void;
  readonly get: () => ApprovalsSnapshot;
};
const stores = new WeakMap<HostClient, ApprovalsStore>();
const NONE: ApprovalsStore = { subscribe: () => () => {}, get: () => EMPTY_SNAPSHOT };

function approvalsStore(client: HostClient): ApprovalsStore {
  let store = stores.get(client);
  if (!store) {
    let snapshot: ApprovalsSnapshot = EMPTY_SNAPSHOT;
    store = {
      subscribe: (cb) =>
        client.watchHostStatus((status) => {
          const machines = status?.accountJoinApprovals ?? EMPTY_SNAPSHOT.machines;
          const phones = status?.phoneAccountApprovals ?? EMPTY_SNAPSHOT.phones;
          if (
            JSON.stringify(machines) !== JSON.stringify(snapshot.machines) ||
            JSON.stringify(phones) !== JSON.stringify(snapshot.phones)
          ) {
            snapshot =
              machines.length === 0 && phones.length === 0
                ? EMPTY_SNAPSHOT
                : { machines, phones };
          }
          cb();
        }),
      get: () => snapshot,
    };
    stores.set(client, store);
  }
  return store;
}

export function AccountJoinDock() {
  const client = useOptionalHostClient();
  const store = client ? approvalsStore(client) : NONE;
  const { machines, phones } = useSyncExternalStore(store.subscribe, store.get, store.get);
  const [answered, setAnswered] = useState<Readonly<Record<string, "allow" | "deny">>>({});
  const [absentIds, setAbsentIds] = useState<ReadonlySet<string>>(() => new Set());

  const answerMachine = async (id: string, accept: boolean) => {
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

  const answerPhone = async (requestId: string, accept: boolean) => {
    setAnswered((prev) => ({ ...prev, [requestId]: accept ? "allow" : "deny" }));
    const result = await answerPhoneAccountApproval(requestId, accept);
    if (result.ok) {
      setAbsentIds((prev) => {
        const next = new Set(prev);
        next.add(requestId);
        return next;
      });
    } else {
      setAnswered((prev) => {
        const next = { ...prev };
        delete next[requestId];
        return next;
      });
    }
  };

  const visibleMachines = machines.filter((request) => !absentIds.has(request.id));
  const visiblePhones = phones.filter((request) => !absentIds.has(request.requestId));
  if (client === null || (visibleMachines.length === 0 && visiblePhones.length === 0)) return null;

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
      {visibleMachines.map((request) => (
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
          onAllow={(id) => void answerMachine(id, true)}
          onDeny={(id) => void answerMachine(id, false)}
        />
      ))}
      {visiblePhones.map((request) => (
        <HomeAdmissionCard
          key={request.requestId}
          request={{
            id: request.requestId,
            machineName: request.name,
            platform: request.platform,
            source: "account",
            sasCode: request.sasCode,
            accountEmail: request.email ?? null,
            fingerprint: request.fingerprint,
          }}
          pendingAction={answered[request.requestId] ?? null}
          onAllow={(id) => void answerPhone(id, true)}
          onDeny={(id) => void answerPhone(id, false)}
        />
      ))}
    </div>
  );
}
