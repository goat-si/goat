// Dictation preferences chosen in Settings › Voice and read by the composer's voice control. They live in this
// device's localStorage; writers announce a change in this tab with a custom event, and other tabs see the
// browser's storage event, so an open composer or Settings page follows a change without a reload.
import { parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import { useSyncExternalStore } from "react";

export type VoiceInputLanguage = "auto" | "en" | "ko" | "ja" | "zh";

export type DictationShortcutMode = "hold" | "toggle";

export interface VoicePreferences {
  readonly language: VoiceInputLanguage;
  /** The dictation shortcut is on. */
  readonly pushToTalkEnabled: boolean;
  /** A chosen shortcut ("mod+shift+y"); null follows this platform's default. */
  readonly shortcut: string | null;
  readonly shortcutMode: DictationShortcutMode;
  /** Off keeps the recording after stop until the person asks for the transcript; on transcribes right away. */
  readonly transcribeAfterStop: boolean;
}

export const VOICE_PREFERENCES_STORAGE_KEY = "goat2:voice-preferences:v1";
export const VOICE_PREFERENCES_CHANGED_EVENT = "goat2:voice-preferences-changed";

export const DEFAULT_VOICE_PREFERENCES: VoicePreferences = {
  language: "auto",
  pushToTalkEnabled: false,
  shortcut: null,
  shortcutMode: "hold",
  transcribeAfterStop: true,
};

/** The locale sent to the host for each chosen language; "auto" uses the browser language. */
const LANGUAGE_LOCALES: Readonly<Record<Exclude<VoiceInputLanguage, "auto">, string>> = {
  en: "en-US",
  ko: "ko-KR",
  ja: "ja-JP",
  zh: "zh-CN",
};

export function isVoiceInputLanguage(value: unknown): value is VoiceInputLanguage {
  return value === "auto" || value === "en" || value === "ko" || value === "ja" || value === "zh";
}

/** Parses the stored JSON; anything missing or malformed falls back to the default for that field. */
export function parseVoicePreferences(raw: string | null): VoicePreferences {
  if (!raw) return DEFAULT_VOICE_PREFERENCES;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return DEFAULT_VOICE_PREFERENCES;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    return DEFAULT_VOICE_PREFERENCES;
  }
  const record = parsed as Record<string, unknown>;
  const language = record["language"];
  const pushToTalkEnabled = record["pushToTalkEnabled"];
  const shortcut = record["shortcut"];
  const transcribeAfterStop = record["transcribeAfterStop"];
  return {
    language: isVoiceInputLanguage(language) ? language : DEFAULT_VOICE_PREFERENCES.language,
    pushToTalkEnabled:
      typeof pushToTalkEnabled === "boolean" ? pushToTalkEnabled : DEFAULT_VOICE_PREFERENCES.pushToTalkEnabled,
    shortcut: typeof shortcut === "string" && parseKeybindingShortcut(shortcut) !== null ? shortcut : null,
    shortcutMode: record["shortcutMode"] === "toggle" ? "toggle" : "hold",
    transcribeAfterStop:
      typeof transcribeAfterStop === "boolean" ? transcribeAfterStop : DEFAULT_VOICE_PREFERENCES.transcribeAfterStop,
  };
}

function readRaw(): string | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage.getItem(VOICE_PREFERENCES_STORAGE_KEY);
  } catch {
    return null;
  }
}

export function readVoicePreferences(): VoicePreferences {
  return parseVoicePreferences(readRaw());
}

export function writeVoicePreferences(prefs: VoicePreferences): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(VOICE_PREFERENCES_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Storage can be full or blocked in private mode; the page keeps working with what it has.
  }
  window.dispatchEvent(new Event(VOICE_PREFERENCES_CHANGED_EVENT));
}

export function subscribeVoicePreferences(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (event: StorageEvent) => {
    // A null key means another tab cleared all of storage.
    if (event.key === null || event.key === VOICE_PREFERENCES_STORAGE_KEY) listener();
  };
  window.addEventListener(VOICE_PREFERENCES_CHANGED_EVENT, listener);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(VOICE_PREFERENCES_CHANGED_EVENT, listener);
    window.removeEventListener("storage", onStorage);
  };
}

let snapshotRaw: string | null = null;
let snapshot: VoicePreferences = DEFAULT_VOICE_PREFERENCES;

function getSnapshot(): VoicePreferences {
  const raw = readRaw();
  if (raw !== snapshotRaw) {
    snapshotRaw = raw;
    snapshot = parseVoicePreferences(raw);
  }
  return snapshot;
}

export function useVoicePreferences(): VoicePreferences {
  return useSyncExternalStore(subscribeVoicePreferences, getSnapshot, () => DEFAULT_VOICE_PREFERENCES);
}

export function voiceLocale(
  prefs: VoicePreferences,
  browserLanguage: string = typeof navigator === "undefined" ? "" : navigator.language,
): string {
  if (prefs.language !== "auto") return LANGUAGE_LOCALES[prefs.language];
  return browserLanguage || "en-US";
}
