import { useLatestRef } from "../lib/useLatest.ts";
import { HostErrorText } from "../i18n/HostErrorText";
// Settings > Computer use > Cursor card: one control grammar for every row.
// - Show agent cursor (switch, default ON, persists showAgentCursor)
// - Always show name (switch, default OFF = "minimal", ON = "always", persists cursorNameLabel)
// - Window border (switch, default ON, persists cursorWindowBorder)
// - Reduce motion (read-only status text: follows the OS prefers-reduced-motion preference via useSyncExternalStore)
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import {
  resolveComputerUseCursorSettings,
  sendCursorSettingsPatch,
  type CursorSettingsPatch,
  type HostSettingsWithCursor,
} from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { syncHostAgentCursorSettings } from "../surfaces.ts";
import { useCuaCopy, type CuaLocale } from "../surfaces.ts";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "./scopedHostSettings.ts";
import "./computerUseCursorCard.css";

export type CursorSettingsFeedStatus = "loading" | "live" | "unavailable";

export interface ComputerUseCursorSettingsCardProps {
  readonly hostSettings: HostSettingsWithCursor | null;
  readonly settingsStatus: CursorSettingsFeedStatus;
  readonly unavailableReason?: string | null;
  readonly isRemoteScope?: boolean;
  readonly scopeGeneration?: number;
  readonly savePatch?: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
  readonly onSettingsUpdated?: (next: HostSettingsWithCursor) => void;
  readonly locale?: CuaLocale;
}

const CARD_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 12,
  padding: "16px 18px",
  display: "flex",
  flexDirection: "column",
  gap: 12,
};

const ROW_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 16,
  paddingTop: 12,
  borderTop: `1px solid ${LINE}`,
};

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";

function subscribeReducedMotion(onStoreChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => {};
  }
  const mql = window.matchMedia(REDUCED_MOTION_QUERY);
  if (typeof mql.addEventListener === "function") {
    mql.addEventListener("change", onStoreChange);
    return () => mql.removeEventListener("change", onStoreChange);
  }
  if (typeof mql.addListener === "function") {
    mql.addListener(onStoreChange);
    return () => mql.removeListener(onStoreChange);
  }
  return () => {};
}

function getReducedMotionSnapshot(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia(REDUCED_MOTION_QUERY).matches;
}

function getServerReducedMotionSnapshot(): boolean {
  return false;
}

/** Quiet muted status text (saving, loading, host offline, OS-followed value): no pill or border inside the card. */
function StatusText({ label }: { readonly label: string }) {
  return (
    <span data-cua-cursor-status="" style={{ ...text(12, MUTED, 500), whiteSpace: "nowrap" }}>
      {label}
    </span>
  );
}

