// Unified Realtime Live Voice & macOS stealth pasteboard preferences (separate localStorage key
// from dictation preferences so existing `goat2:voice-preferences:v1` remains strictly unchanged).
import { useSyncExternalStore } from "react";
import type { LiveVoiceByokProvider, LiveVoiceTransportKind } from "@goat2/contracts-rs";

export type LiveVoiceTransportPreference = "auto" | LiveVoiceTransportKind;

export const LIVE_VOICE_CHOICES = [
  "marin",
  "alloy",
  "ash",
  "ballad",
  "cedar",
  "coral",
  "echo",
  "sage",
  "shimmer",
  "verse",
] as const;

export interface LiveVoicePreferences {
  readonly liveTransport: LiveVoiceTransportPreference;
  readonly liveByokProvider: LiveVoiceByokProvider;
  readonly liveVoice: string;
  readonly liveBargeInEnabled: boolean;
  readonly stealthPasteHandoff: boolean;
}

export const LIVE_VOICE_PREFERENCES_STORAGE_KEY = "goat2:live-voice-preferences:v1";
export const LIVE_VOICE_PREFERENCES_CHANGED_EVENT = "goat2:live-voice-preferences-changed";

export const DEFAULT_LIVE_VOICE_PREFERENCES: LiveVoicePreferences = {
  liveTransport: "auto",
  liveByokProvider: "openai",
  liveVoice: "marin",
  liveBargeInEnabled: true,
  stealthPasteHandoff: true,
};

export function isLiveVoiceTransportPreference(value: unknown): value is LiveVoiceTransportPreference {
  return (
    value === "auto" ||
    value === "codex_webrtc_v3_byos" ||
    value === "byok_realtime" ||
    value === "composable_pipeline"
  );
}

export function isLiveVoiceByokProvider(value: unknown): value is LiveVoiceByokProvider {
  return value === "openai" || value === "gemini";
}

function normalizeLiveVoice(value: unknown): string {
  if (typeof value !== "string") return DEFAULT_LIVE_VOICE_PREFERENCES.liveVoice;
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > 64 || !/^[a-zA-Z0-9_-]+$/u.test(trimmed)) {
    return DEFAULT_LIVE_VOICE_PREFERENCES.liveVoice;
  }
  return trimmed;
}

export function parseLiveVoicePreferences(raw: string | null): LiveVoicePreferences {
  if (!raw) return DEFAULT_LIVE_VOICE_PREFERENCES;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return DEFAULT_LIVE_VOICE_PREFERENCES;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    return DEFAULT_LIVE_VOICE_PREFERENCES;
  }
  const record = parsed as Record<string, unknown>;
  return {
    liveTransport: isLiveVoiceTransportPreference(record["liveTransport"])
      ? record["liveTransport"]
      : DEFAULT_LIVE_VOICE_PREFERENCES.liveTransport,
    liveByokProvider: isLiveVoiceByokProvider(record["liveByokProvider"])
      ? record["liveByokProvider"]
      : DEFAULT_LIVE_VOICE_PREFERENCES.liveByokProvider,
    liveVoice: normalizeLiveVoice(record["liveVoice"]),
    liveBargeInEnabled:
      typeof record["liveBargeInEnabled"] === "boolean"
        ? record["liveBargeInEnabled"]
        : DEFAULT_LIVE_VOICE_PREFERENCES.liveBargeInEnabled,
    stealthPasteHandoff:
      typeof record["stealthPasteHandoff"] === "boolean"
        ? record["stealthPasteHandoff"]
        : DEFAULT_LIVE_VOICE_PREFERENCES.stealthPasteHandoff,
  };
}

function readRaw(): string | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage.getItem(LIVE_VOICE_PREFERENCES_STORAGE_KEY);
  } catch {
    return null;
  }
}

export function readLiveVoicePreferences(): LiveVoicePreferences {
  return parseLiveVoicePreferences(readRaw());
}

export function writeLiveVoicePreferences(prefs: LiveVoicePreferences): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(LIVE_VOICE_PREFERENCES_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Storage can be full or blocked in private mode.
  }
  window.dispatchEvent(new Event(LIVE_VOICE_PREFERENCES_CHANGED_EVENT));
}

export function subscribeLiveVoicePreferences(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === LIVE_VOICE_PREFERENCES_STORAGE_KEY) listener();
  };
  window.addEventListener(LIVE_VOICE_PREFERENCES_CHANGED_EVENT, listener);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(LIVE_VOICE_PREFERENCES_CHANGED_EVENT, listener);
    window.removeEventListener("storage", onStorage);
  };
}

let snapshotRaw: string | null = null;
let snapshot: LiveVoicePreferences = DEFAULT_LIVE_VOICE_PREFERENCES;

function getSnapshot(): LiveVoicePreferences {
  const raw = readRaw();
  if (raw !== snapshotRaw) {
    snapshotRaw = raw;
    snapshot = parseLiveVoicePreferences(raw);
  }
  return snapshot;
}

export function useLiveVoicePreferences(): LiveVoicePreferences {
  return useSyncExternalStore(
    subscribeLiveVoicePreferences,
    getSnapshot,
    () => DEFAULT_LIVE_VOICE_PREFERENCES,
  );
}
