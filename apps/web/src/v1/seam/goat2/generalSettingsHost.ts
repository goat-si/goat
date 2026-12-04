// GOAT 2 seam: host-backed general settings (crates/goat2-contracts/src/settings.rs HostSettings):
// newWorktreesStartFromOrigin, textGenerationModelSelection, and threadTitleInstructions over
// HostClient.watchSettings + update_settings.
import { useCallback, useRef, useState } from "react";
import type { HostSettings, ModelSelection, ProviderOptionSelection } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import type { CommandBody } from "../../../host/wire.ts";
import { modelSelectionsEqual } from "../../../providers/modelTraits.ts";
import { useHostSettingsFeed, type HostSettingsFeedStatus } from "./hostSettingsFeed.ts";

export { modelSelectionsEqual };

/** Matches crates/goat2-contracts/src/settings.rs THREAD_TITLE_INSTRUCTIONS_MAX_UTF16. */
export const THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 = 4096;

/** Matches crates/goat2-contracts/src/settings.rs default_text_generation_model_selection (v1 model.ts:134,137). */
export const DEFAULT_TEXT_GENERATION_MODEL_SELECTION: ModelSelection = {
  instanceId: "codex",
  model: "gpt-6-luna",
  options: [{ id: "reasoningEffort", value: "low" }],
};

/** Matches crates/goat2-contracts/src/settings.rs HostSettings::default(). */
export const DEFAULT_HOST_SETTINGS: HostSettings = {
  goatBotAlerts: "needs_you",
  newWorktreesStartFromOrigin: true,
  textGenerationModelSelection: DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
  sourceControlWritingStyle: "repo_conventions",
  sourceControlCustomInstructions: "",
  followChangeRequestTemplates: true,
  threadTitleInstructions: "",
  disabledGlobalSkills: [],
  agentToolListing: "core",
  enableAgentThemeWrites: false,
  disabledBuiltInSkills: [],
  mcpServers: {},
  storageCleanup: { worktreeKeepWhen: "uncommitted-changes", worktreeAfterDays: 7, worktreeSettledAfterDays: null, worktreeOnMerge: true, worktreeOnDelete: true, worktreeUnchanged: false, worktreeOnArchive: true, worktreeSnapshotChanges: true, worktreeKeepRecent: 15, worktreeCleanupPreview: true, worktreeSnapshotDays: 30 },
  // v1 DEFAULT_SNOOZE_PRESETS and the usage-limit snooze switches (C5-32); P5-U wires the UI.
  snoozePresets: [
    { kind: "after", minutes: 60 },
    { kind: "after", minutes: 180 },
    { kind: "at", day: "today", time: "18:00" },
    { kind: "at", day: "tomorrow", time: "09:00" },
    { kind: "at", day: "monday", time: "09:00" },
  ],
  snoozeLimitedThreads: false,
  autoResumeLimitedThreads: false,
  keepAwakeWhileAgentsWork: true,
  automaticRuntimeUpdates: true,
  automaticServerUpdates: true,
};

export type HostGeneralSettingsField =
  | "newWorktreesStartFromOrigin"
  | "keepAwakeWhileAgentsWork"
  | "automaticRuntimeUpdates"
  | "automaticServerUpdates"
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
      error: `Thread title instructions must be at most ${THREAD_TITLE_INSTRUCTIONS_MAX_UTF16} characters.`,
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
    error: result.error?.message || "Could not save this setting on the host.",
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
  /** Per-field in-flight save flags. */
  readonly saving: Readonly<Partial<Record<HostGeneralSettingsField, boolean>>>;
  /** Per-field last save error (cleared on the next save attempt or when a fresh host settings frame arrives). */
  readonly errors: Readonly<Partial<Record<HostGeneralSettingsField, string>>>;
  /** Saves one or more host general settings fields via update_settings. */
  readonly save: (
    field: HostGeneralSettingsField,
    patch: HostGeneralSettingsPatch,
  ) => Promise<{ readonly ok: true } | { readonly ok: false; readonly error: string }>;
}

