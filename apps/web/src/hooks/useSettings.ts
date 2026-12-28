import { webT } from "../i18n/index.ts";
// Seam for v1 apps/web/src/hooks/useSettings.ts (goat 916b5ccc1b2): the settings hooks the lifted provider screens use.
// Server settings live behind the GOAT 2 provider port (server.updateSettings); client settings stay in this browser
// (localStorage), as v1's browser client does. v1's multi-environment shared-settings sync, project overrides and
// legacy migrations are not carried: GOAT 2 has one environment.
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import {
  type ClientSettings,
  type ClientSettingsPatch,
  DEFAULT_CLIENT_SETTINGS,
  DEFAULT_SERVER_SETTINGS,
  type EnvironmentId,
  type ProviderInstanceId,
  type ProviderInstanceMutation,
  ServerSettings,
  type ServerSettingsPatch,
  type UnifiedSettings,
} from "@goat2/contracts";
import { resolveModelPreferences } from "@goat2/client/runtime/shared/serverSettings";
import * as Equal from "effect/Equal";
import * as Struct from "effect/Struct";
import { AsyncResult, Atom } from "effect/reactivity";
import { use, useRef, useSyncExternalStore } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";

import { isAtomCommandInterrupted, squashAtomCommandFailure } from "~/lib/atomCommands.ts";
import { toastManager } from "../components/ui/toast";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { goat2SettingsAtom } from "../providerPort";
import { useAtomCommand } from "../state/use-atom-command";
import { serverEnvironment } from "../state/server";

export const PRIMARY_SETTINGS_UNAVAILABLE_MESSAGE =
  "This setting is saved on a server, and the hosted app is not anchored to one. Change it from the desktop app or from the server's own address.";

const CLIENT_SETTINGS_KEY = "goat2:v1-client-settings";
const MATH_RENDERING_VERSION = 1;
export const DEFAULT_MATH_RENDERING_ENABLED = true;

// GOAT 2 defaults over v1's (owner 2026-11-29, structure/71 O-5): thread notifications are on as banners out of the
// box, sound off (v1 packages/contracts/src/settings.ts:278 defaults notificationMode to "off"). What they cover (needs
// you by default, results opt-in) is GOAT 2's notifications/prefs.ts.
const GOAT2_CLIENT_SETTINGS: ClientSettings = {
  ...DEFAULT_CLIENT_SETTINGS,
  language: "system",
  notificationMode: "notifications",
  mathRenderingEnabled: DEFAULT_MATH_RENDERING_ENABLED,
};
const VALID_NOTIFICATION_MODES = new Set<string>(["off", "notifications", "sound", "notifications-and-sound"]);
const SERVER_SETTINGS_KEYS = new Set<string>(Struct.keys(ServerSettings.fields));

function isValidNotificationMode(value: unknown): value is ClientSettings["notificationMode"] {
  return typeof value === "string" && VALID_NOTIFICATION_MODES.has(value);
}

function readStoredClientSettings(fallback = GOAT2_CLIENT_SETTINGS): ClientSettings {
  try {
    const raw = window.localStorage.getItem(CLIENT_SETTINGS_KEY);
    if (!raw) return fallback;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return fallback;
    // Earlier saves included the old false default even for unrelated edits. Only
    // a snapshot saved under the new default can identify a subsequent opt-out.
    const { mathRenderingVersion, ...stored } = parsed as Partial<ClientSettings> & {
      mathRenderingVersion?: unknown;
    };
    const merged = { ...GOAT2_CLIENT_SETTINGS, ...stored };
    if (mathRenderingVersion !== MATH_RENDERING_VERSION || typeof merged.mathRenderingEnabled !== "boolean") {
      merged.mathRenderingEnabled = GOAT2_CLIENT_SETTINGS.mathRenderingEnabled;
    }
    if (!isValidNotificationMode(merged.notificationMode)) {
      merged.notificationMode = GOAT2_CLIENT_SETTINGS.notificationMode;
    }
    return merged;
  } catch {
    return fallback;
  }
}

