// Above the composer when the host kept this chat's Google Workspace data from an AI account: which apps, which account, and
// the ways out. Shown for a refused model change and for a message that was not sent.
import { useState } from "react";
import { GoogleConsent } from "../app-connections/GoogleConsent.tsx";
import { aiTransfer, hostAiTransfer } from "../app-connections/aiTransfer.ts";
import "../app-connections/appConnections.css";
import { Button } from "../components/ui/button.tsx";
import "../i18n/groups/appConnections.ts";
import "../i18n/groups/workspaceTransfer.ts";
import { useWebT } from "../i18n/index.ts";
import { useProviderEntries } from "../providers/context.tsx";
import { saveGoogleAiConsent, useConnectorsSnapshot } from "../settings/connectors/connectorsStore.ts";
import { requestToggleModelPicker } from "../ui-state/v1ShortcutsDispatch.ts";
import { WorkspaceMarkReview } from "./WorkspaceMarkReview.tsx";
import { workspaceAppNames, type WorkspaceRefusal } from "./workspaceRefusal.ts";

export interface WorkspaceRefusalNoticeProps {
  readonly threadId: string;
  readonly refusal: WorkspaceRefusal;
  /** The account the refusal is about when the host did not name it. */
  readonly instanceId: string;
  /** After the person allowed the data or cleared the mark. Null: the held message above is sent with its own button. */
  readonly onAllowed: (() => void) | null;
}

export function WorkspaceRefusalNotice({ threadId, refusal, instanceId, onAllowed }: WorkspaceRefusalNoticeProps) {
  const t = useWebT();
  const [step, setStep] = useState<"offer" | "consent" | "saving" | "failed" | "done">("offer");
  const to = refusal.instanceId ?? instanceId;
  const snapshot = useConnectorsSnapshot(null, true).data;
  const ai = aiTransfer(hostAiTransfer(snapshot, null, to), { instanceId: to, model: "" }, useProviderEntries());
  const vars = { apps: workspaceAppNames(refusal.connectors), name: refusal.receiver };
  const done = () => {
    setStep("done");
    onAllowed?.();
  };
  const allow = async () => {
    if (ai.fingerprint === null) return setStep("failed");
    setStep("saving");
    for (const connector of refusal.connectors) {
      if (!(await saveGoogleAiConsent(connector, ai.fingerprint, true)).ok) return setStep("failed");
    }
    done();
  };

  return (
    <section data-workspace-refusal={refusal.kind} role="alert" className="mb-2 flex flex-col gap-2.5 rounded-lg border border-border bg-card px-3 py-2.5 text-[13px] leading-normal text-foreground">
      <p className="m-0">{t(refusal.kind === "blocked" ? "hostError.workspaceBlocked" : "hostError.workspaceConsent", vars)}</p>
      {step === "done" ? (
        <p role="status" className="m-0 text-xs text-muted-foreground">{t(onAllowed === null ? "workspaceTransfer.sendAgain" : "workspaceTransfer.switching")}</p>
      ) : step === "consent" ? (
        <GoogleConsent content={vars.apps} ai={ai} disabled={false} agreeLabel="appConnections.google.confirm"
          onAgree={() => void allow()} onCancel={() => setStep("offer")} onSwitchAi={() => requestToggleModelPicker()} />
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            {refusal.kind === "consent" ? (
              <Button size="xs" disabled={step === "saving" || snapshot === null} data-workspace-allow="" onClick={() => setStep("consent")}>
                {t("workspaceTransfer.allow", { name: refusal.receiver })}
              </Button>
            ) : null}
            <Button size="xs" variant="outline" data-workspace-other-ai="" onClick={() => requestToggleModelPicker()}>{t("workspaceTransfer.otherAi")}</Button>
          </div>
          {step === "failed" ? <p role="alert" className="m-0 text-xs text-muted-foreground">{t("workspaceTransfer.allowFailed")}</p> : null}
          <WorkspaceMarkReview threadId={threadId} onCleared={done} />
        </>
      )}
    </section>
  );
}
