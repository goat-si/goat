import { useLatestRef } from "../lib/useLatest.ts";
// Machine-scoped HostSettings read/write helpers for GOAT 2 settings screens (P1 machine-scoped settings).
// Handles single-local, single-remote (online/offline/removed), and "All environments" fan-out writes with
// GOAT 1's partial-failure toast copy (useScopedSettings.ts:147-156 @916b5ccc1b2).
import { useEffect, useState, type Dispatch, type SetStateAction } from "react";
import type { HostSettings, HostSettingsReadIssue, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { CommandBody } from "../host/wire.ts";
import {
  useSettingsMachineScope,
  type SettingsMachineScopeContextValue,
} from "./settingsScopeContext.ts";
import { useWebLocale } from "../i18n/index.ts";
import { localizeSettingsText } from "./settingsTextLocalizer.ts";
import { emitSettingsScopeToast, type SettingsScopeToastFn } from "./settingsScopeToast.ts";

// HostSettings::default() and the default text model live in @goat2/client (P3-1), shared with the phone. They are
// re-exported here so settings screens and tests keep one import, and a new host field reaches web defaults with it.
export { DEFAULT_HOST_SETTINGS, DEFAULT_TEXT_GENERATION_MODEL_SELECTION } from "@goat2/client";

export type ScopedSettingsFeedStatus = "loading" | "live" | "unavailable";

export type HostSettingsUpdatePatch = Omit<CommandBody<"update_settings">, "type" | "machine">;

export type ScopedHostSettingsSaveOutcome =
  | { readonly ok: true }
  | {
      readonly ok: false;
      readonly error: string;
      /** The host's reason (e.g. remote_outdated) when one machine answered the save. */
      readonly reason?: string;
      readonly partial?: boolean;
      readonly toastFired?: boolean;
    };

export interface ScopedSaveFailure {
  readonly label: string;
  readonly message: string;
}

export function formatAllEnvironmentsToast(
  savedLabels: readonly string[],
  failures: readonly ScopedSaveFailure[],
): { readonly title: string; readonly description: string } {
  const title =
    localizeSettingsText(savedLabels.length > 0 ? "Setting saved on some environments" : "Setting not saved");
  const description = [
    ...failures.map(({ label, message }) => localizeSettingsText(`Could not save on ${label}: ${message}`)),
    ...(savedLabels.length > 0 ? [localizeSettingsText(`Saved on ${savedLabels.join(", ")}.`)] : []),
  ].join("\n");
  return { title, description };
}

export function initialStatusForClient(client: HostClient | null): ScopedSettingsFeedStatus {
  if (!client) return "unavailable";
  const snap = client.getSnapshot();
  if (snap.connection === "closed") return "unavailable";
  if (snap.connection === "connecting" && snap.everConnected) return "unavailable";
  return "loading";
}

export type ScopedSettingsWriteClient = Pick<HostClient, "command"> &
  Partial<Pick<HostClient, "updateSettings" | "updateStorageCleanupSettings">>;

function sendSettingsUpdate(
  client: ScopedSettingsWriteClient,
  patch: HostSettingsUpdatePatch,
  machine?: MachineRef,
) {
  const keys = Object.keys(patch);
  if (
    keys.length === 1 &&
    patch.storageCleanup !== undefined &&
    typeof client.updateStorageCleanupSettings === "function"
  ) {
    return client.updateStorageCleanupSettings(patch.storageCleanup, machine);
  }
  const body = machine ? { ...patch, machine } : patch;
  if (typeof client.updateSettings === "function") {
    return client.updateSettings(body);
  }
  return client.command({ type: "update_settings", ...body });
}

function singleFailure(
  error: { readonly message?: string; readonly reason?: string } | null | undefined,
  fallback: string,
): ScopedHostSettingsSaveOutcome {
  return { ok: false, error: error?.message || localizeSettingsText(fallback), ...(error?.reason ? { reason: error.reason } : {}) };
}

export async function saveScopedHostSettings(
  client: ScopedSettingsWriteClient,
  scopeCtx: SettingsMachineScopeContextValue | null,
  patch: HostSettingsUpdatePatch,
  notifyToast: SettingsScopeToastFn = emitSettingsScopeToast,
): Promise<ScopedHostSettingsSaveOutcome> {
  // No provider mounted: act on the local connected host.
  if (!scopeCtx) {
    const result = await sendSettingsUpdate(client, patch);
    return result.ok ? { ok: true } : singleFailure(result.error, "Could not save this setting on the host.");
  }

  // Target resolution is driven strictly by `scopeCtx.scope`, never by UI picker `visible`.
  const { scope } = scopeCtx;

  if (scope.kind === "loading") {
    return {
      ok: false,
      error: localizeSettingsText("Waiting for host settings before saving this change."),
    };
  }

  if (scope.kind === "unavailable") {
    return { ok: false, error: localizeSettingsText(scope.message) };
  }

  if (scope.kind === "environment") {
    if (scope.isLocal) {
      const result = await sendSettingsUpdate(client, patch);
      return result.ok ? { ok: true } : singleFailure(result.error, "Could not save this setting on the host.");
    }
    if (!scope.online || !scope.remoteMachine) {
      return { ok: false, error: localizeSettingsText(`Reconnect ${scope.label} to change its settings.`) };
    }
    const result = await sendSettingsUpdate(client, patch, scope.remoteMachine);
    return result.ok ? { ok: true } : singleFailure(result.error, `Could not save this setting on ${scope.label}.`);
  }

  if (patch.defaultExecutionMachine !== undefined) {
    return { ok: false, error: localizeSettingsText("Choose one machine to change its default machine.") };
  }
  // "All environments": fan out across every online machine (local without `machine`, remotes with `machine`).
  const targets = scope.onlineMachines;
  if (targets.length === 0) {
    const message = localizeSettingsText("Connect an environment to change its settings.");
    notifyToast("warning", localizeSettingsText("Setting not saved"), message);
    return { ok: false, error: message, toastFired: true };
  }

  const outcomes = await Promise.all(
    targets.map(async (target) => {
      try {
        const result = await sendSettingsUpdate(
          client,
          patch,
          target.isLocal ? undefined : target.ref,
        );
        if (result.ok) {
          return { ok: true as const, label: target.name };
        }
        return {
          ok: false as const,
          label: target.name,
          message: result.error?.message || "The host did not save this setting.",
        };
      } catch (error) {
        return {
          ok: false as const,
          label: target.name,
          message: error instanceof Error && error.message ? error.message : String(error),
        };
      }
    }),
  );

  const savedLabels: string[] = [];
  const failures: ScopedSaveFailure[] = [];
  for (const outcome of outcomes) {
    if (outcome.ok) savedLabels.push(outcome.label);
    else failures.push({ label: outcome.label, message: outcome.message });
  }

  if (failures.length === 0) {
    return { ok: true };
  }

  const toast = formatAllEnvironmentsToast(savedLabels, failures);
  notifyToast("error", toast.title, toast.description);
  return {
    ok: false,
    error: toast.description,
    toastFired: true,
    ...(savedLabels.length > 0 ? { partial: true } : {}),
  };
}

export interface UseScopedHostSettingsFeedOptions {
  readonly localOnly?: boolean;
  /** Runs when the active client or target machine scope changes (before subscribing). */
  readonly onReset?: (client: HostClient | null) => void;
  /** Runs whenever a live host settings frame arrives for the active scope. */
  readonly onLiveFrame?: (settings: HostSettings, client: HostClient) => void;
  /** Runs when the active scope's settings subscription is refused. */
  readonly onRefused?: () => void;
}

export interface ScopedHostSettingsFeedState {
  readonly client: HostClient | null;
  readonly liveSettings: HostSettings | null;
  readonly setLiveSettings: Dispatch<SetStateAction<HostSettings | null>>;
  readonly status: ScopedSettingsFeedStatus;
  readonly unavailableReason: string | null;
  readonly externalMcpInjectionEnabled: boolean;
  /** What of the target host's settings file was not read (#5720), or null when it read whole or the host does not say. */
  readonly settingsReadIssue: HostSettingsReadIssue | null;
  readonly isRemoteScope: boolean;
  readonly isAllEnvironments: boolean;
  readonly targetLabel: string;
  /** Label of the connected local machine (useful for local-only notices under "All environments"). */
  readonly localLabel: string;
  readonly remoteMachine: MachineRef | null;
  readonly scopeKey: string;
  /** Monotonic generation incremented on every client or scope transition; never resets across A -> B -> A. */
  readonly scopeGeneration: number;
  readonly savePatch: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
}

/**
 * Subscribes to HostSettings for the active settings machine scope:
 * - Local or "All environments": watches the connected host's local settings feed (representative display).
 * - Single online remote machine: watches `client.watchMachineSettings(remoteMachine)` (capability-gated).
 * - Pending capability/fleet transition for an explicit remote selection: stays `"loading"` (never reads local).
 * - Offline or removed machine: reports `"unavailable"` with a plain reason and never falls back to local values.
 */
export function useScopedHostSettingsFeed(
  options?: UseScopedHostSettingsFeedOptions,
): ScopedHostSettingsFeedState {
  const client = useOptionalHostClient();
  const locale = useWebLocale();
  const selectedScopeCtx = useSettingsMachineScope();
  const scopeCtx = options?.localOnly ? null : selectedScopeCtx;
  const [liveSettings, setLiveSettings] = useState<HostSettings | null>(null);
  const [status, setStatus] = useState<ScopedSettingsFeedStatus>(() => initialStatusForClient(client));
  const [unavailableReason, setUnavailableReason] = useState<string | null>(null);
  const [externalMcpInjectionEnabled, setExternalMcpInjectionEnabled] = useState(false);
  const [settingsReadIssue, setSettingsReadIssue] = useState<HostSettingsReadIssue | null>(null);

  const callbacksRef = useLatestRef(options);

  // Target resolution is completely independent of picker UI `visible`.
  const activeScope = scopeCtx?.scope ?? null;
  const isLoadingScope = activeScope?.kind === "loading";
  const isUnavailableScope = activeScope?.kind === "unavailable";
  const unavailableScopeMessage = isUnavailableScope ? activeScope.message : null;
  const isAllEnvironments = activeScope?.kind === "all";
  const allHasOnlineLocal =
    activeScope?.kind === "all" &&
    activeScope.localMachine !== null &&
    activeScope.localMachine.online;
  const allRemoteRepresentative: MachineRef | null =
    activeScope?.kind === "all" && !allHasOnlineLocal
      ? activeScope.onlineMachines[0]?.ref ?? null
      : null;
  const allHasNoOnlineTargets =
    activeScope?.kind === "all" && activeScope.onlineMachines.length === 0;
  const isRemoteScope =
    (activeScope?.kind === "environment" && !activeScope.isLocal) ||
    (activeScope?.kind === "all" && !allHasOnlineLocal);
  const remoteOnline =
    activeScope?.kind === "environment" && !activeScope.isLocal
      ? activeScope.online
      : activeScope?.kind === "all" && !allHasOnlineLocal
        ? allRemoteRepresentative !== null
        : false;
  const remoteMachine: MachineRef | null =
    activeScope?.kind === "environment" && !activeScope.isLocal
      ? activeScope.remoteMachine
      : allRemoteRepresentative;
  const targetLabel = activeScope?.label ?? "This machine";
  const localLabel =
    activeScope?.kind === "all"
      ? activeScope.localMachine?.name ?? "This machine"
      : activeScope?.kind === "environment" && activeScope.isLocal
        ? activeScope.label
        : "This machine";

  const scopeKey = isLoadingScope
    ? `loading:${activeScope.pendingMachineId}`
    : isUnavailableScope
      ? `unavailable:${activeScope.missingMachineId}:${activeScope.message}`
      : isAllEnvironments
        ? allHasOnlineLocal
          ? "all:local"
          : allRemoteRepresentative
            ? `all:remote:${allRemoteRepresentative.nodeId}`
            : "all:offline"
        : isRemoteScope && remoteMachine
          ? `remote:${remoteMachine.nodeId}:${remoteOnline ? "online" : "offline"}`
          : "local";

  // Keep the generation tied to committed scope changes without reading refs during render.
  const [generationTarget, setGenerationTarget] = useState(() => ({ client, scopeKey, generation: 1 }));
  let scopeGeneration = generationTarget.generation;
  if (generationTarget.client !== client || generationTarget.scopeKey !== scopeKey) {
    scopeGeneration += 1;
    setGenerationTarget({ client, scopeKey, generation: scopeGeneration });
  }

  const remoteMachineRef = useLatestRef(remoteMachine);
  const scopeCtxRef = useLatestRef(scopeCtx);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to local or remote HostClient settings feed for the active machine scope
  useEffect(() => {
    const clearFrameFlags = () => {
      setExternalMcpInjectionEnabled(false);
      setSettingsReadIssue(null);
    };
    callbacksRef.current?.onReset?.(client);
    setUnavailableReason(null);

    if (!client) {
      setLiveSettings(null);
      clearFrameFlags();
      setStatus("unavailable");
      return;
    }

    if (isLoadingScope) {
      setLiveSettings(null);
      clearFrameFlags();
      setStatus("loading");
      return;
    }

    if (isUnavailableScope) {
      setLiveSettings(null);
      clearFrameFlags();
      setStatus("unavailable");
      setUnavailableReason(unavailableScopeMessage ?? "This environment is no longer available.");
      return;
    }

    if (allHasNoOnlineTargets) {
      setLiveSettings(null);
      clearFrameFlags();
      setStatus("unavailable");
      setUnavailableReason("Connect an environment to change its settings.");
      return;
    }

    if (isRemoteScope && !remoteOnline) {
      setLiveSettings(null);
      clearFrameFlags();
      setStatus("unavailable");
      setUnavailableReason(`Reconnect ${targetLabel} to change its settings.`);
      return;
    }

    let active = true;

    if (isRemoteScope && remoteMachineRef.current) {
      const target = remoteMachineRef.current;
      setLiveSettings(null);
      clearFrameFlags();
      setStatus(initialStatusForClient(client));

      const stopRemote = client.watchMachineSettings(target, (remoteState) => {
        if (!active) return;
        if (remoteState.status === "live" && remoteState.settings !== null) {
          setLiveSettings(remoteState.settings);
          setExternalMcpInjectionEnabled(remoteState.externalMcpInjectionEnabled);
          setSettingsReadIssue(remoteState.settingsReadIssue ?? null);
          setUnavailableReason(null);
          setStatus("live");
          callbacksRef.current?.onLiveFrame?.(remoteState.settings, client);
        } else if (remoteState.status === "refused") {
          setLiveSettings(null);
          clearFrameFlags();
          setUnavailableReason(remoteState.refusal);
          setStatus("unavailable");
          callbacksRef.current?.onRefused?.();
        } else if (remoteState.status === "disconnected") {
          setLiveSettings(null);
          clearFrameFlags();
          setUnavailableReason(null);
          setStatus("unavailable");
        } else {
          setStatus("loading");
        }
      });

      return () => {
        active = false;
        stopRemote();
      };
    }

    // Local machine or "All environments" representative feed: watch local HostClient.watchSettings.
    let refused = false;
    let latest: HostSettings | null = null;
    let inWatchInit = true;

    const syncStatus = () => {
      if (!active) return;
      const snap = client.getSnapshot();
      if (snap.connection !== "open") {
        refused = false;
        latest = null;
        if (snap.connection === "closed") {
          setStatus("unavailable");
        } else {
          setStatus(snap.everConnected ? "unavailable" : "loading");
        }
        return;
      }
      if (refused) {
        setStatus("unavailable");
        return;
      }
      setStatus(latest !== null ? "live" : "loading");
    };

    const stopWatch = client.watchSettings((next) => {
      if (!active) return;
      if (next !== null) {
        if (inWatchInit && client.getSnapshot().connection !== "open") {
          latest = null;
        } else {
          refused = false;
          latest = next;
          setLiveSettings(next);
          setExternalMcpInjectionEnabled(
            typeof client.externalMcpInjectionEnabled === "function"
              ? client.externalMcpInjectionEnabled()
              : false,
          );
          setSettingsReadIssue(typeof client.settingsReadIssue === "function" ? client.settingsReadIssue() : null);
          callbacksRef.current?.onLiveFrame?.(next, client);
        }
      } else if (!inWatchInit) {
        refused = true;
        latest = null;
        setLiveSettings(null);
        clearFrameFlags();
        callbacksRef.current?.onRefused?.();
      }
      syncStatus();
    });
    inWatchInit = false;

    const stopConn = client.subscribe(syncStatus);
    syncStatus();

    return () => {
      active = false;
      stopConn();
      stopWatch();
    };
  }, [
    client,
    scopeKey,
    isLoadingScope,
    isUnavailableScope,
    unavailableScopeMessage,
    allHasNoOnlineTargets,
    isRemoteScope,
    remoteOnline,
    targetLabel,
  ]);

  const savePatch = async (
    patch: HostSettingsUpdatePatch,
  ): Promise<ScopedHostSettingsSaveOutcome> => {
    if (!client) {
      return { ok: false, error: localizeSettingsText("Not connected to the GOAT host.") };
    }
    return saveScopedHostSettings(client, scopeCtxRef.current, patch);
  };

  return {
    client,
    liveSettings,
    setLiveSettings,
    status,
    unavailableReason: unavailableReason === null ? null : localizeSettingsText(unavailableReason, locale),
    externalMcpInjectionEnabled,
    settingsReadIssue,
    isRemoteScope,
    isAllEnvironments,
    targetLabel: localizeSettingsText(targetLabel, locale),
    localLabel: localizeSettingsText(localLabel, locale),
    remoteMachine,
    scopeKey,
    scopeGeneration,
    savePatch,
  };
}
