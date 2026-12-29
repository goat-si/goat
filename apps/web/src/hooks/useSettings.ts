import { webT } from "../i18n/index.ts";
// Server settings go through the provider port. Client settings stay in this browser's localStorage.
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import {
  type ClientSettings,
  type ClientSettingsPatch,
  DEFAULT_CLIENT_SETTINGS,
  DEFAULT_SERVER_SETTINGS,
  type EnvironmentId,
  type ProviderInstanceMutation,
  ServerSettings,
  type ServerSettingsPatch,
  type UnifiedSettings,
} from "@goat2/contracts";
import { resolveModelPreferences } from "@goat2/client/runtime/shared/serverSettings";
import * as Equal from "effect/Equal";
import * as Struct from "effect/Struct";
import { AsyncResult } from "effect/reactivity";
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

// Default to silent banners. notifications/prefs.ts decides which events trigger them.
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

// Browser tabs can attach immediately because the first read loads localStorage synchronously.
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
