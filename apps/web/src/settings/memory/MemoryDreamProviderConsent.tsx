import { useWebT } from "../../i18n/index.ts";
import { useAction, useProviderEntries } from "../../providers/context.tsx";
import { RemoteProvidersScope } from "../../providers/RemoteProvidersScope.tsx";
import { INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { providerState, title } from "../../providers/view.ts";
import { useScopedHostSettingsFeed } from "../scopedHostSettings.ts";
import { useSettingsMachineScope } from "../settingsScope.tsx";

const WILDCARD_OPT_OUT = "!*";

function normalizeConsentEntries(list: readonly string[] | undefined): string[] {
  if (!list) return [];
  const out: string[] = [];
  for (const raw of list) {
    const trimmed = raw.trim();
    if (trimmed && !out.includes(trimmed)) out.push(trimmed);
  }
  return out;
}

/**
 * Matches Rust `DreamModelConsentConfig::set_authorized_providers`:
 * - Empty list `[]` -> default-ON for all connected providers.
 * - `"!<id>"` -> explicitly opted out (wins on conflict).
 * - `"!*"` or legacy positive-only non-empty list -> explicit allowlist.
 * - Opt-out list without `"!*"` -> ON unless `"!<id>"` is present.
 */
export function isProviderAuthorizedForDream(
  list: readonly string[] | undefined,
  providerInstanceId: string,
): boolean {
  const id = providerInstanceId.trim();
  if (!id) return false;
  const entries = normalizeConsentEntries(list);
  if (entries.length === 0) return true;
  if (entries.includes(`!${id}`)) return false;
  if (entries.includes(WILDCARD_OPT_OUT)) return entries.includes(id);
  const hasOptOutSyntax = entries.some((entry) => entry.startsWith("!"));
  if (!hasOptOutSyntax) return entries.includes(id);
  return true;
}

/**
 * Computes the next `memoryDreamAuthorizedProviders` array when toggling `providerInstanceId`
 * ON or OFF, preserving legacy allowlist mode via `"!*"` so disabling the last provider never
 * silently flips back to default-ON `[]`.
 */
export function toggleProviderDreamConsent(
  list: readonly string[] | undefined,
  providerInstanceId: string,
  on: boolean,
): string[] {
  const id = providerInstanceId.trim();
  if (!id) return normalizeConsentEntries(list);
  const entries = normalizeConsentEntries(list);
  const hasOptOutSyntax = entries.some((entry) => entry.startsWith("!"));
  const isAllowlistMode =
    entries.includes(WILDCARD_OPT_OUT) || (entries.length > 0 && !hasOptOutSyntax);

  if (isAllowlistMode) {
    const next = entries.filter((entry) => entry !== id && entry !== `!${id}` && entry !== WILDCARD_OPT_OUT);
    if (on) next.push(id);
    return [WILDCARD_OPT_OUT, ...next];
  }

  const next = entries.filter((entry) => entry !== id && entry !== `!${id}`);
  if (!on) next.push(`!${id}`);
  return next;
}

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
  const savedEntries = normalizeConsentEntries(liveSettings?.memoryDreamAuthorizedProviders);
  const visibleProviders = new Map<string, string>();
  for (const entry of entries ?? []) {
    const auth = entry.probe.auth;
    const stateDot = providerState(entry).dot;
    // Include ready and warning authenticated/routed providers so every provider eligible for
    // dreaming or extraction has a visible opt-out toggle.
    const canAuthorize =
      entry.enabled &&
      entry.probe.installed &&
      (auth.status === "authenticated" || (auth.status === "unknown" && Boolean(auth.endpoint))) &&
      (stateDot === "green" || stateDot === "amber");
    const mentionedInSaved =
      savedEntries.includes(entry.instanceId) || savedEntries.includes(`!${entry.instanceId}`);
    if (canAuthorize || mentionedInSaved) {
      visibleProviders.set(entry.instanceId, title(entry));
    }
  }
  // A disconnected or removed provider can still have a saved grant or opt-out rule; strip leading
  // `!` and never render the `*` wildcard token as a provider row.
  for (const raw of savedEntries) {
    if (raw === WILDCARD_OPT_OUT) continue;
    const id = raw.startsWith("!") ? raw.slice(1) : raw;
    if (id && id !== "*" && !visibleProviders.has(id)) {
      visibleProviders.set(id, id);
    }
  }

  const setConsent = (id: string, on: boolean) => {
    if (disabled || status !== "live" || action.busy !== null) return;
    const next = toggleProviderDreamConsent(savedEntries, id, on);
    void action.run(id, async () => {
      const result = await savePatch({ memoryDreamAuthorizedProviders: next });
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
          <Toggle
            label={webT("settings.memory.config.dreamConsentProvider", { provider: name })}
            on={isProviderAuthorizedForDream(savedEntries, id)}
            disabled={disabled || status !== "live" || action.busy !== null}
            onChange={(on) => setConsent(id, on)}
          />
        </div>
      ))}
      {action.error ? <div role="alert" style={text(12, MUTED)}>{action.error}</div> : null}
    </fieldset>
  );
}
