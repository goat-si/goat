import { useEffect, useState } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { updateMemorySettings, type MemoryStatusFeed } from "../host/memory.ts";
import { useWebT } from "../i18n/index.ts";
import { insetPanelStyle, primaryButtonStyle, secondaryButtonStyle, subtitleStyle } from "./onboardingStyles.ts";

export function WelcomePreferences({ onContinue, onBack }: { readonly onContinue: () => void; readonly onBack?: (() => void) | undefined }) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const [feed, setFeed] = useState<MemoryStatusFeed>({ state: "loading", status: null, message: null });
  const [saved, setSaved] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Subscribe to the host's current sharing state.
  useEffect(() => {
    if (!client) { setFeed({ state: "unavailable", status: null, message: null }); return; }
    return client.watchMemoryStatus((next) => { setFeed(next); setSaved(null); });
  }, [client]);

  const ready = client !== null && feed.state === "ready" && feed.status !== null;
  const enabled = saved ?? feed.status?.syncEnabled ?? false;
  const changeSharing = async (next: boolean) => {
    if (!client || !ready || busy) return;
    setBusy(true); setError(null);
    await (async () => {
      try {
        const result = await updateMemorySettings(client, { memorySyncEnabled: next });
        if (result.ok) setSaved(next);
        else setError(result.message);
      } catch (err) {
        setError(err instanceof Error ? err.message : t("welcome.preferences.saveError"));
      }
    })().finally(() => setBusy(false));
  };

  return <section data-onboarding-surface="true" data-welcome-preferences="" className="welcome-preferences">
    <p className="welcome-bubble">{t("welcome.preferences.question")}</p>
    <p style={subtitleStyle}>{t("welcome.preferences.subtitle")}</p>
    <div style={insetPanelStyle}>
      <label style={{ display: "flex", alignItems: "center", gap: 10, fontWeight: 600 }}>
        {ready ? <input type="checkbox" checked={enabled} disabled={busy} onChange={(event) => void changeSharing(event.currentTarget.checked)} /> : null}
        {t("welcome.preferences.memory")}
      </label>
      <p style={subtitleStyle}>{t("welcome.preferences.memoryDescription")}</p>
      {feed.state === "loading" && client ? <p role="status">{t("welcome.preferences.loading")}</p> : null}
      {!ready && (feed.state !== "loading" || !client) ? <p role="status">{t("welcome.preferences.memoryUnavailable")}</p> : null}
      {error ? <p role="alert">{t("welcome.preferences.retry", { error })}</p> : null}
    </div>
    <div style={insetPanelStyle}>
      <strong>{t("welcome.preferences.history")}</strong>
      <p style={subtitleStyle}>{t("welcome.preferences.historyUnavailable")}</p>
    </div>
    <p style={subtitleStyle}>{t("welcome.preferences.usageUnavailable")}</p>
    <p style={subtitleStyle}>{t("welcome.preferences.fullAccess")}</p>
    <div className="welcome-actions" style={{ marginTop: 4 }}>
      {onBack ? <button type="button" disabled={busy} onClick={onBack} style={secondaryButtonStyle}>{t("onboarding.action.back")}</button> : null}
      <button type="button" data-welcome-continue="" disabled={busy} onClick={onContinue} style={{ ...primaryButtonStyle, flex: 1 }}>{t("welcome.preferences.continue")}</button>
    </div>
  </section>;
}
