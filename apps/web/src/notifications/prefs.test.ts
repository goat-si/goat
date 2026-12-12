import { DEFAULT_HOST_NOTIFICATION_SETTINGS } from "@goat2/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  DEFAULT_NOTIFICATION_DELIVERY_MODE,
  DEFAULT_NOTIFICATION_SOUND_PRESETS,
  NOTIFICATION_DELIVERY_MODES,
  NOTIFICATION_PREFS_STORAGE_KEY,
  NOTIFICATION_SOUND_PRESETS,
  NotificationPrefs,
  clientModeToDeliveryMode,
  deliveryModeToClientMode,
  type PrefsHost,
  type PrefsStorage,
} from "./prefs.ts";
import {
  __resetSoundPresetAudioForTests,
  playPresetNotificationSound,
} from "./soundPresets.ts";

function createMemoryStorage(initial: Record<string, string> = {}): PrefsStorage & {
  readonly data: Map<string, string>;
} {
  const data = new Map<string, string>(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value);
    },
  };
}

afterEach(() => {
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("NotificationPrefs 4-way delivery mode & sound presets", () => {
  it("provides safe defaults when storage is empty or missing", () => {
    const prefs = new NotificationPrefs(null);
    expect(prefs.get()).toEqual({
      threadAlerts: "needs_you",
      botAlerts: "needs_you",
      botAlertsOnHost: false,
      hostNotifications: DEFAULT_HOST_NOTIFICATION_SETTINGS,
      hostNotificationsOnHost: false,
      mode: DEFAULT_NOTIFICATION_DELIVERY_MODE,
      modeIsExplicit: false,
      soundPresets: DEFAULT_NOTIFICATION_SOUND_PRESETS,
    });
    expect(prefs.mode()).toBe("notification");
    expect(prefs.soundPresets()).toEqual({ completed: "chime", needsInput: "bell" });
  });

  it("maps bidirectionally between 4-way delivery mode and client notification mode", () => {
    const pairs = [
      ["off", "off"],
      ["notification", "notifications"],
      ["sound", "sound"],
      ["both", "notifications-and-sound"],
    ] as const;

    for (const [delivery, client] of pairs) {
      expect(deliveryModeToClientMode(delivery)).toBe(client);
      expect(clientModeToDeliveryMode(client)).toBe(delivery);
    }
    expect(NOTIFICATION_DELIVERY_MODES).toEqual(["off", "notification", "sound", "both"]);
    expect(NOTIFICATION_SOUND_PRESETS).toEqual(["chime", "subtle", "bell", "ping", "none"]);
  });

  it("persists mode and per-kind sound presets and notifies subscribers", () => {
    const storage = createMemoryStorage();
    const prefs = new NotificationPrefs(storage);
    const listener = vi.fn();
    const unsub = prefs.subscribe(listener);

    expect(prefs.get().modeIsExplicit).toBe(false);
    prefs.setMode("both");
    expect(prefs.mode()).toBe("both");
    expect(prefs.get().modeIsExplicit).toBe(true);
    expect(listener).toHaveBeenCalledTimes(1);

    // No-op write with identical value does not notify again.
    prefs.setMode("both");
    expect(listener).toHaveBeenCalledTimes(1);

    prefs.setSoundPreset("completed", "subtle");
    prefs.setSoundPreset("needs-input", "ping");
    expect(prefs.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });
    expect(listener).toHaveBeenCalledTimes(3);

    // Invalid values are ignored without mutating state.
    prefs.setMode("bogus" as never);
    prefs.setSoundPreset("completed", "airhorn" as never);
    expect(prefs.mode()).toBe("both");
    expect(prefs.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });
    expect(listener).toHaveBeenCalledTimes(3);

    // Reload from the same storage preserves mode and presets.
    const reloaded = new NotificationPrefs(storage);
    expect(reloaded.mode()).toBe("both");
    expect(reloaded.get().modeIsExplicit).toBe(true);
    expect(reloaded.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });

    unsub();
  });

  it("validates corrupt or partial stored payloads on read with safe fallbacks", () => {
    for (const raw of [
      "{not-json",
      JSON.stringify(["array"]),
      JSON.stringify({ mode: "invalid", soundPresets: { completed: "bad", needsInput: 42 } }),
      JSON.stringify({ mode: null, soundPresets: "not-an-object" }),
    ]) {
      const storage = createMemoryStorage({ [NOTIFICATION_PREFS_STORAGE_KEY]: raw });
      const prefs = new NotificationPrefs(storage);
      expect(prefs.mode()).toBe("notification");
      expect(prefs.soundPresets()).toEqual({ completed: "chime", needsInput: "bell" });
    }

    // Valid partial soundPresets retains valid field and falls back on invalid sibling.
    const partial = createMemoryStorage({
      [NOTIFICATION_PREFS_STORAGE_KEY]: JSON.stringify({
        mode: "sound",
        soundPresets: { completed: "none", needsInput: "invalid" },
      }),
    });
    const prefs = new NotificationPrefs(partial);
    expect(prefs.mode()).toBe("sound");
    expect(prefs.soundPresets()).toEqual({ completed: "none", needsInput: "bell" });
  });

  it("localizes host save error fallback in EN and KO when host rejects bot alerts without a message", async () => {
    const storage = createMemoryStorage();
    const prefs = new NotificationPrefs(storage);
    let settingsCb: ((settings: { goatBotAlerts?: string } | null) => void) | null = null;
    const host: PrefsHost = {
      watchSettings: (cb) => {
        settingsCb = cb as (settings: { goatBotAlerts?: string } | null) => void;
        cb({ goatBotAlerts: "needs_you" } as never);
        return () => {
          settingsCb = null;
        };
      },
      command: vi.fn(async () => ({
        type: "command_result" as const,
        reqId: "1",
        ok: false,
      })),
    };

    const detach = prefs.attach(host);
    expect(settingsCb).not.toBeNull();
    expect(prefs.get().botAlertsOnHost).toBe(true);

    setWebLocaleForTest("en");
    expect(await prefs.setBotAlerts(host, "off")).toBe("The host did not save the setting.");

    setWebLocaleForTest("ko");
    expect(await prefs.setBotAlerts(host, "off")).toBe("호스트에 설정을 저장하지 못했어요.");

    detach();
    expect(prefs.get().botAlertsOnHost).toBe(false);
  });

  it("keeps mode synchronized with an attached external mode source without drift", () => {
    const storage = createMemoryStorage();
    const prefs = new NotificationPrefs(storage);
    let externalMode: "off" | "notification" | "sound" | "both" = "sound";
    const externalListeners = new Set<() => void>();
    const setExternal = (next: "off" | "notification" | "sound" | "both") => {
      externalMode = next;
      for (const listener of externalListeners) listener();
    };

    const detach = prefs.attachModeSource({
      get: () => externalMode,
      set: setExternal,
      subscribe: (listener) => {
        externalListeners.add(listener);
        return () => externalListeners.delete(listener);
      },
    });

    // Immediately reflects external source on attach.
    expect(prefs.mode()).toBe("sound");

    // External updates propagate into NotificationPrefs and notify listeners.
    const listener = vi.fn();
    const unsub = prefs.subscribe(listener);
    setExternal("both");
    expect(prefs.mode()).toBe("both");
    expect(listener).toHaveBeenCalledTimes(1);

    // Writes via prefs.setMode propagate back to the external source.
    prefs.setMode("off");
    expect(externalMode).toBe("off");
    expect(prefs.mode()).toBe("off");

    unsub();
    detach();
  });

  it("deduplicates back-to-back preset playback, falls back on suspended AudioContext, and preserves default native sound files", async () => {
    __resetSoundPresetAudioForTests();
    const originalAudioContext = (globalThis as { AudioContext?: unknown }).AudioContext;
    try {
      // 1. Default presets with preferFallbackForDefault delegate to fallbackPlay.
      const fallback = vi.fn(async () => {});
      expect(
        await playPresetNotificationSound("chime", "completion", () => true, fallback, {
          preferFallbackForDefault: true,
        }),
      ).toBe(true);
      expect(fallback).toHaveBeenCalledTimes(1);

      // 2. Suspended synth AudioContext falls back to fallbackPlay instead of silently returning false.
      class SuspendedAudioContext {
        state = "suspended";
        currentTime = 0;
        destination = {};
        resume = vi.fn(async () => {});
        createOscillator = vi.fn();
        createGain = vi.fn();
      }
      (globalThis as { AudioContext?: unknown }).AudioContext = SuspendedAudioContext;
      __resetSoundPresetAudioForTests();
      const suspendedFallback = vi.fn(async () => {});
      expect(
        await playPresetNotificationSound("ping", "completion", () => true, suspendedFallback),
      ).toBe(true);
      expect(suspendedFallback).toHaveBeenCalledTimes(1);

      // 3. Back-to-back alerts of the same kind merge cleanly while the first tone is active.
      const started: number[] = [];
      class RunningAudioContext {
        state = "running";
        currentTime = 0;
        destination = {};
        createOscillator() {
          return {
            type: "sine",
            frequency: { setValueAtTime: vi.fn() },
            connect: vi.fn(),
            start: (t?: number) => {
              started.push(t ?? 0);
            },
            stop: vi.fn(),
          };
        }
        createGain() {
          return {
            gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn() },
            connect: vi.fn(),
          };
        }
      }
      (globalThis as { AudioContext?: unknown }).AudioContext = RunningAudioContext;
      __resetSoundPresetAudioForTests();
      const first = await playPresetNotificationSound("ping", "completion", () => true, undefined, {
        deduplicate: true,
      });
      const second = await playPresetNotificationSound("ping", "completion", () => true, undefined, {
        deduplicate: true,
      });
      expect(first).toBe(true);
      expect(second).toBe(false);
      expect(started.length).toBeGreaterThan(0);
    } finally {
      __resetSoundPresetAudioForTests();
      if (originalAudioContext === undefined) {
        delete (globalThis as { AudioContext?: unknown }).AudioContext;
      } else {
        (globalThis as { AudioContext?: unknown }).AudioContext = originalAudioContext;
      }
    }
  });
});
