// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_VOICE_PREFERENCES,
  VOICE_PREFERENCES_STORAGE_KEY,
  parseVoicePreferences,
  readVoicePreferences,
  subscribeVoicePreferences,
  voiceLocale,
  writeVoicePreferences,
  type VoicePreferences,
} from "./voicePreferences.ts";

beforeEach(() => localStorage.clear());
afterEach(() => localStorage.clear());

describe("parseVoicePreferences", () => {
  it("falls back to the defaults for missing, malformed or non-object storage", () => {
    for (const raw of [null, "", "{", "not json", "null", "42", "\"ko\"", "[]", "[1,2]"]) {
      expect(parseVoicePreferences(raw)).toEqual(DEFAULT_VOICE_PREFERENCES);
    }
  });

  it("keeps each valid field and replaces each invalid one with its default", () => {
    expect(parseVoicePreferences(JSON.stringify({ language: "ja", pushToTalkEnabled: true, transcribeAfterStop: false }))).toEqual({
      ...DEFAULT_VOICE_PREFERENCES,
      language: "ja",
      pushToTalkEnabled: true,
      transcribeAfterStop: false,
    });
    expect(parseVoicePreferences(JSON.stringify({ language: "ko-KR", pushToTalkEnabled: "yes", transcribeAfterStop: 0 }))).toEqual(DEFAULT_VOICE_PREFERENCES);
    expect(parseVoicePreferences(JSON.stringify({ shortcut: "alt+f4+x", shortcutMode: "tap" }))).toEqual(DEFAULT_VOICE_PREFERENCES);
    expect(parseVoicePreferences(JSON.stringify({ transcribeAfterStop: false }))).toEqual({ ...DEFAULT_VOICE_PREFERENCES, transcribeAfterStop: false });
  });
});

describe("voice preference storage", () => {
  it("reads the defaults from empty storage and round-trips a write", () => {
    expect(readVoicePreferences()).toEqual(DEFAULT_VOICE_PREFERENCES);
    const chosen: VoicePreferences = { language: "zh", pushToTalkEnabled: true, shortcut: "mod+alt+j", shortcutMode: "toggle", transcribeAfterStop: false };
    writeVoicePreferences(chosen);
    expect(JSON.parse(localStorage.getItem(VOICE_PREFERENCES_STORAGE_KEY)!)).toEqual(chosen);
    expect(readVoicePreferences()).toEqual(chosen);
  });

  it("tells subscribers about a write in this tab and a change from another tab, and stops after unsubscribe", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeVoicePreferences(listener);
    writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, language: "ko" });
    expect(listener).toHaveBeenCalledTimes(1);
    window.dispatchEvent(new StorageEvent("storage", { key: VOICE_PREFERENCES_STORAGE_KEY }));
    expect(listener).toHaveBeenCalledTimes(2);
    // Another tab clearing all storage reports a null key.
    window.dispatchEvent(new StorageEvent("storage", { key: null }));
    expect(listener).toHaveBeenCalledTimes(3);
    window.dispatchEvent(new StorageEvent("storage", { key: "some-other-key" }));
    expect(listener).toHaveBeenCalledTimes(3);
    unsubscribe();
    writeVoicePreferences(DEFAULT_VOICE_PREFERENCES);
    expect(listener).toHaveBeenCalledTimes(3);
  });
});

describe("voiceLocale", () => {
  it("maps a chosen language to a full tag and automatic to the browser language", () => {
    expect(voiceLocale({ ...DEFAULT_VOICE_PREFERENCES, language: "ko" }, "fr-FR")).toBe("ko-KR");
    expect(voiceLocale({ ...DEFAULT_VOICE_PREFERENCES, language: "en" }, "fr-FR")).toBe("en-US");
    expect(voiceLocale({ ...DEFAULT_VOICE_PREFERENCES, language: "ja" }, "fr-FR")).toBe("ja-JP");
    expect(voiceLocale({ ...DEFAULT_VOICE_PREFERENCES, language: "zh" }, "fr-FR")).toBe("zh-CN");
    expect(voiceLocale(DEFAULT_VOICE_PREFERENCES, "fr-FR")).toBe("fr-FR");
    expect(voiceLocale(DEFAULT_VOICE_PREFERENCES, "")).toBe("en-US");
  });
});
