// @vitest-environment jsdom
// Settings › Notifications 4-way alert style, sound presets, localization, persistence, and ThreadNotifications wiring.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeHost } from "../../../host/fakeHost.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { HostClient } from "../../../host/client.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { UiStore } from "../../../ui-state/uiState.ts";
import { ThreadNotifications } from "../../../notifications/ThreadNotifications.tsx";
import { setNotificationBadge, watchNotificationBadge } from "../../../notifications/badge.ts";
import type { BotAlerts, ThreadAlerts } from "../../../notifications/cards.ts";
import { notificationPrefs } from "../../../notifications/prefs.ts";
import { NotificationSettingsScreen } from "./NotificationSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";
import { v1Notifications } from "./notifications.ts";
import {
  __resetClientSettingsForTests,
  getClientSettings,
  updateClientSettings,
} from "../hooks/useSettings.ts";
import * as threadNotificationsModule from "../../threadNotifications.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const CLIENT_SETTINGS_KEY = "goat2:v1-client-settings";

interface MockNotificationClass {
  permission: NotificationPermission;
  requestPermission: ReturnType<typeof vi.fn<() => Promise<NotificationPermission>>>;
}

let cleanup: (() => void) | null = null;
let mockNotification: MockNotificationClass;
let audioConstructed = 0;
let audioResumed = 0;

class FakeAudioContext {
  state = "running";
  destination = {};
  currentTime = 0;
  constructor() {
    audioConstructed += 1;
  }
  resume() {
    audioResumed += 1;
    return Promise.resolve();
  }
  decodeAudioData() {
    return Promise.resolve({ duration: 0.5 });
  }
  createBufferSource() {
    return { buffer: null, connect() {}, start() {} };
  }
}

function installNotificationMock(permission: NotificationPermission = "granted") {
  const requestPermission = vi.fn<() => Promise<NotificationPermission>>(async () => {
    MockNotification.permission = permission;
    return permission;
  });
  class MockNotification extends EventTarget {
    static permission: NotificationPermission = permission;
    static requestPermission = requestPermission;
    close() {}
  }
  mockNotification = MockNotification;
  Object.defineProperty(window, "Notification", { value: MockNotification, configurable: true, writable: true });
  Object.defineProperty(globalThis, "Notification", { value: MockNotification, configurable: true, writable: true });
  Object.defineProperty(window, "isSecureContext", { value: true, configurable: true, writable: true });
  return MockNotification;
}

async function flushMicrotasks() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function renderSettings(
  overrides: Partial<{
    threadAlerts: ThreadAlerts;
    onThreadAlertsChange: (v: ThreadAlerts) => void;
    botAlerts: BotAlerts;
    onBotAlertsChange: (v: BotAlerts) => void;
    botAlertsStatus: string | null;
    botAlertsSaving: boolean;
  }> = {},
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const props = {
    threadAlerts: "needs_you" as ThreadAlerts,
    onThreadAlertsChange: vi.fn(),
    botAlerts: "needs_you" as BotAlerts,
    onBotAlertsChange: vi.fn(),
    botAlertsStatus: null,
    botAlertsSaving: false,
    ...overrides,
  };
  act(() => {
    root.render(createElement(V1I18n, null, createElement(NotificationSettingsScreen, props)));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { container, props };
}

async function openSelectMenu(container: HTMLElement, ariaLabel: string): Promise<HTMLElement[]> {
  const trigger = container.querySelector<HTMLElement>(`[aria-label="${ariaLabel}"]`);
  if (!trigger) throw new Error(`Missing select trigger "${ariaLabel}"`);
  await act(async () => {
    trigger.click();
  });
  await flushMicrotasks();
  const listboxes = Array.from(document.querySelectorAll<HTMLElement>('[role="listbox"]')).filter(
    (lb) => !lb.hasAttribute("data-closed") && !lb.closest("[data-closed]") && !lb.closest("[hidden]"),
  );
  const activeListbox = listboxes.at(-1);
  if (activeListbox) {
    return Array.from(activeListbox.querySelectorAll<HTMLElement>('[role="option"]'));
  }
  return Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).filter(
    (el) => !el.closest("[data-closed]") && !el.closest("[hidden]"),
  );
}

async function selectOption(container: HTMLElement, ariaLabel: string, label: string) {
  const options = await openSelectMenu(container, ariaLabel);
  const target = options.find((el) => el.textContent?.trim() === label);
  if (!target) throw new Error(`Option "${label}" not found among: ${options.map((o) => o.textContent).join(", ")}`);
  await act(async () => {
    target.click();
  });
  await flushMicrotasks();
}

async function openModeMenu(container: HTMLElement): Promise<HTMLElement[]> {
  return openSelectMenu(container, "Alert style");
}

async function selectModeOption(container: HTMLElement, label: string) {
  await selectOption(container, "Alert style", label);
}

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest("en");
  __resetClientSettingsForTests();
  notificationPrefs.reload();
  setNotificationBadge(0);
  audioConstructed = 0;
  audioResumed = 0;
  installNotificationMock("granted");
  vi.stubGlobal("AudioContext", FakeAudioContext);
  vi.stubGlobal("fetch", vi.fn(async () => ({ arrayBuffer: async () => new ArrayBuffer(0) })));
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  setWebLocaleForTest(null);
  __resetClientSettingsForTests();
  notificationPrefs.reload();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  document.body.innerHTML = "";
});

