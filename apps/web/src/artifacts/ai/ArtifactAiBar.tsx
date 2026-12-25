// The person's side of window.goat.ai: one quiet row over an artifact that may ask a model. It asks for consent when the
// page first needs it, says what is left today, and turns AI off for this artifact or pauses it for all of them.
import { useSyncExternalStore } from "react";
import "../../i18n/groups/artifactAi.ts";
import { useWebT } from "../../i18n/index.ts";
import type { ArtifactAiSession } from "./aiSession.ts";

export function ArtifactAiBar({ session }: { readonly session: ArtifactAiSession }) {
  const t = useWebT();
  const view = useSyncExternalStore(session.subscribe, session.getSnapshot, session.getSnapshot);
  const { status, asking, busy } = view;
  if (!status) return null;
  const state = status.paused ? "paused" : status.unavailable ? "unavailable" : status.allowed ? "on" : asking ? "asking" : "off";
  const model = status.model ?? "";
  const button = (op: "allow" | "stop" | "pause" | "resume", label: string, primary = false) => (
    <button type="button" className={primary ? "artifact-primary" : "artifact-action artifact-ghost"} data-artifact-ai-action={op} disabled={busy} onClick={() => void session.act(op)}>{label}</button>
  );
  return (
    <div className="artifact-ai-bar" data-artifact-ai={state} role={state === "asking" ? "alert" : "status"}>
      <div className="artifact-ai-text">
        <span>
          {state === "paused" ? t("artifactAi.paused")
            : state === "unavailable" ? t(status.unavailable === "google_ai_transfer_blocked" ? "artifactAi.workspaceData" : "artifactAi.unavailable")
            : state === "on" ? t("artifactAi.on", { model, count: status.callsLeftToday })
            : state === "asking" ? t("artifactAi.ask", { model })
            : t("artifactAi.off", { model })}
        </span>
        {state === "asking" ? <span className="artifact-ai-note">{t("artifactAi.askNote", { count: status.callsPerDay })}</span> : null}
        {state === "on" && status.changedSinceConsent ? <span className="artifact-ai-note" data-artifact-ai-changed="">{t("artifactAi.changed")}</span> : null}
        {view.failed ? <span className="artifact-ai-note" role="alert">{t("artifactAi.failed")}</span> : null}
      </div>
      {state === "asking" ? <button type="button" className="artifact-action artifact-ghost" data-artifact-ai-action="decline" onClick={() => session.decline()}>{t("artifactAi.decline")}</button> : null}
      {state === "asking" || state === "off" ? button("allow", t("artifactAi.allow"), state === "asking") : null}
      {state === "on" ? <>{button("stop", t("artifactAi.stop"))}{button("pause", t("artifactAi.pause"))}</> : null}
      {state === "paused" ? button("resume", t("artifactAi.resume")) : null}
    </div>
  );
}
