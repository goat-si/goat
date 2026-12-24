import { useLatestRef } from "./lib/useLatest";
// GOAT 2 seam: host-backed general settings (crates/goat2-contracts/src/settings.rs HostSettings):
// newWorktreesStartFromOrigin, textGenerationModelSelection, and threadTitleInstructions over
// HostClient.watchSettings + update_settings.
import { useRef, useState } from "react";
import type { HostSettings, MachineRef, ModelSelection, ProviderOptionSelection } from "@goat2/contracts-rs";
import type { HostClient } from "./host/client.ts";
import type { CommandBody } from "./host/wire.ts";
import { modelSelectionsEqual } from "./providers/modelTraits.ts";
import {
  DEFAULT_HOST_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
} from "./settings/scopedHostSettings.ts";
import {
  useHostSettingsFeed,
  type HostSettingsFeedStatus,
  type HostSettingsUpdatePatch,
  type ScopedHostSettingsSaveOutcome,
} from "./hostSettingsFeed.ts";
import "./i18n/groups/providerSetup.ts";
import { webT } from "./i18n/index.ts";

export {
  DEFAULT_HOST_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
  modelSelectionsEqual,
};

/** Matches crates/goat2-contracts/src/settings.rs THREAD_TITLE_INSTRUCTIONS_MAX_UTF16. */
export const THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 = 4096;

export type HostGeneralSettingsField =
  | "newWorktreesStartFromOrigin"
  | "keepAwakeWhileAgentsWork"
  | "keepAwakeDisplay"
  | "finalConfirm"
  | "promptSuggestions"
  | "defaultExecutionMachine"
  | "automaticRuntimeUpdates"
  | "automaticServerUpdates"
  | "automaticUpdateWindow"
  | "textGenerationModelSelection"
  | "sourceControlWritingStyle"
  | "sourceControlCustomInstructions"
  | "followChangeRequestTemplates"
  | "threadTitleInstructions";

export type HostGeneralSettingsPatch = Pick<
  Omit<CommandBody<"update_settings">, "type">,
  HostGeneralSettingsField
>;

export type HostGeneralSettingsStatus = HostSettingsFeedStatus;

export type HostSettingsCommandClient = Pick<HostClient, "command">;

/** Builds a clean wire ModelSelection for update_settings, preserving default options when picking the default model. */
export function normalizeTextGenerationSelection(selection: {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: ReadonlyArray<ProviderOptionSelection> | null;
}): ModelSelection {
  if (selection.options !== undefined && selection.options !== null) {
    return {
      instanceId: selection.instanceId,
      model: selection.model,
      options: [...selection.options],
    };
  }
  if (
    selection.instanceId === DEFAULT_TEXT_GENERATION_MODEL_SELECTION.instanceId &&
    selection.model === DEFAULT_TEXT_GENERATION_MODEL_SELECTION.model &&
    DEFAULT_TEXT_GENERATION_MODEL_SELECTION.options
  ) {
    return {
      instanceId: selection.instanceId,
      model: selection.model,
      options: [...DEFAULT_TEXT_GENERATION_MODEL_SELECTION.options],
    };
  }
  return { instanceId: selection.instanceId, model: selection.model };
}

/** Trims ECMAScript whitespace and checks the GOAT 2 4096 UTF-16 unit limit before sending update_settings. */
export function validateThreadTitleInstructions(
  raw: string,
): { readonly ok: true; readonly value: string } | { readonly ok: false; readonly error: string } {
  const trimmed = raw.trim();
  if (trimmed.length > THREAD_TITLE_INSTRUCTIONS_MAX_UTF16) {
    return {
      ok: false,
      error: webT("providerSetup.titleInstructionsTooLong", { count: THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 }),
    };
  }
  return { ok: true, value: trimmed };
}

/** Sends an update_settings command for General host settings fields, validating bounds first. */
export async function saveHostGeneralSettings(
  client: HostSettingsCommandClient,
  patch: HostGeneralSettingsPatch,
): Promise<{ readonly ok: true } | { readonly ok: false; readonly error: string }> {
  const body: HostGeneralSettingsPatch = { ...patch };
  if (body.threadTitleInstructions !== undefined) {
    const checked = validateThreadTitleInstructions(body.threadTitleInstructions);
    if (!checked.ok) return checked;
    body.threadTitleInstructions = checked.value;
  }
  const result = await client.command({ type: "update_settings", ...body });
  if (result.ok) return { ok: true };
  return {
    ok: false,
    error: result.error?.message || webT("providerSetup.saveOnHostFailed"),
  };
}

export interface HostGeneralSettingsState {
  /** Authoritative host settings, or defaults while loading / unavailable. */
  readonly settings: HostSettings;
  /**
   * - `"loading"`: client exists, connection is opening or open, and the first `settings` frame has not arrived yet.
   * - `"unavailable"`: no client, connection is disconnected/offline, or host explicitly refused `subscribe_settings`.
   * - `"live"`: connection is open and live host settings have been received.
   */
  readonly status: HostGeneralSettingsStatus;
  /** Plain-language reason when the active machine scope is offline, removed, or refused. */
  readonly unavailableReason: string | null;
  readonly isRemoteScope: boolean;
  readonly isAllEnvironments: boolean;
  readonly targetLabel: string;
  readonly remoteMachine: MachineRef | null;
  /** Per-field in-flight save flags. */
  readonly saving: Readonly<Partial<Record<HostGeneralSettingsField, boolean>>>;
  /** Per-field last save error (cleared on the next save attempt or when a fresh host settings frame arrives). */
  readonly errors: Readonly<Partial<Record<HostGeneralSettingsField, string>>>;
  /** Saves one or more host general settings fields via update_settings (scoped to the active machine or All environments). */
  readonly save: (
    field: HostGeneralSettingsField,
    patch: HostGeneralSettingsPatch,
  ) => Promise<ScopedHostSettingsSaveOutcome>;
  /** Saves an arbitrary HostSettings patch (e.g. snooze presets/toggles) for the active machine scope. */
  readonly saveRawPatch: (patch: HostSettingsUpdatePatch) => Promise<ScopedHostSettingsSaveOutcome>;
}

