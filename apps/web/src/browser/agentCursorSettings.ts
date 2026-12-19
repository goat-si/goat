// Unified cursor overlay preferences backed by HostSettings when connected to a HostClient,
// with safe local defaults when disconnected or rendered in isolation without a HostProvider.
import type { HostSettings } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client";
import { resolveComputerUseCursorSettings } from "../host/computerUseViewModel";

export type AgentCursorNameLabelMode = "minimal" | "always";
export type AgentCursorReduceMotionMode = "system" | "on" | "off";

export interface AgentCursorSettings {
  readonly showAgentCursor: boolean;
  readonly nameLabel: AgentCursorNameLabelMode;
  readonly windowBorder: boolean;
  readonly reduceMotion: AgentCursorReduceMotionMode;
}

export const AGENT_CURSOR_SETTINGS_STORAGE_KEY = "goat2:agent-cursor-settings";

export const DEFAULT_AGENT_CURSOR_SETTINGS: AgentCursorSettings = {
  showAgentCursor: true,
  nameLabel: "minimal",
  windowBorder: true,
  reduceMotion: "system",
};

function settingsEqual(a: AgentCursorSettings, b: AgentCursorSettings): boolean {
  return (
    a.showAgentCursor === b.showAgentCursor &&
    a.nameLabel === b.nameLabel &&
    a.windowBorder === b.windowBorder &&
    a.reduceMotion === b.reduceMotion
  );
}

function mapHostSettings(
  hostSettings: HostSettings | null | undefined,
  reduceMotion: AgentCursorReduceMotionMode = DEFAULT_AGENT_CURSOR_SETTINGS.reduceMotion,
): AgentCursorSettings {
  const resolved = resolveComputerUseCursorSettings(hostSettings);
  return {
    showAgentCursor: resolved.showAgentCursor,
    nameLabel: resolved.cursorNameLabel,
    windowBorder: resolved.cursorWindowBorder,
    reduceMotion,
  };
}

interface HostCursorSettingsBridge {
  current: AgentCursorSettings;
  holdCount: number;
  stopWatch: (() => void) | null;
  readonly listeners: Set<() => void>;
  readonly getSnapshot: () => AgentCursorSettings;
  readonly subscribeStore: (listener: () => void) => () => void;
}

const hostSettingsBridges = new WeakMap<HostClient, HostCursorSettingsBridge>();

function applyBridgeHostSettings(
  bridge: HostCursorSettingsBridge,
  settings: HostSettings | null,
): void {
  if (settings === null) return;
  const next = mapHostSettings(settings, bridge.current.reduceMotion);
  if (settingsEqual(bridge.current, next)) return;
  bridge.current = next;
  for (const listener of [...bridge.listeners]) listener();
}

function acquireBridgeWatch(bridge: HostCursorSettingsBridge, client: HostClient): void {
  bridge.holdCount += 1;
  if (bridge.holdCount === 1 && typeof client.watchSettings === "function") {
    bridge.stopWatch = client.watchSettings((settings) => {
      applyBridgeHostSettings(bridge, settings);
    });
  }
}

function releaseBridgeWatch(bridge: HostCursorSettingsBridge): void {
  bridge.holdCount = Math.max(0, bridge.holdCount - 1);
  if (bridge.holdCount === 0 && bridge.stopWatch !== null) {
    const stop = bridge.stopWatch;
    bridge.stopWatch = null;
    stop();
  }
}

function getOrCreateBridge(client: HostClient): HostCursorSettingsBridge {
  const existing = hostSettingsBridges.get(client);
  if (existing) return existing;
  const listeners = new Set<() => void>();
  const bridge: HostCursorSettingsBridge = {
    current: DEFAULT_AGENT_CURSOR_SETTINGS,
    holdCount: 0,
    stopWatch: null,
    listeners,
    getSnapshot: () => bridge.current,
    subscribeStore: (listener: () => void) => {
      listeners.add(listener);
      acquireBridgeWatch(bridge, client);
      let unsubscribed = false;
      return () => {
        if (unsubscribed) return;
        unsubscribed = true;
        listeners.delete(listener);
        releaseBridgeWatch(bridge);
      };
    },
  };
  hostSettingsBridges.set(client, bridge);
  return bridge;
}

/**
 * Acquires a shared, ref-counted HostSettings subscription for agent cursor preferences on a
 * HostClient (e.g. from app-root Goat2BrowserHost) so overlays have live settings immediately.
 */
export function subscribeHostAgentCursorSettings(client: HostClient): () => void {
  const bridge = getOrCreateBridge(client);
  acquireBridgeWatch(bridge, client);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    releaseBridgeWatch(bridge);
  };
}

/**
 * Synchronizes a HostSettings snapshot (or optimistic cursor patch) into both the HostClient's
 * cursor preferences bridge and the local fallback preferences store so all overlays and hooks
 * stay unified without waiting for an extra round-trip.
 */
