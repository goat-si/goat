import { HostErrorText } from "../i18n/HostErrorText";
// Settings > Computer use > Cursor card (4 controls):
// - Show agent cursor (Toggle, default ON, persists showAgentCursor)
// - Name label (Segmented control: Minimal / Always, default Minimal, persists cursorNameLabel)
// - Window border (Toggle, default ON, persists cursorWindowBorder)
// - Reduce motion (Follows OS prefers-reduced-motion preference cleanly via useSyncExternalStore)
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type KeyboardEvent } from "react";
import {
  resolveComputerUseCursorSettings,
  sendCursorSettingsPatch,
  type CursorNameLabelMode,
  type CursorSettingsPatch,
  type HostSettingsWithCursor,
} from "../host/computerUseViewModel.ts";
import { useClient } from "../host/HostProvider.tsx";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { updateAgentCursorSettings } from "../v1/seam/goat2/browser/agentCursorSettings.ts";
import { syncHostAgentCursorSettings } from "../v1/seam/goat2/browser/agentCursorSettings.ts";
import { useCuaCopy, type CuaLocale } from "../v1/seam/goat2/cua/cuaCopy.ts";
import type { HostSettingsUpdatePatch, ScopedHostSettingsSaveOutcome } from "./scopedHostSettings.ts";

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

const SEGMENTED_TRACK_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 2,
  padding: 2,
  borderRadius: 8,
  backgroundColor: "var(--goat2-seg-track, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  flexShrink: 0,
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

function StatusChip({ label }: { readonly label: string }) {
  return (
    <span
      style={{
        display: "inline-flex",
        alignItems: "center",
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        border: "1px solid var(--goat2-border, #ECECEC)",
        borderRadius: 999,
        padding: "2px 9px",
        ...text(11, MUTED, 600),
        whiteSpace: "nowrap",
      }}
    >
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

  const mountedClientRef = useRef(client);
  mountedClientRef.current = client;
  const scopeGenRef = useRef(scopeGeneration);
  scopeGenRef.current = scopeGeneration;
  const saveSeqRef = useRef(0);
  const radioButtonRefs = useRef<Partial<Record<CursorNameLabelMode, HTMLButtonElement | null>>>({});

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

  // oxlint-disable-next-line goat/react-effect-budget -- Synchronizes resolved host cursor settings into local browser cursor overlay preferences.
  useEffect(() => {
    if (hostSettings === null || isRemoteScope) return;
    updateAgentCursorSettings({
      showAgentCursor: serverValues.showAgentCursor,
      nameLabel: serverValues.cursorNameLabel,
      windowBorder: serverValues.cursorWindowBorder,
      reduceMotion: "system",
    });
  }, [
    hostSettings,
    isRemoteScope,
    serverValues.showAgentCursor,
    serverValues.cursorNameLabel,
    serverValues.cursorWindowBorder,
  ]);

  const applyLocalCursorSettings = (values: {
    readonly showAgentCursor?: boolean;
    readonly cursorNameLabel?: CursorNameLabelMode;
    readonly cursorWindowBorder?: boolean;
  }) => {
    updateAgentCursorSettings({
      ...(values.showAgentCursor !== undefined ? { showAgentCursor: values.showAgentCursor } : {}),
      ...(values.cursorNameLabel !== undefined ? { nameLabel: values.cursorNameLabel } : {}),
      ...(values.cursorWindowBorder !== undefined ? { windowBorder: values.cursorWindowBorder } : {}),
      reduceMotion: "system",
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

  const nameLabelOptions: ReadonlyArray<{ readonly value: CursorNameLabelMode; readonly label: string }> = [
    { value: "minimal", label: copy.cursorSettings.nameLabelMinimal },
    { value: "always", label: copy.cursorSettings.nameLabelAlways },
  ];

  const handleNameLabelKeyDown = (event: KeyboardEvent<HTMLButtonElement>, currentIndex: number) => {
    if (!canEdit || saving) return;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIndex = (currentIndex + 1) % nameLabelOptions.length;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIndex = (currentIndex - 1 + nameLabelOptions.length) % nameLabelOptions.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = nameLabelOptions.length - 1;
    }
    if (nextIndex === null) return;
    const nextOption = nameLabelOptions[nextIndex];
    if (!nextOption) return;
    event.preventDefault();
    radioButtonRefs.current[nextOption.value]?.focus();
    if (nextOption.value !== effectiveNameLabel) {
      commitPatch({ cursorNameLabel: nextOption.value });
    }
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
            <StatusChip label={copy.cursorSettings.saving} />
          ) : settingsStatus === "loading" ? (
            <StatusChip label={copy.cursorSettings.loading} />
          ) : settingsStatus === "unavailable" ? (
            <StatusChip label={copy.cursorSettings.hostOffline} />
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

      {/* 2. Name label (Minimal / Always) */}
      <div style={ROW_STYLE} data-cua-cursor-row="name-label">
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(13, INK, 500)}>{copy.cursorSettings.nameLabelTitle}</span>
          <span style={text(12, MUTED)}>{copy.cursorSettings.nameLabelDescription}</span>
        </div>
        <div
          role="radiogroup"
          aria-label={copy.cursorSettings.nameLabelTitle}
          data-cua-name-label-control=""
          style={SEGMENTED_TRACK_STYLE}
        >
          {nameLabelOptions.map((option, index) => {
            const selected = effectiveNameLabel === option.value;
            return (
              <button
                key={option.value}
                ref={(el) => {
                  radioButtonRefs.current[option.value] = el;
                }}
                type="button"
                role="radio"
                aria-checked={selected}
                aria-disabled={!canEdit || saving}
                tabIndex={selected ? 0 : -1}
                data-cua-name-label-option={option.value}
                disabled={!canEdit}
                onKeyDown={(event) => handleNameLabelKeyDown(event, index)}
                onClick={() => {
                  if (option.value !== effectiveNameLabel) {
                    commitPatch({ cursorNameLabel: option.value });
                  }
                }}
                style={{
                  border: "none",
                  borderRadius: 6,
                  padding: "4px 10px",
                  backgroundColor: selected ? "var(--goat2-seg-active, #FFFFFF)" : "transparent",
                  boxShadow: selected ? "var(--goat2-selected-shadow, none)" : "none",
                  color: selected ? INK : MUTED,
                  fontSize: 12,
                  fontWeight: selected ? 600 : 500,
                  lineHeight: "16px",
                  cursor: !canEdit || saving ? "default" : "pointer",
                  opacity: !canEdit || saving ? 0.6 : 1,
                  whiteSpace: "nowrap",
                }}
              >
                {option.label}
              </button>
            );
          })}
        </div>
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

      {/* 4. Reduce motion (follows OS preference) */}
      <div style={ROW_STYLE} data-cua-cursor-row="reduce-motion">
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <span style={text(13, INK, 500)}>{copy.cursorSettings.reduceMotionTitle}</span>
          <span style={text(12, MUTED)}>{copy.cursorSettings.reduceMotionDescription}</span>
        </div>
        <div
          style={{ display: "inline-flex", alignItems: "center", gap: 8, flexShrink: 0 }}
          data-cua-reduce-motion={osReducedMotion ? "reduced" : "no-preference"}
        >
          <StatusChip
            label={
              osReducedMotion
                ? copy.cursorSettings.reduceMotionOsOn
                : copy.cursorSettings.reduceMotionOsOff
            }
          />
          <Toggle
            label={copy.cursorSettings.reduceMotionTitle}
            on={osReducedMotion}
            disabled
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