/** Subscribes to HostClient connection state and watchSettings, exposing safe save helpers for GeneralSettingsScreen. */
export function useHostGeneralSettings(): HostGeneralSettingsState {
  const [saving, setSaving] = useState<Partial<Record<HostGeneralSettingsField, boolean>>>({});
  const [errors, setErrors] = useState<Partial<Record<HostGeneralSettingsField, string>>>({});
  /** Per-field monotonic request counter to guard against overlapping save completions. */
  const saveSeqRef = useRef<Partial<Record<HostGeneralSettingsField, number>>>({});
  const { client, liveSettings, setLiveSettings, status } = useHostSettingsFeed({
    onReset: () => {
      saveSeqRef.current = {};
      setSaving({});
      setErrors({});
    },
    onLiveFrame: () => {
      setErrors((prev) => (Object.keys(prev).length === 0 ? prev : {}));
    },
  });
  const mountedClientRef = useRef<HostClient | null>(client);
  mountedClientRef.current = client;

  const save = useCallback(
    async (
      field: HostGeneralSettingsField,
      patch: HostGeneralSettingsPatch,
    ): Promise<{ readonly ok: true } | { readonly ok: false; readonly error: string }> => {
      if (!client) {
        const error = "Not connected to the GOAT host.";
        setErrors((prev) => ({ ...prev, [field]: error }));
        return { ok: false, error };
      }
      const seq = (saveSeqRef.current[field] ?? 0) + 1;
      saveSeqRef.current[field] = seq;
      setSaving((prev) => ({ ...prev, [field]: true }));
      setErrors((prev) => {
        if (prev[field] === undefined) return prev;
        const next = { ...prev };
        delete next[field];
        return next;
      });
      const outcome = await saveHostGeneralSettings(client, patch);
      if (mountedClientRef.current !== client || saveSeqRef.current[field] !== seq) {
        return outcome;
      }
      setSaving((prev) => ({ ...prev, [field]: false }));
      if (!outcome.ok) {
        setErrors((prev) => ({ ...prev, [field]: outcome.error }));
      } else {
        setLiveSettings((prev) => {
          const base = prev ?? DEFAULT_HOST_SETTINGS;
          return {
            ...base,
            ...(patch.keepAwakeWhileAgentsWork !== undefined
              ? { keepAwakeWhileAgentsWork: patch.keepAwakeWhileAgentsWork }
              : {}),
            ...(patch.automaticRuntimeUpdates !== undefined
              ? { automaticRuntimeUpdates: patch.automaticRuntimeUpdates }
              : {}),
            ...(patch.automaticServerUpdates !== undefined
              ? { automaticServerUpdates: patch.automaticServerUpdates }
              : {}),
            ...(patch.newWorktreesStartFromOrigin !== undefined
              ? { newWorktreesStartFromOrigin: patch.newWorktreesStartFromOrigin }
              : {}),
            ...(patch.textGenerationModelSelection !== undefined
              ? { textGenerationModelSelection: patch.textGenerationModelSelection }
              : {}),
            ...(patch.sourceControlWritingStyle !== undefined ? { sourceControlWritingStyle: patch.sourceControlWritingStyle } : {}),
            ...(patch.sourceControlCustomInstructions !== undefined ? { sourceControlCustomInstructions: patch.sourceControlCustomInstructions } : {}),
            ...(patch.followChangeRequestTemplates !== undefined ? { followChangeRequestTemplates: patch.followChangeRequestTemplates } : {}),
            ...(patch.threadTitleInstructions !== undefined
              ? { threadTitleInstructions: patch.threadTitleInstructions.trim() }
              : {}),
          };
        });
      }
      return outcome;
    },
    [client],
  );

  return {
    settings: liveSettings ?? DEFAULT_HOST_SETTINGS,
    status,
    saving,
    errors,
    save,
  };
}