export function ComputerUseCursorSettingsCard({
  hostSettings,
  settingsStatus,
  unavailableReason,
  isRemoteScope = false,
  scopeGeneration = 0,
  savePatch,
  onSettingsUpdated,
  locale,
}: ComputerUseCursorSettingsCardProps) {
  const client = useClient();
  const copy = useCuaCopy(locale);
  const osReducedMotion = useSyncExternalStore(
    subscribeReducedMotion,
    getReducedMotionSnapshot,
    getServerReducedMotionSnapshot,
  );

  const [pendingPatch, setPendingPatch] = useState<CursorSettingsPatch | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  const mountedClientRef = useLatestRef(client);
  const scopeGenRef = useLatestRef(scopeGeneration);
  const saveSeqRef = useRef(0);

  // oxlint-disable-next-line goat/react-effect-budget -- reset pending cursor optimistic state when switching target machine scope
  useEffect(() => {
    saveSeqRef.current += 1;
    setPendingPatch(null);
    setSaving(false);
    setSaveError(null);
  }, [scopeGeneration]);

  const canEdit = settingsStatus === "live";
  const serverValues = resolveComputerUseCursorSettings(hostSettings);
  const effectiveShowCursor = pendingPatch?.showAgentCursor ?? serverValues.showAgentCursor;
  const effectiveNameLabel = pendingPatch?.cursorNameLabel ?? serverValues.cursorNameLabel;
  const effectiveWindowBorder = pendingPatch?.cursorWindowBorder ?? serverValues.cursorWindowBorder;

  // oxlint-disable-next-line goat/react-effect-budget -- Synchronizes resolved host cursor settings into unified local and HostClient cursor preferences.
  useEffect(() => {
    if (hostSettings === null || isRemoteScope) return;
    syncHostAgentCursorSettings(client, hostSettings);
  }, [
    client,
    hostSettings,
    isRemoteScope,
    serverValues.showAgentCursor,
    serverValues.cursorNameLabel,
    serverValues.cursorWindowBorder,
  ]);

  const applyLocalCursorSettings = (values: CursorSettingsPatch) => {
    syncHostAgentCursorSettings(client, {
      ...(hostSettings ?? {}),
      showAgentCursor: values.showAgentCursor ?? serverValues.showAgentCursor,
      cursorNameLabel: values.cursorNameLabel ?? serverValues.cursorNameLabel,
      cursorWindowBorder: values.cursorWindowBorder ?? serverValues.cursorWindowBorder,
    });
  };

  const commitPatch = (patch: CursorSettingsPatch) => {
    if (!canEdit || saving) return;
    const startGen = scopeGenRef.current;
    const seq = saveSeqRef.current + 1;
    saveSeqRef.current = seq;
    setSaveError(null);
    setPendingPatch(patch);
    setSaving(true);
    if (!isRemoteScope) applyLocalCursorSettings(patch);
    const send = savePatch
      ? (wirePatch: CursorSettingsPatch) =>
          savePatch(wirePatch).then((outcome) =>
            outcome.ok
              ? { type: "command_result" as const, reqId: "scoped-cursor", ok: true }
              : {
                  type: "command_result" as const,
                  reqId: "scoped-cursor",
                  ok: false,
                  error: {
                    code: "internal" as const,
                    reason: "scoped_save_failed",
                    message: outcome.error,
                    retryable: false,
                  },
                },
          )
      : (wirePatch: CursorSettingsPatch) => client.updateSettings(wirePatch);
    void sendCursorSettingsPatch(send, patch)
      .then((result) => {
        if (
          mountedClientRef.current !== client ||
          scopeGenRef.current !== startGen ||
          saveSeqRef.current !== seq
        ) {
          return;
        }
        if (result.ok) {
          if (hostSettings) {
            const nextSettings = { ...hostSettings, ...patch };
            if (!isRemoteScope) syncHostAgentCursorSettings(client, nextSettings);
            onSettingsUpdated?.(nextSettings);
          }
          setPendingPatch(null);
        } else {
          if (!isRemoteScope) applyLocalCursorSettings(serverValues);
          setPendingPatch(null);
          setSaveError(result.error?.message || copy.cursorSettings.saveErrorFallback);
        }
      })
      .catch((err: unknown) => {
        if (
          mountedClientRef.current !== client ||
          scopeGenRef.current !== startGen ||
          saveSeqRef.current !== seq
        ) {
          return;
        }
        if (!isRemoteScope) applyLocalCursorSettings(serverValues);
        setPendingPatch(null);
        setSaveError(err instanceof Error ? err.message : copy.cursorSettings.saveErrorFallback);
      })
      .finally(() => {
        if (
          mountedClientRef.current !== client ||
          scopeGenRef.current !== startGen ||
          saveSeqRef.current !== seq
        ) {
          return;
        }
        setSaving(false);
      });
  };

  return (
    <section
      aria-label={copy.cursorSettings.sectionTitle}
      data-cua-cursor-card=""
      style={CARD_STYLE}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{copy.cursorSettings.sectionTitle}</h2>
          {saving ? (
            <StatusText label={copy.cursorSettings.saving} />
          ) : settingsStatus === "loading" ? (
            <StatusText label={copy.cursorSettings.loading} />
          ) : settingsStatus === "unavailable" ? (
            <StatusText label={copy.cursorSettings.hostOffline} />
          ) : null}
        </div>
        <p style={{ ...text(12, MUTED), margin: 0 }}>{copy.cursorSettings.sectionSubtitle}</p>
      </div>

      {/* 1. Show agent cursor */}
      <div style={ROW_STYLE} data-cua-cursor-row="show-agent-cursor">
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(13, INK, 500)}>{copy.cursorSettings.showAgentCursorLabel}</span>
          <span style={text(12, MUTED)}>{copy.cursorSettings.showAgentCursorDescription}</span>
        </div>
        <Toggle
          label={copy.cursorSettings.showAgentCursorLabel}
          on={effectiveShowCursor}
          disabled={!canEdit || saving}
          onChange={(next) => commitPatch({ showAgentCursor: next })}
        />
      </div>

      {/* 2. Always show name (off = minimal, on = always) */}
      <div style={ROW_STYLE} data-cua-cursor-row="name-label">
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(13, INK, 500)}>{copy.cursorSettings.nameLabelTitle}</span>
          <span style={text(12, MUTED)}>{copy.cursorSettings.nameLabelDescription}</span>
        </div>
        <Toggle
          label={copy.cursorSettings.nameLabelTitle}
          on={effectiveNameLabel === "always"}
          disabled={!canEdit || saving}
          onChange={(next) => commitPatch({ cursorNameLabel: next ? "always" : "minimal" })}
        />
      </div>

      {/* 3. Window border */}
      <div style={ROW_STYLE} data-cua-cursor-row="window-border">
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(13, INK, 500)}>{copy.cursorSettings.windowBorderTitle}</span>
          <span style={text(12, MUTED)}>{copy.cursorSettings.windowBorderDescription}</span>
        </div>
        <Toggle
          label={copy.cursorSettings.windowBorderTitle}
          on={effectiveWindowBorder}
          disabled={!canEdit || saving}
          onChange={(next) => commitPatch({ cursorWindowBorder: next })}
        />
      </div>

      {/* 4. Reduce motion: read-only, follows the OS preference, so it shows its value as text */}
      <div style={ROW_STYLE} data-cua-cursor-row="reduce-motion">
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(13, INK, 500)}>{copy.cursorSettings.reduceMotionTitle}</span>
          <span style={text(12, MUTED)}>{copy.cursorSettings.reduceMotionDescription}</span>
        </div>
        <div
          style={{ display: "inline-flex", alignItems: "center", flexShrink: 0 }}
          data-cua-reduce-motion={osReducedMotion ? "reduced" : "no-preference"}
        >
          <StatusText
            label={
              osReducedMotion
                ? copy.cursorSettings.reduceMotionOsOn
                : copy.cursorSettings.reduceMotionOsOff
            }
          />
        </div>
      </div>

      {!canEdit ? (
        <p style={{ ...text(12, FAINT), margin: 0 }}>
          {settingsStatus === "loading"
            ? copy.cursorSettings.loadingHint
            : unavailableReason ?? copy.cursorSettings.offlineHint}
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
