import { useLatestRef } from "../../lib/useLatest.ts";
import { HostErrorText } from "../../i18n/HostErrorText";
// Remote-machine and "All environments" support for Settings > Memory (P1 machine-scoped settings).
// Keeps MemorySettingsPage.tsx well under the 1000-line ratchet while letting people configure all six
// HostSettings memory fields on a remote machine or across "All environments".
import { useRef, useState } from "react";
import type { MemoryDreamModelConfig, MemoryEpisodicRetention, ModelSelection } from "@goat2/contracts-rs";
import { V1Boundary } from "../../surfaces.ts";
import type { HostClient } from "../../host/client.ts";
import { useWebT, webT as translate } from "../../i18n/index.ts";
import { ModelChip } from "../../providers/ModelChip.tsx";
import { RemoteProvidersScope } from "../../providers/RemoteProvidersScope.tsx";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import {
  formatAllEnvironmentsToast,
  useScopedHostSettingsFeed,
  type HostSettingsUpdatePatch,
  type ScopedSaveFailure,
} from "../scopedHostSettings.ts";
import {
  SettingsScopeSentence,
  type SettingsMachineScopeContextValue,
} from "../settingsScope.tsx";
import { emitSettingsScopeToast } from "../settingsScopeToast.ts";
import { SettingsSkeleton } from "../SettingsPageShell.tsx";

export type ScopedMemorySettingsPatch = Pick<
  HostSettingsUpdatePatch,
  | "memoryEnabled"
  | "memorySyncEnabled"
  | "memoryEpisodicRetention"
  | "memoryDreamEnabled"
  | "memoryDreamRequireL1Approval"
  | "memoryDreamModel"
  | "memorySemanticEnabled"
>;

export function isRemoteOrUnavailableMemoryScope(
  scopeCtx: SettingsMachineScopeContextValue | null,
): boolean {
  if (!scopeCtx) return false;
  if (scopeCtx.scope.kind === "loading" || scopeCtx.scope.kind === "unavailable") return true;
  if (scopeCtx.scope.kind === "all") {
    return scopeCtx.scope.localMachine === null || !scopeCtx.scope.localMachine.online;
  }
  return scopeCtx.scope.kind === "environment" && !scopeCtx.scope.isLocal;
}

/**
 * When Settings > Memory is in "All environments" mode with an online local machine, the local host
 * has already been updated via `updateMemorySettings`. Fan out the same HostSettings memory fields to
 * every online remote machine and show GOAT 1's partial-failure toast if any target refuses.
 */
export async function fanOutRemoteMemorySettings(
  client: Pick<HostClient, "command">,
  scopeCtx: SettingsMachineScopeContextValue | null,
  localSaved: boolean,
  localFailureMessage: string | null,
  patch: ScopedMemorySettingsPatch,
): Promise<void> {
  if (
    !scopeCtx ||
    scopeCtx.scope.kind !== "all" ||
    scopeCtx.scope.localMachine === null ||
    !scopeCtx.scope.localMachine.online
  ) {
    return;
  }
  const remotes = scopeCtx.scope.onlineMachines.filter((machine) => !machine.isLocal);
  if (remotes.length === 0) return;

  const localLabel = scopeCtx.scope.localMachine.name;
  const savedLabels: string[] = localSaved ? [localLabel] : [];
  const failures: ScopedSaveFailure[] =
    !localSaved && localFailureMessage
      ? [{ label: localLabel, message: localFailureMessage }]
      : [];

  const results = await Promise.all(
    remotes.map(async (remote) => {
      try {
        const res = await client.command({
          type: "update_settings",
          ...patch,
          machine: remote.ref,
        });
        if (res.ok) return { ok: true as const, label: remote.name };
        return {
          ok: false as const,
          label: remote.name,
          message: res.error?.message || translate("settings.memory.scoped.hostDidNotSave"),
        };
      } catch (error) {
        return {
          ok: false as const,
          label: remote.name,
          message: error instanceof Error && error.message ? error.message : String(error),
        };
      }
    }),
  );

  for (const outcome of results) {
    if (outcome.ok) savedLabels.push(outcome.label);
    else failures.push({ label: outcome.label, message: outcome.message });
  }

  if (failures.length > 0) {
    const toast = formatAllEnvironmentsToast(savedLabels, failures);
    emitSettingsScopeToast("error", toast.title, toast.description);
  }
}