describe("NotificationSettingsScreen 4-way alert style, sound presets & persistence", () => {
  it("renders all four delivery modes with default 'Notification'", async () => {
    const { container } = renderSettings();
    const trigger = container.querySelector<HTMLElement>('[aria-label="Alert style"]');
    expect(trigger?.textContent?.trim()).toBe("Notification");
    expect(v1Notifications.mode()).toBe("notifications");
    expect(notificationPrefs.mode()).toBe("notification");

    const options = await openModeMenu(container);
    expect(options.map((o) => o.textContent?.trim())).toEqual([
      "Off",
      "Notification",
      "Sound",
      "Notification and sound",
    ]);
  });

  it("switches through all four modes, syncs notificationPrefs, unlocks audio only for sound modes, and persists across reload", async () => {
    const seenModes: string[] = [];
    const unsubscribe = v1Notifications.subscribe(() => seenModes.push(v1Notifications.mode()));
    const { container } = renderSettings();
    const trigger = () => container.querySelector<HTMLElement>('[aria-label="Alert style"]')?.textContent?.trim();

    // 1. Notification -> Sound (no Notification permission needed, unlocks audio)
    const resumeBeforeSound = audioResumed;
    await selectModeOption(container, "Sound");
    expect(trigger()).toBe("Sound");
    expect(v1Notifications.mode()).toBe("sound");
    expect(notificationPrefs.mode()).toBe("sound");
    expect(mockNotification.requestPermission).not.toHaveBeenCalled();
    expect(audioResumed).toBeGreaterThan(resumeBeforeSound);
    expect(JSON.parse(localStorage.getItem(CLIENT_SETTINGS_KEY) ?? "{}")).toMatchObject({ notificationMode: "sound" });

    // Simulate reload: clear memory cache and verify localStorage restores "sound".
    act(() => {
      __resetClientSettingsForTests();
      notificationPrefs.reload();
    });
    expect(v1Notifications.mode()).toBe("sound");
    expect(notificationPrefs.mode()).toBe("sound");
    expect(trigger()).toBe("Sound");

    // 2. Sound -> Off (no permission request, no audio unlock)
    const resumeBeforeOff = audioResumed;
    await selectModeOption(container, "Off");
    expect(trigger()).toBe("Off");
    expect(v1Notifications.mode()).toBe("off");
    expect(notificationPrefs.mode()).toBe("off");
    expect(mockNotification.requestPermission).not.toHaveBeenCalled();
    expect(audioResumed).toBe(resumeBeforeOff);
    act(() => {
      __resetClientSettingsForTests();
      notificationPrefs.reload();
    });
    expect(v1Notifications.mode()).toBe("off");
    expect(notificationPrefs.mode()).toBe("off");

    // 3. Off -> Notification and sound (requests permission AND unlocks audio)
    const resumeBeforeBoth = audioResumed;
    await selectModeOption(container, "Notification and sound");
    expect(trigger()).toBe("Notification and sound");
    expect(v1Notifications.mode()).toBe("notifications-and-sound");
    expect(notificationPrefs.mode()).toBe("both");
    expect(mockNotification.requestPermission).toHaveBeenCalledTimes(1);
    expect(audioResumed).toBeGreaterThan(resumeBeforeBoth);
    act(() => {
      __resetClientSettingsForTests();
      notificationPrefs.reload();
    });
    expect(v1Notifications.mode()).toBe("notifications-and-sound");
    expect(notificationPrefs.mode()).toBe("both");

    // 4. Notification and sound -> Notification (requests permission, no audio unlock)
    const resumeBeforeBanners = audioResumed;
    await selectModeOption(container, "Notification");
    expect(trigger()).toBe("Notification");
    expect(v1Notifications.mode()).toBe("notifications");
    expect(notificationPrefs.mode()).toBe("notification");
    expect(mockNotification.requestPermission).toHaveBeenCalledTimes(2);
    expect(audioResumed).toBe(resumeBeforeBanners);
    act(() => {
      __resetClientSettingsForTests();
      notificationPrefs.reload();
    });
    expect(v1Notifications.mode()).toBe("notifications");
    expect(notificationPrefs.mode()).toBe("notification");

    expect(seenModes).toContain("sound");
    expect(seenModes).toContain("off");
    expect(seenModes).toContain("notifications-and-sound");
    expect(seenModes).toContain("notifications");
    expect(audioConstructed).toBeGreaterThanOrEqual(1);
    unsubscribe();
  });

  it("refuses banner modes when permission is denied or context is insecure, while allowing Sound", async () => {
    installNotificationMock("denied");
    localStorage.setItem(CLIENT_SETTINGS_KEY, JSON.stringify({ notificationMode: "off" }));
    __resetClientSettingsForTests();

    const { container } = renderSettings();
    expect(v1Notifications.mode()).toBe("off");

    await selectModeOption(container, "Notification and sound");
    expect(v1Notifications.mode()).toBe("off");
    expect(container.textContent).toContain("Allow notifications in your browser or system settings.");

    // Sound succeeds without notification permission.
    await selectModeOption(container, "Sound");
    expect(v1Notifications.mode()).toBe("sound");
    expect(notificationPrefs.mode()).toBe("sound");
    expect(container.textContent).not.toContain("Allow notifications in your browser or system settings.");

    // Insecure context refuses banner mode too.
    Object.defineProperty(window, "isSecureContext", { value: false, configurable: true, writable: true });
    await selectModeOption(container, "Notification");
    expect(v1Notifications.mode()).toBe("sound");
    expect(container.textContent).toContain("Notifications need a supported browser over HTTPS, or the desktop app. Sound only is still available.");
  });

  it("persists completed and needs-input sound presets and previews non-none presets", async () => {
    const playSpy = vi.spyOn(threadNotificationsModule, "playNotificationSound").mockResolvedValue(undefined);
    const { container } = renderSettings();

    const completedTrigger = () =>
      container.querySelector<HTMLElement>('[aria-label="Completed sound preset"]')?.textContent?.trim();
    const needsInputTrigger = () =>
      container.querySelector<HTMLElement>('[aria-label="Needs input sound preset"]')?.textContent?.trim();

    expect(completedTrigger()).toBe("Chime");
    expect(needsInputTrigger()).toBe("Bell");

    await selectOption(container, "Completed sound preset", "Subtle");
    await selectOption(container, "Needs input sound preset", "Ping");
    expect(notificationPrefs.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });
    expect(completedTrigger()).toBe("Subtle");
    expect(needsInputTrigger()).toBe("Ping");

    // Reload from localStorage keeps chosen presets.
    act(() => notificationPrefs.reload());
    expect(notificationPrefs.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });

    // Preview button unlocks audio and plays the matching sound kind.
    const completedPreview = container.querySelector<HTMLButtonElement>('[data-sound-preview="completed"]');
    const needsInputPreview = container.querySelector<HTMLButtonElement>('[data-sound-preview="needs-input"]');
    expect(completedPreview?.disabled).toBe(false);
    expect(needsInputPreview?.disabled).toBe(false);
    await act(async () => {
      completedPreview?.click();
      needsInputPreview?.click();
    });
    expect(playSpy).toHaveBeenCalledWith("completion", expect.any(Function));
    expect(playSpy).toHaveBeenCalledWith("input", expect.any(Function));

    // Selecting "None" disables its Preview button.
    await selectOption(container, "Completed sound preset", "None");
    expect(notificationPrefs.soundPresets().completed).toBe("none");
    expect(container.querySelector<HTMLButtonElement>('[data-sound-preview="completed"]')?.disabled).toBe(true);
    playSpy.mockRestore();
  });

  it("renders all NotificationSettingsScreen copy in Korean when locale switches to ko", async () => {
    installNotificationMock("default");
    const { container } = renderSettings();
    expect(container.textContent).toContain("Alert style");
    expect(container.textContent).toContain("Completed sound");
    expect(container.textContent).toContain("Needs input sound");
    expect(container.textContent).toContain("Allow notifications");
    expect(container.textContent).toContain("Thread alerts");
    expect(container.textContent).toContain("Bot alerts");

    await act(async () => {
      setWebLocaleForTest("ko");
    });

    expect(container.textContent).toContain("알림 방식");
    expect(container.textContent).toContain("완료 소리");
    expect(container.textContent).toContain("입력 필요 소리");
    expect(container.textContent).toContain("미리 듣기");
    expect(container.textContent).toContain("알림 허용");
    expect(container.textContent).toContain("스레드 알림 범위");
    expect(container.textContent).toContain("봇 알림");
    expect(container.textContent).toContain("이 컴퓨터");
    expect(container.querySelector('[aria-label="알림 방식"]')?.textContent?.trim()).toBe("알림");
    expect(container.querySelector('[aria-label="완료 소리 프리셋"]')?.textContent?.trim()).toBe("차임");
    expect(container.querySelector('[aria-label="입력 필요 소리 프리셋"]')?.textContent?.trim()).toBe("벨");
  });

  it("updates Allow notifications row visibility as mode switches and permission changes on window focus", async () => {
    installNotificationMock("default");
    const { container } = renderSettings({ botAlerts: "needs_you" });

    // Default mode is "notifications" with permission "default": Allow notifications row is visible.
    expect(container.querySelector("#allow-notifications")).not.toBeNull();

    // Switching to "Sound" hides the thread Allow notifications row, revealing BotAlertRow's permission button.
    await selectModeOption(container, "Sound");
    expect(container.querySelector("#allow-notifications")).toBeNull();
    expect(container.textContent).toContain("Allow notifications");

    // Granting permission in system settings and focusing the window clears BotAlertRow's button too.
    mockNotification.permission = "granted";
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(container.textContent).not.toContain("Allow notifications");
  });

  it("validates stored notificationMode on read and keeps memory untouched if localStorage.setItem fails", async () => {
    for (const raw of [
      JSON.stringify({ notificationMode: "bogus" }),
      JSON.stringify({ notificationMode: null }),
      JSON.stringify({ notificationMode: 42 }),
      JSON.stringify(["not", "an", "object"]),
      "{invalid-json",
    ]) {
      localStorage.setItem(CLIENT_SETTINGS_KEY, raw);
      __resetClientSettingsForTests();
      expect(getClientSettings().notificationMode).toBe("notifications");
    }

    // Invalid patch is refused without mutating state or storage.
    const invalidOk = await updateClientSettings({ notificationMode: "bogus" as never });
    expect(invalidOk).toBe(false);
    expect(getClientSettings().notificationMode).toBe("notifications");

    // Storage write error leaves in-memory state unchanged (no UI/coordinator drift).
    const setItemSpy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("QuotaExceededError");
    });
    const listener = vi.fn();
    const unsubscribe = v1Notifications.subscribe(listener);
    const saved = await updateClientSettings({ notificationMode: "sound" });
    expect(saved).toBe(false);
    expect(getClientSettings().notificationMode).toBe("notifications");
    expect(listener).not.toHaveBeenCalled();
    unsubscribe();
    setItemSpy.mockRestore();
  });
});

