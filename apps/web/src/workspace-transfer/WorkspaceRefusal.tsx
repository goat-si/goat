// Which refusal of this chat to show, if any. The notice is its own chunk: most chats never need it, and until it is there
// the host's reason stands in for it.
import { createElement, type ReactNode } from "react";
import type { MachineRef, RequestOpened } from "@goat2/contracts-rs";
import { deferredSurface } from "../deferredSurface.ts";
import { webT } from "../i18n/index.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import type { WorkspaceRefusalNoticeProps } from "./WorkspaceRefusalNotice.tsx";
import { refusedSwitch, setRefusedSwitch, useRefusedSwitch, workspaceAppNames, workspaceRefusalOfText } from "./workspaceRefusal.ts";

const REASON = { blocked: "hostError.workspaceBlocked", consent: "hostError.workspaceConsent" } as const;

const words = ({ refusal }: WorkspaceRefusalNoticeProps) =>
  createElement("p", { role: "alert", className: "mb-2 text-xs text-muted-foreground" }, webT(REASON[refusal.kind], { apps: workspaceAppNames(refusal.connectors), name: refusal.receiver }));

const Notice = deferredSurface<WorkspaceRefusalNoticeProps>(
  () => import("./WorkspaceRefusalNotice.tsx").then((m) => m.WorkspaceRefusalNotice),
  { pending: words, failed: words },
);

/** The composer area is outside [data-v1], where the buttons and utility classes have no styles. */
const Lane = ({ children }: { readonly children: ReactNode }) => <V1Boundary data-composer-lane="">{children}</V1Boundary>;

export function WorkspaceRefusal({ threadId, machine, instanceId, openRequests }: {
  readonly threadId: string;
  /** A chat on another machine is settled there: consent and marks belong to the machine that has the data. */
  readonly machine: MachineRef | null | undefined;
  readonly instanceId: string;
  readonly openRequests: readonly RequestOpened[];
}) {
  const refused = useRefusedSwitch(threadId);
  if (machine) return null;
  if (refused !== null) {
    const again = () => {
      // A pick made since then counts, also when the answer to this one comes late.
      if (refusedSwitch(threadId) !== refused) return;
      setRefusedSwitch(threadId, null);
      refused.again();
    };
    return <Lane><Notice key={"switch:" + threadId} threadId={threadId} refusal={refused.refusal} instanceId={instanceId} onAllowed={again} /></Lane>;
  }
  for (const request of openRequests) {
    const refusal = request.kind === "resend" ? workspaceRefusalOfText(request.context) : null;
    if (refusal !== null) return <Lane><Notice key={request.requestId} threadId={threadId} refusal={refusal} instanceId={instanceId} onAllowed={null} /></Lane>;
  }
  return null;
}