const RETENTION_OPTIONS: ReadonlyArray<{
  readonly value: MemoryEpisodicRetention;
  readonly label: string;
}> = [
  { value: "never", get label() { return translate("settings.memory.scoped.retentionNever"); } },
  { value: "30d", get label() { return translate("settings.memory.scoped.retention30d"); } },
  { value: "90d", get label() { return translate("settings.memory.scoped.retention90d"); } },
];

const CARD_STYLE = {
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 12,
  padding: "16px 18px",
  display: "flex",
  flexDirection: "column" as const,
  gap: 12,
};

const ROW_STYLE = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 16,
  paddingTop: 12,
  borderTop: `1px solid ${LINE}`,
};

export function MemoryRemoteScopeView() {
  const webT = useWebT();
  const {
    liveSettings,
    setLiveSettings,
    status,
    unavailableReason,
    targetLabel,
    remoteMachine,
    scopeGeneration,
    savePatch,
  } = useScopedHostSettingsFeed({
    onReset: () => {
      setSaving(false);
      setSaveError(null);
    },
    onLiveFrame: () => {
      setSaveError(null);
    },
  });

  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const scopeGenRef = useLatestRef(scopeGeneration);
  const nextSaveIdRef = useRef(0);
  const latestSaveIdRef = useRef(0);

  const isLive = status === "live" && liveSettings !== null;
  const memoryEnabled = liveSettings?.memoryEnabled ?? true;
  const memorySyncEnabled = liveSettings?.memorySyncEnabled ?? true;
  const episodicRetention: MemoryEpisodicRetention =
    liveSettings?.memoryEpisodicRetention ?? "90d";
  const dreamEnabled = liveSettings?.memoryDreamEnabled ?? true;
  const dreamRequireL1Approval = liveSettings?.memoryDreamRequireL1Approval ?? true;
  const dreamModel: MemoryDreamModelConfig = liveSettings?.memoryDreamModel ?? { mode: "auto" };
  const semanticEnabled = liveSettings?.memorySemanticEnabled ?? true;

  const commit = (patch: ScopedMemorySettingsPatch) => {
    if (!isLive || saving) return;
    const startGen = scopeGenRef.current;
    const reqSeq = ++nextSaveIdRef.current;
    latestSaveIdRef.current = reqSeq;
    setSaving(true);
    setSaveError(null);
    void savePatch(patch)
      .then((outcome) => {
        if (scopeGenRef.current !== startGen || latestSaveIdRef.current !== reqSeq) return;
        setSaving(false);
        if (outcome.ok) {
          setLiveSettings((prev) => (prev ? { ...prev, ...patch } : prev));
        } else {
          setSaveError(outcome.error || webT("settings.memory.scoped.saveFailed"));
        }
      })
      .catch((error: unknown) => {
        if (scopeGenRef.current !== startGen || latestSaveIdRef.current !== reqSeq) return;
        setSaving(false);
        setSaveError(error instanceof Error ? error.message : webT("settings.memory.scoped.saveFailed"));
      });
  };

  const remoteDreamSelection: ModelSelection | null =
    dreamModel.mode === "pinned" && dreamModel.selection ? dreamModel.selection : null;
  const remoteModelPicker = (
    <ModelChip
      label={webT("settings.memory.dreamBar.modelPickerAria")}
      variant="field"
      popupAlign="end"
      disabled={saving}
      selection={remoteDreamSelection}
      onChange={(next) =>
        commit({
          memoryDreamModel: {
            mode: "pinned",
            selection: {
              instanceId: next.instanceId,
              model: next.model,
              ...(next.options && next.options.length > 0
                ? { options: next.options.map((opt) => ({ id: opt.id, value: opt.value })) }
                : {}),
            },
          },
        })
      }
    />
  );

  return (
    <V1Boundary
      data-settings-page="memory"
      style={{
        backgroundColor: "var(--surface-well, var(--background))",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        height: "100%",
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          width: "100%",
          maxWidth: 1240,
          marginInline: "auto",
          padding: "28px 36px 48px",
          display: "flex",
          flexDirection: "column",
          gap: 18,
        }}
      >
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.memory.scoped.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>
            {webT("settings.memory.scoped.subtitle", { target: targetLabel })}
          </p>
        </header>
        <SettingsScopeSentence compact />

        {status === "loading" ? (
          <SettingsSkeleton
            compact
            rows={3}
            dataAttr={{ "data-memory-remote-loading": "" }}
            label={webT("settings.memory.scoped.loading", { target: targetLabel })}
          />
        ) : status === "unavailable" ? (
          <div role="status" data-memory-remote-unavailable="" style={CARD_STYLE}>
            <span style={text(13, MUTED)}>
              {unavailableReason ?? webT("settings.memory.scoped.unavailable", { target: targetLabel })}
            </span>
          </div>
        ) : (
          <>
            <section aria-label={webT("settings.memory.scoped.sectionAria")} data-memory-remote-settings="" style={CARD_STYLE}>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.scoped.enabledLabel")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.scoped.enabledDescription", { target: targetLabel })}
                  </span>
                </div>
                <Toggle
                  label={webT("settings.memory.scoped.enabledLabel")}
                  on={memoryEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memoryEnabled: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.scoped.syncLabel")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.scoped.syncDescription")}
                  </span>
                </div>
                <Toggle
                  label={webT("settings.memory.scoped.syncLabel")}
                  on={memorySyncEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memorySyncEnabled: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.scoped.retentionLabel")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.scoped.retentionDescription")}
                  </span>
                </div>
                <select
                  className="goat2-select"
                  aria-label={webT("settings.memory.scoped.retentionLabel")}
                  value={episodicRetention}
                  disabled={saving}
                  onChange={(event) =>
                    commit({ memoryEpisodicRetention: event.target.value as MemoryEpisodicRetention })
                  }
                  style={{
                    backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
                    border: "1px solid var(--goat2-input-border, #D8DADF)",
                    borderRadius: 7,
                    padding: "5px 28px 5px 10px",
                    ...text(12, INK, 500),
                  }}
                >
                  {RETENTION_OPTIONS.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </select>
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.scoped.dreamLabel")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.scoped.dreamDescription")}
                  </span>
                </div>
                <Toggle
                  label={webT("settings.memory.scoped.dreamLabel")}
                  on={dreamEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memoryDreamEnabled: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.scoped.l1ApprovalLabel")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.scoped.l1ApprovalDescription")}
                  </span>
                </div>
                <Toggle
                  label={webT("settings.memory.scoped.l1ApprovalLabel")}
                  on={dreamRequireL1Approval}
                  disabled={saving}
                  onChange={(next) => commit({ memoryDreamRequireL1Approval: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.dreamBar.title")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.dreamBar.autoChainTooltip")}
                  </span>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <select
                    className="goat2-select"
                    aria-label={webT("settings.memory.dreamBar.routingModeAria")}
                    data-memory-remote-dream-mode=""
                    value={dreamModel.mode}
                    disabled={saving}
                    onChange={(event) => {
                      const nextMode = event.target.value as MemoryDreamModelConfig["mode"];
                      if (nextMode === "auto") {
                        commit({ memoryDreamModel: { mode: "auto" } });
                      } else if (nextMode === "deterministic_only") {
                        commit({ memoryDreamModel: { mode: "deterministic_only" } });
                      } else if (remoteDreamSelection) {
                        commit({
                          memoryDreamModel: { mode: "pinned", selection: remoteDreamSelection },
                        });
                      }
                    }}
                    style={{
                      backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
                      border: "1px solid var(--goat2-input-border, #D8DADF)",
                      borderRadius: 7,
                      padding: "5px 28px 5px 10px",
                      ...text(12, INK, 500),
                    }}
                  >
                    <option value="auto">{webT("settings.memory.dreamBar.autoOption")}</option>
                    <option value="deterministic_only">
                      {webT("settings.memory.dreamBar.deterministicOption")}
                    </option>
                    {dreamModel.mode === "pinned" ? (
                      <option value="pinned">
                        {remoteDreamSelection
                          ? `${remoteDreamSelection.instanceId}/${remoteDreamSelection.model}`
                          : webT("settings.memory.dreamBar.modelPickerAria")}
                      </option>
                    ) : null}
                  </select>
                  {remoteMachine ? (
                    <RemoteProvidersScope machine={remoteMachine}>
                      {remoteModelPicker}
                    </RemoteProvidersScope>
                  ) : (
                    remoteModelPicker
                  )}
                </div>
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>{webT("settings.memory.scoped.semanticLabel")}</span>
                  <span style={text(12, MUTED)}>
                    {webT("settings.memory.scoped.semanticDescription")}
                  </span>
                </div>
                <Toggle
                  label={webT("settings.memory.scoped.semanticLabel")}
                  on={semanticEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memorySemanticEnabled: next })}
                />
              </div>

              {saveError ? (
                <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
                  <HostErrorText message={saveError} />
                </p>
              ) : null}
            </section>

            <p data-memory-remote-only="" style={{ ...text(12, FAINT), margin: 0 }}>
              {webT("settings.memory.scoped.remoteOnly", { target: targetLabel })}
            </p>
          </>
        )}
      </div>
    </V1Boundary>
  );
}
