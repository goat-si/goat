import { useWebT } from "../../i18n/index.ts";
import { useAction, useProviderEntries } from "../../providers/context.tsx";
import { RemoteProvidersScope } from "../../providers/RemoteProvidersScope.tsx";
import { INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { providerState, title } from "../../providers/view.ts";
import { useScopedHostSettingsFeed } from "../scopedHostSettings.ts";
import { useSettingsMachineScope } from "../settingsScope.tsx";

export function MemoryDreamProviderConsent({ disabled }: { readonly disabled: boolean }) {
  const scope = useSettingsMachineScope()?.scope;
  const machine = scope?.kind === "environment" && !scope.isLocal ? scope.remoteMachine : null;
  const controls = <ConsentControls disabled={disabled} localOnly={scope?.kind === "all"} />;
  return machine ? <RemoteProvidersScope key={machine.nodeId} machine={machine}>{controls}</RemoteProvidersScope> : controls;
}

function ConsentControls({ disabled, localOnly }: { readonly disabled: boolean; readonly localOnly: boolean }) {
  const webT = useWebT();
  const entries = useProviderEntries();
  const { liveSettings, status, savePatch } = useScopedHostSettingsFeed({ localOnly });
  const action = useAction();
  if (status === "loading") return null;
  const authorized = new Set(liveSettings?.memoryDreamAuthorizedProviders);
  const visibleProviders = new Map<string, string>();
  for (const entry of entries ?? []) {
    const auth = entry.probe.auth;
    // A routed provider can be ready without a separate provider sign-in.
    const canAuthorize = (auth.status === "authenticated" || (auth.status === "unknown" && Boolean(auth.endpoint)))
      && providerState(entry).dot === "green";
    if (authorized.has(entry.instanceId) || canAuthorize) {
      visibleProviders.set(entry.instanceId, title(entry));
    }
  }
  // A disconnected or removed provider can still have a saved grant the user needs to revoke.
  for (const id of authorized) {
    if (!visibleProviders.has(id)) visibleProviders.set(id, id);
  }

  const setConsent = (id: string, on: boolean) => {
    if (disabled || status !== "live" || action.busy !== null) return;
    const next = new Set(authorized);
    if (on) next.add(id);
    else next.delete(id);
    void action.run(id, async () => {
      const result = await savePatch({ memoryDreamAuthorizedProviders: [...next] });
      if (!result.ok) throw new Error(result.error);
    });
  };

  return (
    <fieldset style={{ border: 0, padding: 0, margin: 0, display: "grid", gap: 8 }}>
      <legend style={{ ...text(13, INK, 600), padding: 0 }}>
        {webT(localOnly ? "settings.memory.config.dreamConsentLocalTitle" : "settings.memory.config.dreamConsentTitle")}
      </legend>
      <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.memory.config.dreamConsentDescription")}</p>
      {status === "unavailable" ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.memory.config.dreamConsentUnavailable")}</p>
      ) : visibleProviders.size === 0 && entries !== null ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.memory.config.dreamConsentNoProviders")}</p>
      ) : null}
      {Array.from(visibleProviders, ([id, name]) => (
        <div key={id} style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={text(12, INK)}>{name}</span>
          <Toggle label={webT("settings.memory.config.dreamConsentProvider", { provider: name })}
            on={authorized.has(id)} disabled={disabled || status !== "live" || action.busy !== null}
            onChange={(on) => setConsent(id, on)} />
        </div>
      ))}
      {action.error ? <div role="alert" style={text(12, MUTED)}>{action.error}</div> : null}
    </fieldset>
  );
}
