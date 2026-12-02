// Client-side preferences for the unified agent cursor overlay.
// Defaults match cursorSpec.json: cursor visible, minimal name badge, OS reduced-motion preference.
import { useSyncExternalStore } from "react";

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
const listeners = new Set<() => void>();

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
  for (const listener of listeners) listener();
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
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useAgentCursorSettings(): AgentCursorSettings {
  return useSyncExternalStore(subscribe, getAgentCursorSettings, () => DEFAULT_AGENT_CURSOR_SETTINGS);
}
