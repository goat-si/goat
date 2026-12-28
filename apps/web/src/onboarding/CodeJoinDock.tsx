// Part 10 #2b (PRD part10 identity.md J4: "기존 기기 입력창 도크에서 허락", lock on by default): a machine waiting to join
// this fleet through this one with a six-digit code (host_status.codeJoins, Pen v1.10 code join) shows as a card in the
// corner of the window (ApprovalCorner.tsx) with the code its own screen shows; Allow admits it once its person confirmed the match too, Deny
// ends its join (code_join_answer). Nothing shows on a host without host_status.codeJoin or with nobody waiting.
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