let clientSettings: ClientSettings | null = null;
const clientListeners = new Set<() => void>();
function getClientSettingsSnapshot(): ClientSettings {
  clientSettings ??= readStoredClientSettings();
  return clientSettings;
}
export function subscribeClientSettings(listener: () => void): () => void {
  clientListeners.add(listener);
  return () => clientListeners.delete(listener);
}

export function getClientSettings(): ClientSettings {
  return getClientSettingsSnapshot();
}

// P3-B: v1 hydrates client settings asynchronously (desktop settings file / IndexedDB, useSettings.ts:436-446) and the
// browser waits for it before a tab is created or a guest attaches. GOAT 2's client settings are read from localStorage
// on first use, so they are hydrated from the start: the promise resolves at once and the hook is always true.
export function ensureClientSettingsHydrated(): Promise<void> {
  getClientSettingsSnapshot();
  return Promise.resolve();
}

export function useClientSettingsHydrated(): boolean {
  return true;
}

/** v1 __setClientSettingsForTests (useSettings.ts:967-982): replaces the client settings until disposed. */
export function __setClientSettingsForTests(settings: ClientSettings): Disposable {
  const previous = clientSettings;
  clientSettings = settings;
  for (const listener of clientListeners) listener();
  return {
    [Symbol.dispose]() {
      clientSettings = previous;
      for (const listener of clientListeners) listener();
    },
  };
}

/** Clears the in-memory client settings cache so the next read reloads from localStorage. */
export function __resetClientSettingsForTests(): void {
  clientSettings = null;
  for (const listener of clientListeners) listener();
}

export function updateClientSettings(patch: ClientSettingsPatch): Promise<boolean> {
  if ("notificationMode" in patch && !isValidNotificationMode(patch.notificationMode)) {
    return Promise.resolve(false);
  }
  const current = getClientSettingsSnapshot();
  // A different window may have changed the switch since this one hydrated.
  const mathRenderingEnabled =
    patch.mathRenderingEnabled ?? readStoredClientSettings(current).mathRenderingEnabled;
  const next = { ...current, ...patch, mathRenderingEnabled } as ClientSettings;
  try {
    window.localStorage.setItem(
      CLIENT_SETTINGS_KEY,
      JSON.stringify({ ...next, mathRenderingVersion: MATH_RENDERING_VERSION }),
    );
  } catch {
    toastManager.add({ type: "error", title: webT("common.generalToastNotSaved"), description: webT("toast.settingDeviceFailed") });
    return Promise.resolve(false);
  }
  clientSettings = next;
  for (const listener of clientListeners) listener();
  return Promise.resolve(true);
}

/** v1 useClientSettings (useSettings.ts:460-470): structurally equal selections keep their reference. */
export function useClientSettings<T = ClientSettings>(selector?: (settings: ClientSettings) => T): T {
  const select = selector ?? ((settings: ClientSettings) => settings as T);
  const snapshot = useSyncExternalStore(subscribeClientSettings, getClientSettingsSnapshot, getClientSettingsSnapshot);
  const next = select(snapshot);
  const previous = useRef<{ readonly value: T } | null>(null);
  return useRenderPhase(() => {
    if (previous.current === null || !Equal.equals(previous.current.value, next)) previous.current = { value: next };
    return previous.current.value;
  });
}

export function mergeEnvironmentSettings(serverSettings: ServerSettings, client: ClientSettings): UnifiedSettings {
  // v1 useSettings.ts:472-482: server values win over retired client keys.
  return { ...client, ...serverSettings, ...resolveModelPreferences(serverSettings, client) } as UnifiedSettings;
}

export function useMergedSettings<T = UnifiedSettings>(
  serverSettings: ServerSettings,
  selector?: (settings: UnifiedSettings) => T,
): T {
  return useClientSettings((client) => {
    const merged = mergeEnvironmentSettings(serverSettings, client);
    return selector ? selector(merged) : (merged as T);
  });
}

const noEnvironmentSettingsAtom = Atom.make<ServerSettings | null>(null);

export function useEnvironmentSettings<T = UnifiedSettings>(
  environmentId: EnvironmentId,
  selector?: (settings: UnifiedSettings) => T,
): T {
  const serverSettings = useAtomValue(serverEnvironment.settingsValueAtom(environmentId));
  return useMergedSettings(serverSettings ?? DEFAULT_SERVER_SETTINGS, selector);
}

