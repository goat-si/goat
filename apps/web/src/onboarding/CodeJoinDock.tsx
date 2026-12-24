// Part 10 #2b (PRD part10 identity.md J4: "기존 기기 입력창 도크에서 허락", lock on by default): a machine waiting to join
// this fleet through this one with a six-digit code (host_status.codeJoins, Pen v1.10 code join) shows as a card at the
// bottom of the window with the code its own screen shows; Allow admits it once its person confirmed the match too, Deny
// ends its join (code_join_answer). Nothing shows on a host without host_status.codeJoin or with nobody waiting.
import { useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import type { CodeJoinRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { IN_SLOT, useApprovalSlot } from "./approvalSlot.ts";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";

const NO_REQUESTS: ReadonlyArray<CodeJoinRequest> = [];
type WaitingStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => ReadonlyArray<CodeJoinRequest> };
const stores = new WeakMap<HostClient, WaitingStore>();
const NONE: WaitingStore = { subscribe: () => () => {}, get: () => NO_REQUESTS };

function waitingStore(client: HostClient): WaitingStore {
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

export function CodeJoinDock() {
  const client = useOptionalHostClient();
  const store = client ? waitingStore(client) : NONE;
  const requests = useSyncExternalStore(store.subscribe, store.get, store.get);
  // An answered request stays listed until its machine confirms or leaves; its card keeps the answer it got.
  const slot = useApprovalSlot();
  const [answered, setAnswered] = useState<Readonly<Record<string, "allow" | "deny">>>({});
  const [absentIds, setAbsentIds] = useState<ReadonlySet<string>>(() => new Set());
  const answer = async (id: string, accept: boolean) => {
    if (client === null) return;
    setAnswered((prev) => ({ ...prev, [id]: accept ? "allow" : "deny" }));
    const result = await client.codeJoinAnswer(id, accept);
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
  const visibleRequests = requests.filter((request) => !absentIds.has(request.id));
  if (client === null || visibleRequests.length === 0) return null;
  const dock = (
    <div
      data-code-join-dock=""
      style={slot !== null ? IN_SLOT : {
        position: "fixed",
        right: 16,
        bottom: 16,
        zIndex: 900,
        display: "flex",
        flexDirection: "column",
        gap: 12,
        maxWidth: "min(380px, calc(100vw - 32px))",
        maxHeight: "calc(100dvh - 32px)",
        overflowY: "auto",
      }}
    >
      {visibleRequests.map((request) => (
        <HomeAdmissionCard
          key={request.id}
          request={{ id: request.id, machineName: request.name, platform: "", sasCode: request.code }}
          pendingAction={answered[request.id] ?? null}
          onAllow={(id) => void answer(id, true)}
          onDeny={(id) => void answer(id, false)}
        />
      ))}
    </div>
  );
  return slot !== null ? createPortal(dock, slot) : dock;
}
