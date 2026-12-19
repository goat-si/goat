import { HostErrorText } from "../i18n/HostErrorText";
// Settings > Computer use > one boolean host setting card: strict input guards (cuaStrictInputGuards)
// (host default OFF, opt-in) or screen capture (enableComputerScreenCapture, Part 90 G-01; host
// default ON) (crates/goat2-contracts/src/settings.rs). Kept apart from the page's enable card.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import type { HostSettingsWithCursor } from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useWebT, webT } from "../i18n/index.ts";
import { FAINT, INK, MUTED, Toggle, text } from "../providers/ui.tsx";
import { useLatestRef } from "../lib/useLatest.ts";
import { ComputerUseStatusPill } from "./ComputerUsePlatformReadinessCard.tsx";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "./scopedHostSettings.ts";

/** The person-only computer-use switches this card can hold. */
export type ComputerUseSwitchSetting = "cuaStrictInputGuards" | "enableComputerScreenCapture";

const SWITCH_COPY = {
  cuaStrictInputGuards: {
    title: "settings.computerUse.inputGuards.title",
    description: "settings.computerUse.inputGuards.description",
    marker: { "data-cua-input-guards-card": "" },
  },
  enableComputerScreenCapture: {
    title: "settings.computerUse.screenCapture.title",
    description: "settings.computerUse.screenCapture.description",
    marker: { "data-cua-screen-capture-card": "" },
  },
} as const;

export interface ComputerUseInputGuardsCardProps {
  /** Which switch this card holds (default: strict input guards). */
  readonly setting?: ComputerUseSwitchSetting;
  readonly hostSettings: HostSettingsWithCursor | null;
  readonly settingsStatus: "loading" | "live" | "unavailable";
  readonly unavailableReason?: string | null;
  readonly scopeGeneration?: number;
  readonly savePatch?: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
  /** Merges a saved patch into the latest live settings (never a click-time snapshot). */
  readonly onPatchSaved?: (patch: Partial<Record<ComputerUseSwitchSetting, boolean>>) => void;
  readonly cardStyle: CSSProperties;
}

/** The host's value; a host that does not report the key runs with guards off (opt-in). */
export function resolveStrictInputGuards(settings: HostSettingsWithCursor | null): boolean {
  return settings?.cuaStrictInputGuards ?? false;
}

/** The host's value; a host that does not report the key runs with screen capture on. */
function resolveSwitch(settings: HostSettingsWithCursor | null, setting: ComputerUseSwitchSetting): boolean {
  return setting === "cuaStrictInputGuards"
    ? resolveStrictInputGuards(settings)
    : (settings?.enableComputerScreenCapture ?? true);
}

export function ComputerUseInputGuardsCard({
  setting = "cuaStrictInputGuards",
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
  const copy = SWITCH_COPY[setting];
  const effective = pending ?? resolveSwitch(hostSettings, setting);
  const title = t(copy.title);

  const commit = (next: boolean) => {
    if (!canEdit || saving) return;
    const startGen = scopeGenRef.current;
    const seq = saveSeqRef.current + 1;
    saveSeqRef.current = seq;
    const current = () => scopeGenRef.current === startGen && saveSeqRef.current === seq;
    setSaveError(null);
    setPending(next);
    setSaving(true);
    const patch = { [setting]: next };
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
    <section aria-label={title} {...copy.marker} style={cardStyle}>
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
          <p style={{ ...text(12, MUTED), margin: 0 }}>{t(copy.description)}</p>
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