export function syncHostAgentCursorSettings(
  client: HostClient | null | undefined,
  settings: Partial<HostSettings> | null,
): AgentCursorSettings {
  if (settings === null) {
    return client ? getHostAgentCursorSettings(client) : getAgentCursorSettings();
  }
  const resolved = resolveComputerUseCursorSettings(settings as HostSettings);
  const syncedLocal = updateAgentCursorSettings({
    showAgentCursor: resolved.showAgentCursor,
    nameLabel: resolved.cursorNameLabel,
    windowBorder: resolved.cursorWindowBorder,
    reduceMotion: "system",
  });
  if (client) {
    const bridge = getOrCreateBridge(client);
    applyBridgeHostSettings(bridge, settings as HostSettings);
    return bridge.current;
  }
  return syncedLocal;
}

/** Reads the latest resolved cursor preferences for a HostClient (defaults when unset/offline). */
export function getHostAgentCursorSettings(client: HostClient): AgentCursorSettings {
  return hostSettingsBridges.get(client)?.current ?? DEFAULT_AGENT_CURSOR_SETTINGS;
}

function parseSettings(raw: string | null): AgentCursorSettings {
  if (!raw) return DEFAULT_AGENT_CURSOR_SETTINGS;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return DEFAULT_AGENT_CURSOR_SETTINGS;
    }
    const record = parsed as Record<string, unknown>;
    return {
      showAgentCursor:
        typeof record.showAgentCursor === "boolean"
          ? record.showAgentCursor
          : DEFAULT_AGENT_CURSOR_SETTINGS.showAgentCursor,
      nameLabel:
        record.nameLabel === "always" || record.nameLabel === "minimal"
          ? record.nameLabel
          : DEFAULT_AGENT_CURSOR_SETTINGS.nameLabel,
      windowBorder:
        typeof record.windowBorder === "boolean"
          ? record.windowBorder
          : DEFAULT_AGENT_CURSOR_SETTINGS.windowBorder,
      reduceMotion:
        record.reduceMotion === "on" || record.reduceMotion === "off" || record.reduceMotion === "system"
          ? record.reduceMotion
          : DEFAULT_AGENT_CURSOR_SETTINGS.reduceMotion,
    };
  } catch {
    return DEFAULT_AGENT_CURSOR_SETTINGS;
  }
}

let cachedSettings: AgentCursorSettings | null = null;
const localListeners = new Set<() => void>();

export function getAgentCursorSettings(): AgentCursorSettings {
  if (cachedSettings !== null) return cachedSettings;
  try {
    cachedSettings =
      typeof window === "undefined"
        ? DEFAULT_AGENT_CURSOR_SETTINGS
        : parseSettings(window.localStorage.getItem(AGENT_CURSOR_SETTINGS_STORAGE_KEY));
  } catch {
    cachedSettings = DEFAULT_AGENT_CURSOR_SETTINGS;
  }
  return cachedSettings;
}

export function updateAgentCursorSettings(patch: Partial<AgentCursorSettings>): AgentCursorSettings {
  const current = getAgentCursorSettings();
  const next: AgentCursorSettings = { ...current, ...patch };
  if (
    current.showAgentCursor === next.showAgentCursor &&
    current.nameLabel === next.nameLabel &&
    current.windowBorder === next.windowBorder &&
    current.reduceMotion === next.reduceMotion
  ) {
    return current;
  }
  cachedSettings = next;
  try {
    if (typeof window !== "undefined") {
      window.localStorage.setItem(AGENT_CURSOR_SETTINGS_STORAGE_KEY, JSON.stringify(next));
    }
  } catch {
    // Keep in-memory update even if storage is unavailable.
  }
  for (const listener of localListeners) listener();
  return next;
}

export function resetAgentCursorSettingsForTests(): void {
  cachedSettings = null;
  try {
    if (typeof window !== "undefined") {
      window.localStorage.removeItem(AGENT_CURSOR_SETTINGS_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors in isolated environments.
  }
  for (const listener of localListeners) listener();
}

function subscribeLocal(listener: () => void): () => void {
  localListeners.add(listener);
  return () => {
    localListeners.delete(listener);
  };
}

function getServerSnapshot(): AgentCursorSettings {
  return DEFAULT_AGENT_CURSOR_SETTINGS;
}

export function useAgentCursorSettings(client?: HostClient | null): AgentCursorSettings {
  const bridge = client && typeof client.watchSettings === "function" ? getOrCreateBridge(client) : null;
  return useSyncExternalStore(
    bridge ? bridge.subscribeStore : subscribeLocal,
    bridge ? bridge.getSnapshot : getAgentCursorSettings,
    getServerSnapshot,
  );
}
