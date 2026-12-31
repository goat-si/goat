// Above the composer for a refused account change or a held send. Most chats never load the actions.
import type { MachineRef, RequestOpened } from "@goat2/contracts-rs";
import { deferredSurface } from "../deferredSurface.ts";
import { isKnownRuntimeMode } from "../composer/providerExecutionModes.ts";
import { workspaceRefusalMessage } from "../i18n/hostErrors.ts";
import { modelChangePending, useModelChangePending } from "../providers/ModelChip.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import type { WorkspaceRefusalNoticeProps } from "./WorkspaceRefusalNotice.tsx";
import { refusedSwitch, setRefusedSwitch, useRefusedSwitch, workspaceRefusalOfText } from "./workspaceRefusal.ts";

const words = ({ refusal }: WorkspaceRefusalNoticeProps) =>
  <p role="alert" className="mb-2 text-xs text-muted-foreground">{workspaceRefusalMessage(refusal)}</p>;

const Notice = deferredSurface<WorkspaceRefusalNoticeProps>(
  () => import("./WorkspaceRefusalNotice.tsx").then((m) => m.WorkspaceRefusalNotice),
  { pending: words, failed: words },
);

export function WorkspaceRefusal({ machine, openRequests, ...chat }: Pick<WorkspaceRefusalNoticeProps, "threadId" | "engine" | "onOpenThread" | "onChooseAi" | "modePending" | "selectedModel"> & {
  /** Consent and marks belong to the machine that has the data. */
  readonly machine: MachineRef | null | undefined;
  readonly openRequests: readonly RequestOpened[];
}) {
  const { threadId } = chat;
  const refused = useRefusedSwitch(threadId);
  const modelPending = useModelChangePending(threadId);
  if (machine) return null;
  const { runtimeMode } = chat.engine;
  const held = openRequests.some((r) => r.kind === "resend");
  const notice = (requestId: string | null, refusal: WorkspaceRefusalNoticeProps["refusal"], onAllowed: (() => void) | null) => (
    <V1Boundary data-composer-lane="">
      <Notice key={JSON.stringify([threadId, requestId, refusal, chat.engine.modelSelection.instanceId, chat.engine.modelSelection.model, chat.engine.runtimeMode])}
        {...chat} startMode={isKnownRuntimeMode(runtimeMode) ? runtimeMode : null} modelPending={modelPending} modelChangePending={modelChangePending} refusal={refusal} held={held} onAllowed={onAllowed} />
    </V1Boundary>
  );
  for (const request of openRequests) {
    const refusal = request.kind === "resend" ? workspaceRefusalOfText(request.context) : null;
    if (refusal !== null) return notice(request.requestId, refusal, null);
  }
  if (refused !== null) {
    return notice(null, refused.refusal, () => {
      if (refusedSwitch(threadId) !== refused) return;
      setRefusedSwitch(threadId, null);
      if (!held || refused.refusal.instanceId === chat.engine.modelSelection.instanceId) refused.again();
    });
  }
  return null;
}
