// Unified Realtime Live Voice & macOS stealth pasteboard preferences (separate localStorage key
// from dictation preferences so existing `goat2:voice-preferences:v1` remains strictly unchanged).
import { useSyncExternalStore } from "react";
import type { LiveVoiceTransportKind } from "@goat2/contracts-rs";

/**
 * "gemini_live" exists only on the v2 wire and bills a Google API key, so it is never chosen by "auto": the
 * person selects it in Settings on a host that offers it.
 */
export type LiveVoiceTransportPreference = "auto" | LiveVoiceTransportKind | "gemini_live";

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
  readonly liveVoice: string;
  readonly liveBargeInEnabled: boolean;
  /** Opt-in (macOS desktop only): also copy each dictation to the clipboard, hidden from clipboard history. */
  readonly stealthPasteHandoff: boolean;
}

export const LIVE_VOICE_PREFERENCES_STORAGE_KEY = "goat2:live-voice-preferences:v1";
export const LIVE_VOICE_PREFERENCES_CHANGED_EVENT = "goat2:live-voice-preferences-changed";

/**
 * The rollout switch of the Live v2 wire on web, off by default. The v2 channel is complete against the
 * contract and its tests, but the web client has not made a real call against a v2 host yet, and a review of
 * the landed host's source found gaps that only matter on that wire (docs/design/devlog/2026-12-17-live-web.md,
 * "Before the v2 switch flips"). Until then every call runs on the v1 wire, which every host serves. Setting
 * this key to "1" lets this browser negotiate v2 with a host that offers it.
 */
export const LIVE_V2_SWITCH_STORAGE_KEY = "goat2:live-v2";

export function isLiveV2Enabled(): boolean {
  try {
    return typeof localStorage !== "undefined" && localStorage.getItem(LIVE_V2_SWITCH_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

export const DEFAULT_LIVE_VOICE_PREFERENCES: LiveVoicePreferences = {
  liveTransport: "auto",
  liveVoice: "marin",
  liveBargeInEnabled: true,
  stealthPasteHandoff: false,
};

export function isLiveVoiceTransportPreference(value: unknown): value is LiveVoiceTransportPreference {
  return (
    value === "auto" ||
    value === "codex_webrtc_v3_byos" ||
    value === "byok_realtime" ||
    value === "composable_pipeline" ||
    value === "gemini_live"
  );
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
