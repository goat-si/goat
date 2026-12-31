// Above the composer for a refused model change or an unsent message.
import { useState, useSyncExternalStore } from "react";
import type { EngineConfig, RuntimeModeKnown } from "@goat2/contracts-rs";
import { GoogleConsent } from "../app-connections/GoogleConsent.tsx";
import { aiTransfer, hostAiTransfer } from "../app-connections/aiTransfer.ts";
import "../app-connections/appConnections.css";
import { Button } from "../components/ui/button.tsx";
import { useClient } from "../host/HostProvider.tsx";
import "../i18n/groups/appConnections.ts";
import "../i18n/groups/workspaceTransfer.ts";
import { localizeHostError, workspaceRefusalMessage } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { useProviderEntries } from "../providers/context.tsx";
import { refreshConnectors, saveGoogleAiConsent, useConnectorsSnapshot } from "../settings/connectors/connectorsStore.ts";
import { requestToggleModelPicker } from "../ui-state/v1ShortcutsDispatch.ts";
import { WorkspaceMarkReview } from "./WorkspaceMarkReview.tsx";
import { workspaceAppNames, type WorkspaceRefusal } from "./workspaceRefusal.ts";

export interface WorkspaceRefusalNoticeProps {
  readonly threadId: string;
  readonly refusal: WorkspaceRefusal;
  readonly engine: Pick<EngineConfig, "modelSelection" | "runtimeMode">;
  readonly selectedModel: Pick<EngineConfig["modelSelection"], "instanceId" | "model"> | null | undefined;
  readonly modePending: boolean;
  /** These three come from the caller: importing their modules here puts the names of about 100 chunks into the first frame. */
  readonly startMode: RuntimeModeKnown | null;
  readonly modelPending: boolean;
  readonly modelChangePending: (threadId: string) => boolean;
  readonly onOpenThread: (id: string) => void;
  readonly onChooseAi?: () => void;
  readonly held: boolean;
  readonly onAllowed: (() => void) | null;
}

function useEmptyChat({ threadId, engine, modePending, startMode, modelPending, modelChangePending, selectedModel, onOpenThread }: WorkspaceRefusalNoticeProps) {
  const client = useClient();
  const t = useWebT();
  const [error, setError] = useState<string | null>(null);
  const pending = useSyncExternalStore(client.subscribeStart, client.isStartPending, client.isStartPending);
  const { instanceId, model } = engine.modelSelection;
  const changing = modePending || selectedModel?.instanceId !== instanceId || selectedModel.model !== model;
  const ready = startMode !== null && !!instanceId && !!model;
  const start = async (button: HTMLElement) => {
    if (!ready || changing || modelChangePending(threadId) || client.isStartPending()) return;
    setError(null);
    // A shared draft can already hold text and files. Omit even an empty text field to avoid starting a turn.
    const result = await client.startThread({ type: "start_thread", kind: "user", modelSelection: { instanceId, model }, runtimeMode: startMode });
    if (!button.isConnected || button.closest("[inert], [hidden]")) return;
    if (result.ok && result.value?.threadId) onOpenThread(result.value.threadId);
    else setError(result.error?.message ? localizeHostError(result.error.message) : t("workspaceTransfer.startFailed"));
  };
  // A bot can show its next model until the current hold resolves. Consent still belongs to the held account.
  return { start, pending: pending || modelPending, ready: ready && !changing, error: ready ? error : t("workspaceTransfer.startFailed") };
}

export function WorkspaceRefusalNotice(props: WorkspaceRefusalNoticeProps) {
  const { threadId, refusal, engine, onChooseAi = () => requestToggleModelPicker(), held, onAllowed } = props;
  const t = useWebT();
  const empty = useEmptyChat(props);
  const [step, setStep] = useState<"offer" | "consent" | "saving" | "failed" | "done">("offer");
  const { instanceId } = engine.modelSelection;
  const to = refusal.instanceId ?? instanceId;
  const snapshot = useConnectorsSnapshot(null, refusal.kind === "consent");
  const host = hostAiTransfer(snapshot.data, null, to);
  const ai = aiTransfer(host, { instanceId: to, model: "" }, useProviderEntries());
  const identified = host?.providerInstanceId === to && !!host.fingerprint && (onAllowed === null || refusal.instanceId !== null);
  const canAllow = identified && refusal.kind === "consent" && refusal.connectors.length > 0 && snapshot.status === "ready"
    && (!held || to === instanceId)
    && (host.policy === "commercial_or_api_confirm" || host.policy === "personal_plan_confirm");
  const done = () => {
    setStep("done");
    onAllowed?.();
  };
  const allow = async () => {
    if (!canAllow || !host.fingerprint) return;
    setStep("saving");
    for (const connector of refusal.connectors) {
      if (!(await saveGoogleAiConsent(connector, host.fingerprint, true)).ok) {
        setStep("failed");
        void refreshConnectors(null);
        return;
      }
    }
    done();
  };

  const busy = empty.pending || step === "saving";
  return (
    <section data-workspace-refusal={refusal.kind} role="alert" className="mb-2 flex flex-col gap-2.5 rounded-lg border border-border bg-card px-3 py-2.5 text-[13px] leading-normal text-foreground">
      <p className="m-0">{workspaceRefusalMessage(refusal)}</p>
      {step === "done" ? (
        <p role="status" className="m-0 text-xs text-muted-foreground">{t(onAllowed === null ? "workspaceTransfer.sendAgain" : "workspaceTransfer.switching")}</p>
      ) : step === "consent" && canAllow ? (
        <GoogleConsent content={workspaceAppNames(refusal.connectors)} ai={ai} disabled={false} agreeLabel="appConnections.google.confirm"
          onAgree={() => void allow()} onCancel={() => setStep("offer")} onSwitchAi={onChooseAi} />
      ) : (
        <>
          <p className="m-0 text-xs text-muted-foreground">
            {refusal.kind === "consent" && !identified && snapshot.status === "ready" && refusal.connectors.length > 0 ? t("workspaceTransfer.cannotAllow") + " " : null}
            {t("workspaceTransfer.newChatDetail")}
          </p>
          <div className="flex flex-wrap items-center gap-2">
            {canAllow ? (
              <Button size="xs" disabled={busy} data-workspace-allow="" onClick={() => setStep("consent")}>
                {t("workspaceTransfer.allow", { name: refusal.receiver })}
              </Button>
            ) : null}
            <Button size="xs" variant={canAllow ? "outline" : "default"} data-workspace-new-chat="" disabled={busy || !empty.ready}
              onClick={(event) => void empty.start(event.currentTarget)}>{t("workspaceTransfer.newChat")}</Button>
            <Button size="xs" variant="outline" disabled={busy || held} data-workspace-other-ai="" onClick={onChooseAi}>{t("workspaceTransfer.otherAi")}</Button>
            <WorkspaceMarkReview threadId={threadId} onCleared={done} />
          </div>
          {held ? <p className="m-0 text-xs text-muted-foreground">{t("workspaceTransfer.switchHeld")}</p> : null}
          {empty.error ? <p role="alert" className="m-0 text-xs">{empty.error}</p> : null}
          {step === "failed" ? <p role="alert" className="m-0 text-xs text-muted-foreground">{t("workspaceTransfer.allowFailed")}</p> : null}
        </>
      )}
    </section>
  );
}