describe("ThreadNotifications audio unlock and dock badge across all 4 modes (S19)", () => {
  function mountThreadNotifications() {
    const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-11-30T09:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "notifications-modes" });
    const ui = new UiStore({ mode: "threads", threadId: "t-billing" }, null);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: false, build: null },
          children: createElement(ThreadNotifications, { ui }),
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      client.close();
    };
    return { fake, client, ui };
  }

  it("unlocks audio immediately in desktop app and on first gesture in browser only for sound modes", async () => {
    const unlockSpy = vi.spyOn(threadNotificationsModule, "unlockNotificationAudio").mockImplementation(() => {});
    // Also spy on v1Notifications.unlockAudio since v1Notifications captured the direct function reference.
    const kitUnlockSpy = vi.spyOn(v1Notifications, "unlockAudio").mockImplementation(() => {});

    // Start in "notifications" (no sound): neither startup nor gestures unlock audio.
    await updateClientSettings({ notificationMode: "notifications" });
    mountThreadNotifications();
    await flushMicrotasks();
    document.dispatchEvent(new Event("pointerdown"));
    document.dispatchEvent(new Event("keydown"));
    expect(kitUnlockSpy).not.toHaveBeenCalled();

    // Switch to "sound" in browser: no immediate unlock, unlocks on pointerdown and keydown.
    await act(async () => {
      await v1Notifications.setMode("sound");
    });
    expect(kitUnlockSpy).toHaveBeenCalledTimes(0);
    document.dispatchEvent(new Event("pointerdown"));
    expect(kitUnlockSpy).toHaveBeenCalledTimes(1);
    document.dispatchEvent(new Event("keydown"));
    expect(kitUnlockSpy).toHaveBeenCalledTimes(2);

    // Switch to "off": removes gesture listeners.
    await act(async () => {
      await v1Notifications.setMode("off");
    });
    document.dispatchEvent(new Event("pointerdown"));
    expect(kitUnlockSpy).toHaveBeenCalledTimes(2);

    // Desktop app unlocks immediately when switching to "notifications-and-sound".
    (window as { goat2Desktop?: { platform: string; revealWindow: () => Promise<void>; setNotificationBadge: () => Promise<void> } }).goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
    };
    await act(async () => {
      await v1Notifications.setMode("notifications-and-sound");
    });
    expect(kitUnlockSpy).toHaveBeenCalledTimes(3);

    unlockSpy.mockRestore();
    kitUnlockSpy.mockRestore();
  });

  it("shows dock badge only for desktop-notification modes and clears it for 'sound' and 'off'", async () => {
    const desktopBadgeCalls: Array<{ count: number; image: string | null }> = [];
    (window as { goat2Desktop?: { platform: string; revealWindow: () => Promise<void>; setNotificationBadge: (p: { count: number; image: string | null }) => Promise<void> } }).goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async (payload) => { desktopBadgeCalls.push(payload); },
    };
    const badges: number[] = [];
    const stopBadge = watchNotificationBadge((count) => badges.push(count));
    await updateClientSettings({ notificationMode: "notifications" });
    mountThreadNotifications();
    await vi.waitFor(() => {
      expect(badges.at(-1) ?? 0).toBeGreaterThan(0);
    });
    const activeCount = badges.at(-1) ?? 0;
    expect(desktopBadgeCalls.at(-1)).toEqual({ count: activeCount, image: null });

    // Switching to "sound" clears badge to 0.
    await act(async () => {
      await v1Notifications.setMode("sound");
    });
    expect(badges.at(-1)).toBe(0);
    expect(desktopBadgeCalls.at(-1)).toEqual({ count: 0, image: null });

    // Switching to "notifications-and-sound" restores the inbox count.
    await act(async () => {
      await v1Notifications.setMode("notifications-and-sound");
    });
    await vi.waitFor(() => {
      expect(badges.at(-1)).toBe(activeCount);
    });
    expect(desktopBadgeCalls.at(-1)).toEqual({ count: activeCount, image: null });

    // Switching to "off" clears badge to 0 again.
    await act(async () => {
      await v1Notifications.setMode("off");
    });
    expect(badges.at(-1)).toBe(0);
    expect(desktopBadgeCalls.at(-1)).toEqual({ count: 0, image: null });

    stopBadge();
  });
});
