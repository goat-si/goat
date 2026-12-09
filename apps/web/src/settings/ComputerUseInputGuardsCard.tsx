import { HostErrorText } from "../i18n/HostErrorText";
// Settings > Computer use > Strict input guards card: one Toggle persisting cuaStrictInputGuards
// (host default ON, crates/goat2-contracts/src/settings.rs). Kept apart from the page's enable card.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import type { HostSettingsWithCursor } from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useWebT, webT } from "../i18n/index.ts";
import { FAINT, INK, MUTED, Toggle, text } from "../providers/ui.tsx";
import { useLatestRef } from "../lib/useLatest.ts";
import { ComputerUseStatusPill } from "./ComputerUsePlatformReadinessCard.tsx";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "./scopedHostSettings.ts";

export interface ComputerUseInputGuardsCardProps {
  readonly hostSettings: HostSettingsWithCursor | null;
  readonly settingsStatus: "loading" | "live" | "unavailable";
  readonly unavailableReason?: string | null;
  readonly scopeGeneration?: number;
  readonly savePatch?: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
  /** Merges a saved patch into the latest live settings (never a click-time snapshot). */
  readonly onPatchSaved?: (patch: { readonly cuaStrictInputGuards: boolean }) => void;
  readonly cardStyle: CSSProperties;
}

/** The host's value; a host that does not report the key runs with guards on. */
export function resolveStrictInputGuards(settings: HostSettingsWithCursor | null): boolean {
  return settings?.cuaStrictInputGuards ?? true;
}

export function ComputerUseInputGuardsCard({
  hostSettings,
  settingsStatus,
  unavailableReason,
  scopeGeneration = 0,
  savePatch,
  onPatchSaved,
  cardStyle,
}: ComputerUseInputGuardsCardProps) {
  const t = useWebT();
  const client = useClient();
  const [pending, setPending] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const scopeGenRef = useLatestRef(scopeGeneration);
  const saveSeqRef = useRef(0);

  // oxlint-disable-next-line goat/react-effect-budget -- drop optimistic state when the settings scope changes machine
  useEffect(() => {
    saveSeqRef.current += 1;
    setPending(null);
    setSaving(false);
    setSaveError(null);
  }, [scopeGeneration]);

  const canEdit = settingsStatus === "live";
  const effective = pending ?? resolveStrictInputGuards(hostSettings);
  const title = t("settings.computerUse.inputGuards.title");

  const commit = (next: boolean) => {
    if (!canEdit || saving) return;
    const startGen = scopeGenRef.current;
    const seq = saveSeqRef.current + 1;
    saveSeqRef.current = seq;
    const current = () => scopeGenRef.current === startGen && saveSeqRef.current === seq;
    setSaveError(null);
    setPending(next);
    setSaving(true);
    const patch = { cuaStrictInputGuards: next };
    const send: Promise<string | null> = savePatch
      ? savePatch(patch).then((outcome) => (outcome.ok ? null : outcome.error))
      : client
          .updateSettings(patch)
          .then((result) => (result.ok ? null : result.error?.message || webT("settings.computerUse.saveFailed")));
    void send
      .then((error) => {
        if (!current()) return;
        if (error === null) onPatchSaved?.(patch);
        if (error !== null) setSaveError(error || webT("settings.computerUse.saveFailed"));
      })
      .catch((err: unknown) => {
        if (current()) setSaveError(err instanceof Error ? err.message : webT("settings.computerUse.saveFailed"));
      })
      .finally(() => {
        if (!current()) return;
        setPending(null);
        setSaving(false);
      });
  };

  return (
    <section aria-label={title} data-cua-input-guards-card="" style={cardStyle}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
            <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{title}</h2>
            {saving ? (
              <ComputerUseStatusPill label={t("settings.computerUse.status.saving")} tone="muted" />
            ) : settingsStatus === "loading" ? (
              <ComputerUseStatusPill label={t("settings.computerUse.status.loading")} tone="muted" />
            ) : settingsStatus === "unavailable" ? (
              <ComputerUseStatusPill label={t("settings.computerUse.status.hostOffline")} tone="muted" />
            ) : null}
          </div>
          <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.computerUse.inputGuards.description")}</p>
        </div>
        <Toggle label={title} on={effective} disabled={!canEdit || saving} onChange={commit} />
      </div>
      {!canEdit ? (
        <p style={{ ...text(12, FAINT), margin: 0 }}>
          {settingsStatus === "loading"
            ? t("settings.computerUse.waitingForSettings")
            : unavailableReason ?? t("settings.computerUse.connectToChange")}
        </p>
      ) : null}
      {saveError ? (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          <HostErrorText message={saveError} />
        </p>
      ) : null}
    </section>
  );
}

