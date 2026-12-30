// With host_status.codeJoin, both users must confirm the same six-digit code.
// Denying the request ends the join immediately.
import { useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider";
import { codeJoinRequestsStore } from "./codeJoinRequests.ts";
import { ApprovalCorner } from "./ApprovalCorner.tsx";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";

export function CodeJoinDock() {
  const client = useOptionalHostClient();
  const store = codeJoinRequestsStore(client);
  const requests = useSyncExternalStore(store.subscribe, store.get, store.get);
  // An answered request stays listed until its machine confirms or leaves; its card keeps the answer it got.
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
  return (
    <ApprovalCorner
      dock="code"
      waiting={visibleRequests.map((request) => request.id)}
      cards={(onLater) => visibleRequests.map((request) => (
        <HomeAdmissionCard
          key={request.id}
          request={{ id: request.id, machineName: request.name, platform: "", sasCode: request.code }}
          pendingAction={answered[request.id] ?? null}
          onAllow={(id) => void answer(id, true)}
          onDeny={(id) => void answer(id, false)}
          onLater={onLater}
        />
      ))}
    />
  );
}