/** v1 usePrimarySettings (useSettings.ts): reads the single GOAT 2 environment's unified settings. */
export function usePrimarySettings<T = UnifiedSettings>(
  selector?: (settings: UnifiedSettings) => T,
): T {
  return useEnvironmentSettings(GOAT2_ENVIRONMENT_ID, selector);
}

export function useEnvironmentModelPreferences(environmentId: EnvironmentId | null) {
  const settings = useAtomValue(
    environmentId ? serverEnvironment.settingsValueAtom(environmentId) : noEnvironmentSettingsAtom,
  );
  const legacy = useClientSettings((s) => ({ favorites: s.favorites, providerModelPreferences: s.providerModelPreferences }));
  return resolveModelPreferences(settings ?? DEFAULT_SERVER_SETTINGS, legacy);
}

function useSaveServerSettings() {
  const persist = useAtomCommand(serverEnvironment.updateSettings, {
    label: "server settings update",
    reportFailure: false,
  });
  const registry = use(RegistryContext);
  return async (environmentId: EnvironmentId, input: { readonly patch: ServerSettingsPatch; readonly providerInstanceMutation?: ProviderInstanceMutation }) => {
    const result = await persist({ environmentId, input });
    if (result._tag === "Success") {
      registry.set(goat2SettingsAtom, result.value);
    } else if (!isAtomCommandInterrupted(result)) {
      const error = squashAtomCommandFailure(result);
      toastManager.add({
        type: "error",
        title: webT("common.generalToastNotSaved"),
        description: webT("toast.settingMacFailed", { error: error instanceof Error ? error.message : webT("toast.saveFailed") }),
      });
    }
    return result;
  };
}

export function useUpdateEnvironmentModelPreferences(environmentId: EnvironmentId | null) {
  const save = useSaveServerSettings();
  return async (patch: ServerSettingsPatch) => {
    if (!environmentId) return;
    return save(environmentId, { patch });
  };
}

/** v1 useToggleEnvironmentModelFavorite (useSettings.ts:620-682) without the pending-reply bookkeeping. */
export function useToggleEnvironmentModelFavorite(environmentId: EnvironmentId | null) {
  const registry = use(RegistryContext);
  const save = useUpdateEnvironmentModelPreferences(environmentId);
  return async (provider: ProviderInstanceId, model: string) => {
    if (!environmentId) return;
    const settings = registry.get(serverEnvironment.settingsValueAtom(environmentId));
    if (!settings) return;
    const favorites = resolveModelPreferences(settings, getClientSettings()).favorites;
    const favorite = !favorites.some((entry) => entry.provider === provider && entry.model === model);
    await save({ setModelFavorites: [{ provider, model, favorite }] } as ServerSettingsPatch);
  };
}

export function usePersistEnvironmentProviderInstanceMutation(environmentId: EnvironmentId) {
  const save = useSaveServerSettings();
  return (providerInstanceMutation: ProviderInstanceMutation, patch: ServerSettingsPatch = {}) =>
    save(environmentId, { patch, providerInstanceMutation });
}

export function usePrimarySettingsAvailable(): boolean {
  return true;
}

type UnifiedSettingsPatch = ServerSettingsPatch & ClientSettingsPatch;

export function useUpdateEnvironmentSettings(environmentId: EnvironmentId | null) {
  const save = useSaveServerSettings();
  return (patch: UnifiedSettingsPatch, options?: { readonly onFailed?: () => void }) => {
    const serverPatch: Record<string, unknown> = {};
    const clientPatch: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(patch)) {
      (SERVER_SETTINGS_KEYS.has(key) ? serverPatch : clientPatch)[key] = value;
    }
    if (Object.keys(clientPatch).length > 0) {
      void updateClientSettings(clientPatch as ClientSettingsPatch).then((ok) => {
        if (!ok) options?.onFailed?.();
      });
    }
    if (Object.keys(serverPatch).length > 0) {
      const target = environmentId ?? GOAT2_ENVIRONMENT_ID;
      void save(target, { patch: serverPatch as ServerSettingsPatch }).then((result) => {
        if (!AsyncResult.isSuccess(result)) options?.onFailed?.();
      });
    }
  };
}
