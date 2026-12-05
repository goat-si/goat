// Remote-machine and "All environments" support for Settings > Memory (P1 machine-scoped settings).
// Keeps MemorySettingsPage.tsx well under the 1000-line ratchet while letting people configure all six
// HostSettings memory fields on a remote machine or across "All environments".
import { useRef, useState } from "react";
import type { MemoryEpisodicRetention } from "@goat2/contracts-rs";
import { V1Boundary } from "@v1/surfaces";
import type { HostClient } from "../../host/client.ts";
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

export type ScopedMemorySettingsPatch = Pick<
  HostSettingsUpdatePatch,
  | "memoryEnabled"
  | "memorySyncEnabled"
  | "memoryEpisodicRetention"
  | "memoryDreamEnabled"
  | "memoryDreamRequireL1Approval"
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
          message: res.error?.message || "The host did not save this setting.",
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
  { value: "never", label: "Never delete" },
  { value: "30d", label: "30 days" },
  { value: "90d", label: "90 days" },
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
  const {
    liveSettings,
    setLiveSettings,
    status,
    unavailableReason,
    targetLabel,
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
  const scopeGenRef = useRef(scopeGeneration);
  scopeGenRef.current = scopeGeneration;
  const nextSaveIdRef = useRef(0);
  const latestSaveIdRef = useRef(0);

  const isLive = status === "live" && liveSettings !== null;
  const memoryEnabled = liveSettings?.memoryEnabled ?? true;
  const memorySyncEnabled = liveSettings?.memorySyncEnabled ?? false;
  const episodicRetention: MemoryEpisodicRetention =
    liveSettings?.memoryEpisodicRetention ?? "90d";
  const dreamEnabled = liveSettings?.memoryDreamEnabled ?? true;
  const dreamRequireL1Approval = liveSettings?.memoryDreamRequireL1Approval ?? true;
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
          setSaveError(outcome.error || "Could not save memory settings.");
        }
      })
      .catch((error: unknown) => {
        if (scopeGenRef.current !== startGen || latestSaveIdRef.current !== reqSeq) return;
        setSaving(false);
        setSaveError(error instanceof Error ? error.message : "Could not save memory settings.");
      });
  };

  return (
    <V1Boundary
      data-settings-page="memory"
      style={{
        backgroundColor: "var(--background)",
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
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>Memory</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>
            {`Configure memory settings on ${targetLabel}.`}
          </p>
        </header>
        <SettingsScopeSentence compact />

        {status === "loading" ? (
          <div role="status" data-memory-remote-loading="" style={text(13, MUTED)}>
            {`Loading memory settings for ${targetLabel}…`}
          </div>
        ) : status === "unavailable" ? (
          <div role="status" data-memory-remote-unavailable="" style={CARD_STYLE}>
            <span style={text(13, MUTED)}>
              {unavailableReason ?? `Memory settings are not available on ${targetLabel}.`}
            </span>
          </div>
        ) : (
          <>
            <section aria-label="Remote memory settings" data-memory-remote-settings="" style={CARD_STYLE}>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>Use memory in conversations</span>
                  <span style={text(12, MUTED)}>
                    {`Enable or disable memory on ${targetLabel}.`}
                  </span>
                </div>
                <Toggle
                  label="Use memory in conversations"
                  on={memoryEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memoryEnabled: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>Multi-device sync</span>
                  <span style={text(12, MUTED)}>
                    Sync memory files across connected machines over Pen.
                  </span>
                </div>
                <Toggle
                  label="Multi-device sync"
                  on={memorySyncEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memorySyncEnabled: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>Episodic retention</span>
                  <span style={text(12, MUTED)}>
                    How long daily episodic memory shards stay before expiring.
                  </span>
                </div>
                <select
                  aria-label="Episodic retention"
                  value={episodicRetention}
                  disabled={saving}
                  onChange={(event) =>
                    commit({ memoryEpisodicRetention: event.target.value as MemoryEpisodicRetention })
                  }
                  style={{
                    backgroundColor: "var(--goat2-surface, #FFFFFF)",
                    border: `1px solid ${LINE}`,
                    borderRadius: 6,
                    padding: "5px 10px",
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
                  <span style={text(13, INK, 500)}>Memory dreaming</span>
                  <span style={text(12, MUTED)}>
                    Consolidate episodic notes into durable memory in the background.
                  </span>
                </div>
                <Toggle
                  label="Memory dreaming"
                  on={dreamEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memoryDreamEnabled: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>Require approval for L1 proposals</span>
                  <span style={text(12, MUTED)}>
                    Ask before dreaming modifies core L1 memory files.
                  </span>
                </div>
                <Toggle
                  label="Require approval for L1 proposals"
                  on={dreamRequireL1Approval}
                  disabled={saving}
                  onChange={(next) => commit({ memoryDreamRequireL1Approval: next })}
                />
              </div>

              <div style={ROW_STYLE}>
                <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={text(13, INK, 500)}>Semantic search embeddings</span>
                  <span style={text(12, MUTED)}>
                    Index memory files with local semantic embeddings.
                  </span>
                </div>
                <Toggle
                  label="Semantic search embeddings"
                  on={semanticEnabled}
                  disabled={saving}
                  onChange={(next) => commit({ memorySemanticEnabled: next })}
                />
              </div>

              {saveError ? (
                <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
                  {saveError}
                </p>
              ) : null}
            </section>

            <p data-memory-remote-only="" style={{ ...text(12, FAINT), margin: 0 }}>
              {`Memory files, history, and manual maintenance run directly on ${targetLabel}. Settings above apply to ${targetLabel}.`}
            </p>
          </>
        )}
      </div>
    </V1Boundary>
  );
}