/** Subscribes to HostClient connection state and watchSettings, exposing safe save helpers for GeneralSettingsScreen. */
export function useHostGeneralSettings(options?: { readonly localOnly?: boolean }): HostGeneralSettingsState {
  const [saving, setSaving] = useState<Partial<Record<HostGeneralSettingsField, boolean>>>({});
  const [errors, setErrors] = useState<Partial<Record<HostGeneralSettingsField, string>>>({});
  /** Global monotonic save ID generator (never resets across scope switches, preventing A->B->A seq collisions). */
  const nextSaveIdRef = useRef(0);
  const saveSeqRef = useRef<Partial<Record<HostGeneralSettingsField, number>>>({});
  const {
    client,
    liveSettings,
    setLiveSettings,
    status,
    unavailableReason,
    isRemoteScope,
    isAllEnvironments,
    targetLabel,
    remoteMachine,
    scopeGeneration,
    savePatch,
  } = useHostSettingsFeed({
    localOnly: options?.localOnly === true,
    onReset: () => {
      saveSeqRef.current = {};
      setSaving({});
      setErrors({});
    },
    onLiveFrame: () => {
      setErrors((prev) => (Object.keys(prev).length === 0 ? prev : {}));
    },
  });
  const mountedClientRef = useLatestRef(client);
  const scopeGenRef = useLatestRef(scopeGeneration);

  const save = async (
    field: HostGeneralSettingsField,
    patch: HostGeneralSettingsPatch,
  ): Promise<ScopedHostSettingsSaveOutcome> => {
    if (!client) {
      const error = webT("appError.notConnected");
      setErrors((prev) => ({ ...prev, [field]: error }));
      return { ok: false, error };
    }
    const body: HostGeneralSettingsPatch = { ...patch };
    if (body.threadTitleInstructions !== undefined) {
      const checked = validateThreadTitleInstructions(body.threadTitleInstructions);
      if (!checked.ok) {
        setErrors((prev) => ({ ...prev, [field]: checked.error }));
        return checked;
      }
      body.threadTitleInstructions = checked.value;
    }
    const startGen = scopeGenRef.current;
    const seq = ++nextSaveIdRef.current;
    saveSeqRef.current[field] = seq;
    setSaving((prev) => ({ ...prev, [field]: true }));
    setErrors((prev) => {
      if (prev[field] === undefined) return prev;
      const next = { ...prev };
      delete next[field];
      return next;
    });
    const outcome = await savePatch(body);
    if (
      mountedClientRef.current !== client ||
      scopeGenRef.current !== startGen ||
      saveSeqRef.current[field] !== seq
    ) {
      return outcome;
    }
    setSaving((prev) => ({ ...prev, [field]: false }));
    if (!outcome.ok) {
      setErrors((prev) => ({ ...prev, [field]: outcome.error }));
    } else if (field !== "defaultExecutionMachine") {
      // A relay acknowledgement cannot confirm a machine choice. Only the destination feed does.
      setLiveSettings((prev) => {
        const base = prev ?? DEFAULT_HOST_SETTINGS;
        return {
          ...base,
          ...(body.keepAwakeWhileAgentsWork !== undefined
            ? { keepAwakeWhileAgentsWork: body.keepAwakeWhileAgentsWork }
            : {}),
          ...(body.keepAwakeDisplay !== undefined
            ? { keepAwakeDisplay: body.keepAwakeDisplay }
            : {}),
          ...(body.automaticRuntimeUpdates !== undefined
            ? { automaticRuntimeUpdates: body.automaticRuntimeUpdates }
            : {}),
          ...(body.automaticServerUpdates !== undefined
            ? { automaticServerUpdates: body.automaticServerUpdates }
            : {}),
          ...(body.newWorktreesStartFromOrigin !== undefined
            ? { newWorktreesStartFromOrigin: body.newWorktreesStartFromOrigin }
            : {}),
          ...(body.textGenerationModelSelection !== undefined
            ? { textGenerationModelSelection: body.textGenerationModelSelection }
            : {}),
          ...(body.sourceControlWritingStyle !== undefined ? { sourceControlWritingStyle: body.sourceControlWritingStyle } : {}),
          ...(body.sourceControlCustomInstructions !== undefined ? { sourceControlCustomInstructions: body.sourceControlCustomInstructions } : {}),
          ...(body.followChangeRequestTemplates !== undefined ? { followChangeRequestTemplates: body.followChangeRequestTemplates } : {}),
          ...(body.threadTitleInstructions !== undefined
            ? { threadTitleInstructions: body.threadTitleInstructions }
            : {}),
        };
      });
    }
    return outcome;
  };

  return {
    settings: liveSettings ?? DEFAULT_HOST_SETTINGS,
    status,
    unavailableReason,
    isRemoteScope,
    isAllEnvironments,
    targetLabel,
    remoteMachine,
    saving,
    errors,
    save,
    saveRawPatch: savePatch,
  };
}
