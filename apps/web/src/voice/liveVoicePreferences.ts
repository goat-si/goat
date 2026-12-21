// Unified Realtime Live Voice & macOS stealth pasteboard preferences (separate localStorage key
// from dictation preferences so existing `goat2:voice-preferences:v1` remains strictly unchanged).
import { useSyncExternalStore } from "react";
import type { LiveVoiceTransportKind } from "@goat2/contracts-rs";

/**
 * "gemini_live" and "grok_live" exist only on the v2 wire and bill their own API keys, so they
 * are never chosen by "auto": the person selects them in Settings on a host that offers them.
 */
export type LiveVoiceTransportPreference =
  | "auto"
  | LiveVoiceTransportKind
  | "gemini_live"
  | "grok_live";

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
 * The kill switch of the Live v2 wire on web. v2 is on by default: a call negotiates it with a host that
 * advertises it (GET /api/speech/live/v2/capabilities) and stays on the v1 wire with a host that does not.
 * Setting this key to "0" turns v2 off for this browser at once, a call in progress included
 * (docs/design/devlog/2026-12-17-live-web-v2-activation.md). "1" also moves the Codex and OpenAI routes to v2 (below).
 */
export const LIVE_V2_SWITCH_STORAGE_KEY = "goat2:live-v2";

function readLiveV2Switch(): string | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage.getItem(LIVE_V2_SWITCH_STORAGE_KEY);
  } catch {
    // Storage blocked: nobody can have set the kill switch, so the default holds.
    return null;
  }
}

export function isLiveV2Enabled(): boolean {
  return readLiveV2Switch() !== "0";
}

/**
 * The Codex and OpenAI routes stay on v1 unless this browser opted in with "1". On the landed host a v2 Codex
 * session ends on the first Codex realtime error, and the Codex app-server reports one (a sideband handshake 404)
 * on every start while the call itself works; v1 never sees it. On the OpenAI route v2 turns a send into a host job
 * this page cannot approve yet (no exact payload on the wire), where v1 approves it on screen.
 */
export function isLiveV2OptedIn(): boolean {
  return readLiveV2Switch() === "1";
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
    value === "gemini_live" ||
    value === "grok_live"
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
