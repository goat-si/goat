// @vitest-environment jsdom
// Settings › Notifications 4-way alert style, sound presets, localization, persistence, and ThreadNotifications wiring.
import { act, createElement, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeHost } from "./host/fakeHost.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { HostClient } from "./host/client.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { UiStore } from "./ui-state/uiState.ts";
import { ThreadNotifications } from "./notifications/ThreadNotifications.tsx";
import { setNotificationBadge, watchNotificationBadge } from "./notifications/badge.ts";
import { notificationPrefs } from "./notifications/prefs.ts";
import { SOUND_PRESET_PROFILES, __resetSoundPresetAudioForTests } from "./notifications/soundPresets.ts";
import { NotificationSettingsScreen } from "./NotificationSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";
import { v1Notifications } from "./notifications.ts";
import { __resetClientSettingsForTests, getClientSettings, updateClientSettings } from "./hooks/useSettings.ts";
import * as threadNotificationsModule from "./threadNotifications.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const CLIENT_SETTINGS_KEY = "goat2:v1-client-settings";

interface MockNotificationClass {
  permission: NotificationPermission;
  requestPermission: ReturnType<typeof vi.fn<() => Promise<NotificationPermission>>>;
}

type ScreenProps = ComponentProps<typeof NotificationSettingsScreen>;

const BASE_HOST_NOTIFICATIONS = {
  quietHours: { enabled: false, start: "22:00", end: "08:00" },
  turnCompleteMode: "unfocused" as const,
  phoneOnlyWhenAway: true,
  awayAfterSecs: 60,
  heldEscalationSecs: 30,
  muteExemptNeedsYou: true,
};

let cleanup: (() => void) | null = null;
let mockNotification: MockNotificationClass;
let audioConstructed = 0;
let audioResumed = 0;

class FakeAudioContext {
  state = "running";
  destination = {};
  currentTime = 0;
  constructor() { audioConstructed += 1; }
  resume() { audioResumed += 1; return Promise.resolve(); }
  decodeAudioData() { return Promise.resolve({ duration: 0.5 }); }
  createBufferSource() { return { buffer: null, connect() {}, start() {} }; }
}

function setNotificationCtor(ctor: unknown) {
  Object.defineProperty(window, "Notification", { value: ctor, configurable: true, writable: true });
  Object.defineProperty(globalThis, "Notification", { value: ctor, configurable: true, writable: true });
}

function setDesktopBridge(bridge: Record<string, unknown> | undefined) {
  const win = window as unknown as { goat2Desktop?: unknown };
  if (bridge === undefined) delete win.goat2Desktop;
  else win.goat2Desktop = bridge;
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
  setNotificationCtor(MockNotification);
  Object.defineProperty(window, "isSecureContext", { value: true, configurable: true, writable: true });
  return MockNotification;
}

async function flushMicrotasks() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function renderSettings(overrides: Partial<ScreenProps> = {}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  let props: ScreenProps = {
    threadAlerts: "needs_you",
    onThreadAlertsChange: vi.fn(),
    botAlerts: "needs_you",
    onBotAlertsChange: vi.fn(),
    botAlertsStatus: null,
    botAlertsSaving: false,
    ...overrides,
  };
  const render = (next: ScreenProps) =>
    act(() => root.render(createElement(V1I18n, null, createElement(NotificationSettingsScreen, next))));
  render(props);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return {
    container,
    props,
    rerender: (patch: Partial<ScreenProps>) => {
      props = { ...props, ...patch };
      render(props);
    },
  };
}

async function openSelectMenu(container: HTMLElement, ariaLabel: string): Promise<HTMLElement[]> {
  const trigger = container.querySelector<HTMLElement>(`[aria-label="${ariaLabel}"]`);
  if (!trigger) throw new Error(`Missing select trigger "${ariaLabel}"`);
  await act(async () => trigger.click());
  await flushMicrotasks();
  const activeListbox = Array.from(document.querySelectorAll<HTMLElement>('[role="listbox"]'))
    .filter((lb) => !lb.hasAttribute("data-closed") && !lb.closest("[data-closed]") && !lb.closest("[hidden]"))
    .at(-1);
  return activeListbox
    ? Array.from(activeListbox.querySelectorAll<HTMLElement>('[role="option"]'))
    : Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).filter(
        (el) => !el.closest("[data-closed]") && !el.closest("[hidden]"),
      );
}

async function selectOption(container: HTMLElement, ariaLabel: string, label: string) {
  const options = await openSelectMenu(container, ariaLabel);
  const target = options.find((el) => el.textContent?.trim() === label);
  if (!target) throw new Error(`Option "${label}" not found among: ${options.map((o) => o.textContent).join(", ")}`);
  await act(async () => target.click());
  await flushMicrotasks();
}

const triggerText = (container: HTMLElement, ariaLabel: string) =>
  container.querySelector<HTMLElement>(`[aria-label="${ariaLabel}"]`)?.textContent?.trim();

const setV1Mode = (mode: Parameters<typeof v1Notifications.setMode>[0]) =>
  act(async () => { await v1Notifications.setMode(mode); });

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
  setDesktopBridge(undefined);
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false, media: "", onchange: null,
        addListener: () => {}, removeListener: () => {},
        addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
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
  __resetSoundPresetAudioForTests();
  notificationPrefs.reload();
  setDesktopBridge(undefined);
  document.body.innerHTML = "";
});

describe("NotificationSettingsScreen 4-way alert style, sound presets & persistence", () => {
  it("renders all four delivery modes with default 'Notification'", async () => {
    const { container } = renderSettings();
    expect(triggerText(container, "Alert style")).toBe("Notification");
    expect(v1Notifications.mode()).toBe("notifications");
    expect(notificationPrefs.mode()).toBe("notification");

    const options = await openSelectMenu(container, "Alert style");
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

    const transitions = [
      ["Sound", "sound", "sound", 0, true],
      ["Off", "off", "off", 0, false],
      ["Notification and sound", "notifications-and-sound", "both", 1, true],
      ["Notification", "notifications", "notification", 2, false],
    ] as const;

    for (const [label, v1Mode, prefMode, permCalls, unlocksAudio] of transitions) {
      const resumeBefore = audioResumed;
      await selectOption(container, "Alert style", label);
      expect(triggerText(container, "Alert style")).toBe(label);
      expect(v1Notifications.mode()).toBe(v1Mode);
      expect(notificationPrefs.mode()).toBe(prefMode);
      expect(mockNotification.requestPermission).toHaveBeenCalledTimes(permCalls);
      if (unlocksAudio) expect(audioResumed).toBeGreaterThan(resumeBefore);
      else expect(audioResumed).toBe(resumeBefore);
      expect(JSON.parse(localStorage.getItem(CLIENT_SETTINGS_KEY) ?? "{}")).toMatchObject({ notificationMode: v1Mode });

      // Simulate reload: clear memory cache and verify localStorage restores mode.
      act(() => {
        __resetClientSettingsForTests();
        notificationPrefs.reload();
      });
      expect(v1Notifications.mode()).toBe(v1Mode);
      expect(notificationPrefs.mode()).toBe(prefMode);
      expect(triggerText(container, "Alert style")).toBe(label);
    }

    expect(seenModes).toEqual(expect.arrayContaining(["sound", "off", "notifications-and-sound", "notifications"]));
    expect(audioConstructed).toBeGreaterThanOrEqual(1);
    unsubscribe();
  });

  it("refuses banner modes when permission is denied or context is insecure, while allowing Sound", async () => {
    installNotificationMock("denied");
    localStorage.setItem(CLIENT_SETTINGS_KEY, JSON.stringify({ notificationMode: "off" }));
    __resetClientSettingsForTests();

    const { container } = renderSettings();
    expect(v1Notifications.mode()).toBe("off");

    await selectOption(container, "Alert style", "Notification and sound");
    expect(v1Notifications.mode()).toBe("off");
    expect(container.textContent).toContain("Allow notifications in your browser or system settings.");

    // Sound succeeds without notification permission.
    await selectOption(container, "Alert style", "Sound");
    expect(v1Notifications.mode()).toBe("sound");
    expect(notificationPrefs.mode()).toBe("sound");
    expect(container.textContent).not.toContain("Allow notifications in your browser or system settings.");

    // Insecure context refuses banner mode too.
    Object.defineProperty(window, "isSecureContext", { value: false, configurable: true, writable: true });
    await selectOption(container, "Alert style", "Notification");
    expect(v1Notifications.mode()).toBe("sound");
    expect(container.textContent).toContain(
      "Notifications need a supported browser over HTTPS, or the desktop app. Sound only is still available.",
    );
  });

  it("persists completed and needs-input sound presets and previews non-none presets", async () => {
    const playSpy = vi.spyOn(threadNotificationsModule, "playNotificationSound").mockResolvedValue(undefined);
    const { container } = renderSettings();

    expect(triggerText(container, "Completed sound preset")).toBe("Chime");
    expect(triggerText(container, "Needs input sound preset")).toBe("Bell");

    await selectOption(container, "Completed sound preset", "Subtle");
    await selectOption(container, "Needs input sound preset", "Ping");
    expect(notificationPrefs.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });
    expect(triggerText(container, "Completed sound preset")).toBe("Subtle");
    expect(triggerText(container, "Needs input sound preset")).toBe("Ping");

    act(() => notificationPrefs.reload());
    expect(notificationPrefs.soundPresets()).toEqual({ completed: "subtle", needsInput: "ping" });

    const preview = (kind: string) => container.querySelector<HTMLButtonElement>(`[data-sound-preview="${kind}"]`);
    expect(preview("completed")?.disabled).toBe(false);
    expect(preview("needs-input")?.disabled).toBe(false);
    await act(async () => {
      preview("completed")?.click();
      preview("needs-input")?.click();
    });
    expect(playSpy).toHaveBeenCalledWith("completion", expect.any(Function));
    expect(playSpy).toHaveBeenCalledWith("input", expect.any(Function));

    // Selecting "None" disables Preview and suppresses playback.
    playSpy.mockClear();
    await selectOption(container, "Completed sound preset", "None");
    expect(notificationPrefs.soundPresets().completed).toBe("none");
    expect(preview("completed")?.disabled).toBe(true);
    await act(async () => preview("completed")?.click());
    expect(playSpy).not.toHaveBeenCalled();
  });

  it("synthesizes distinct Web Audio frequencies when previewing each audible preset and keeps prefs.mode in sync with clientSettings", async () => {
    let scheduledFrequencies: number[] = [];
    class OscillatorAudioContext extends FakeAudioContext {
      createOscillator() {
        return {
          type: "sine" as OscillatorType,
          frequency: { setValueAtTime: (freq: number) => scheduledFrequencies.push(freq) },
          connect: vi.fn(), start: vi.fn(), stop: vi.fn(),
        };
      }
      createGain() {
        return { gain: { setValueAtTime: vi.fn(), exponentialRampToValueAtTime: vi.fn() }, connect: vi.fn() };
      }
    }

    vi.stubGlobal("AudioContext", OscillatorAudioContext);
    __resetSoundPresetAudioForTests();

    const { container } = renderSettings();
    const clickPreview = async (kind: string, expectDisabled = false) => {
      scheduledFrequencies = [];
      const btn = container.querySelector<HTMLButtonElement>(`[data-sound-preview="${kind}"]`);
      expect(btn?.disabled).toBe(expectDisabled);
      await act(async () => btn?.click());
    };

    // Default "Chime" delegates to bundled MP3 fallback (zero oscillators).
    await selectOption(container, "Completed sound preset", "Chime");
    await clickPreview("completed");
    expect(scheduledFrequencies).toEqual([]);

    const seenCompleted = new Set<string>();
    for (const [presetId, label] of [["subtle", "Subtle"], ["bell", "Bell"], ["ping", "Ping"]] as const) {
      await selectOption(container, "Completed sound preset", label);
      await clickPreview("completed");
      expect(scheduledFrequencies).toEqual(SOUND_PRESET_PROFILES[presetId].completion.map((step) => step.frequencyHz));
      seenCompleted.add(scheduledFrequencies.join(","));
    }
    expect(seenCompleted.size).toBe(3);

    await selectOption(container, "Needs input sound preset", "None");
    await clickPreview("needs-input", true);
    expect(scheduledFrequencies).toEqual([]);

    await setV1Mode("sound");
    expect(notificationPrefs.mode()).toBe("sound");
    expect(triggerText(container, "Alert style")).toBe("Sound");

    await act(async () => notificationPrefs.setMode("off"));
    expect(v1Notifications.mode()).toBe("off");
    expect(triggerText(container, "Alert style")).toBe("Off");
  });

  it("renders all NotificationSettingsScreen copy in Korean when locale switches to ko", async () => {
    installNotificationMock("default");
    const { container } = renderSettings();
    for (const text of ["Alert style", "Completed sound", "Needs input sound", "Allow notifications", "Thread alerts", "Bot alerts"]) {
      expect(container.textContent).toContain(text);
    }

    await act(async () => setWebLocaleForTest("ko"));
    for (const text of ["알림 방식", "완료 소리", "입력 필요 소리", "미리 듣기", "알림 허용", "스레드 알림 범위", "봇 알림", "이 컴퓨터"]) {
      expect(container.textContent).toContain(text);
    }
    expect(triggerText(container, "알림 방식")).toBe("알림");
    expect(triggerText(container, "완료 소리 프리셋")).toBe("차임");
    expect(triggerText(container, "입력 필요 소리 프리셋")).toBe("벨");
  });

  it("updates Allow notifications row visibility as mode switches and permission changes on window focus", async () => {
    installNotificationMock("default");
    const { container } = renderSettings({ botAlerts: "needs_you" });
    expect(container.querySelector("#allow-notifications")).not.toBeNull();

    // Switching to "Sound" hides the thread Allow notifications row, revealing BotAlertRow's permission button.
    await selectOption(container, "Alert style", "Sound");
    expect(container.querySelector("#allow-notifications")).toBeNull();
    expect(container.textContent).toContain("Allow notifications");

    mockNotification.permission = "granted";
    await act(async () => { window.dispatchEvent(new Event("focus")); });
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

    expect(await updateClientSettings({ notificationMode: "bogus" as never })).toBe(false);
    expect(getClientSettings().notificationMode).toBe("notifications");

    const setItemSpy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("QuotaExceededError");
    });
    const listener = vi.fn();
    const unsubscribe = v1Notifications.subscribe(listener);
    expect(await updateClientSettings({ notificationMode: "sound" })).toBe(false);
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
    vi.spyOn(threadNotificationsModule, "unlockNotificationAudio").mockImplementation(() => {});
    const kitUnlockSpy = vi.spyOn(v1Notifications, "unlockAudio").mockImplementation(() => {});

    await updateClientSettings({ notificationMode: "notifications" });
    mountThreadNotifications();
    await flushMicrotasks();
    document.dispatchEvent(new Event("pointerdown"));
    document.dispatchEvent(new Event("keydown"));
    expect(kitUnlockSpy).not.toHaveBeenCalled();

    // Browser "sound": unlocks on gestures, not immediately.
    await setV1Mode("sound");
    expect(kitUnlockSpy).toHaveBeenCalledTimes(0);
    document.dispatchEvent(new Event("pointerdown"));
    expect(kitUnlockSpy).toHaveBeenCalledTimes(1);
    document.dispatchEvent(new Event("keydown"));
    expect(kitUnlockSpy).toHaveBeenCalledTimes(2);

    // "off": removes gesture listeners.
    await setV1Mode("off");
    document.dispatchEvent(new Event("pointerdown"));
    expect(kitUnlockSpy).toHaveBeenCalledTimes(2);

    // Desktop app unlocks immediately on "notifications-and-sound".
    setDesktopBridge({ platform: "darwin", revealWindow: async () => {}, setNotificationBadge: async () => {} });
    await setV1Mode("notifications-and-sound");
    expect(kitUnlockSpy).toHaveBeenCalledTimes(3);
  });

  it("shows dock badge only for desktop-notification modes and clears it for 'sound' and 'off'", async () => {
    const desktopBadgeCalls: Array<{ count: number; image: string | null }> = [];
    setDesktopBridge({
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async (payload: { count: number; image: string | null }) => desktopBadgeCalls.push(payload),
    });
    const badges: number[] = [];
    const stopBadge = watchNotificationBadge((count) => badges.push(count));
    await updateClientSettings({ notificationMode: "notifications" });
    mountThreadNotifications();
    await vi.waitFor(() => expect(badges.at(-1) ?? 0).toBeGreaterThan(0));
    const activeCount = badges.at(-1) ?? 0;
    expect(desktopBadgeCalls.at(-1)).toEqual({ count: activeCount, image: null });

    for (const [mode, expectedCount] of [
      ["sound", 0],
      ["notifications-and-sound", activeCount],
      ["off", 0],
    ] as const) {
      await setV1Mode(mode);
      await vi.waitFor(() => expect(badges.at(-1)).toBe(expectedCount));
      expect(desktopBadgeCalls.at(-1)).toEqual({ count: expectedCount, image: null });
    }
    stopBadge();
  });

  it("renders and updates the host Delivery & quiet hours section when hostNotifications props are provided", async () => {
    const onHostChange = vi.fn();
    const { container, rerender } = renderSettings({
      hostNotifications: BASE_HOST_NOTIFICATIONS,
      onHostNotificationsChange: onHostChange,
      hostNotificationsSaving: false,
      hostNotificationsStatus: null,
    });
    expect(container.querySelector("#host-delivery-quiet-hours")).not.toBeNull();
    expect(container.querySelector("#quiet-hours-exempt-needs-you")).toBeNull();

    const quietSwitch = container.querySelector<HTMLElement>('[aria-label="Quiet hours"]');
    expect(quietSwitch).not.toBeNull();
    await act(async () => quietSwitch!.click());
    expect(onHostChange).toHaveBeenCalledWith(
      expect.objectContaining({ quietHours: expect.objectContaining({ enabled: true, start: "22:00", end: "08:00" }) }),
    );

    rerender({ hostNotifications: { ...BASE_HOST_NOTIFICATIONS, quietHours: { enabled: true, start: "22:00", end: "08:00" } } });
    expect(container.querySelector<HTMLInputElement>('[aria-label="Start"]')?.value).toBe("22:00");
    expect(container.querySelector<HTMLInputElement>('[aria-label="End"]')?.value).toBe("08:00");
    expect(container.querySelector("#quiet-hours-exempt-needs-you")).not.toBeNull();

    await selectOption(container, "Finished turns notification policy", "Always");
    expect(onHostChange).toHaveBeenLastCalledWith(expect.objectContaining({ turnCompleteMode: "always" }));

    // Older host without phoneDelivery follows phoneOnlyWhenAway; a choice writes both members.
    const away = container.querySelector<HTMLElement>('[aria-label="Only notify my phone when I\'m away"]')!;
    expect(container.querySelector("#held-escalation-delay")).not.toBeNull();
    await act(async () => away.click());
    expect(onHostChange).toHaveBeenLastCalledWith(expect.objectContaining({ phoneDelivery: "always", phoneOnlyWhenAway: false }));

    rerender({ hostNotifications: { ...BASE_HOST_NOTIFICATIONS, phoneOnlyWhenAway: false } });
    expect(container.querySelector("#held-escalation-delay")).toBeNull();
    expect(container.textContent).toContain("Your phone gets alerts even while your computer is on or in use.");

    const hidePreviewsSwitch = container.querySelector<HTMLElement>('[aria-label="Hide notification previews"]');
    expect(hidePreviewsSwitch).not.toBeNull();
    await act(async () => hidePreviewsSwitch!.click());
    expect(onHostChange).toHaveBeenLastCalledWith(expect.objectContaining({ hidePreviews: true }));
  });

  it("shows Agents as All agents by default and saves Only my agents next to the other delivery settings", async () => {
    const onHostChange = vi.fn();
    const settings = {
      ...BASE_HOST_NOTIFICATIONS,
      quietHours: { enabled: true, start: "23:00", end: "07:00" },
      turnCompleteMode: "always" as const,
      hidePreviews: true,
    };
    const { container, rerender } = renderSettings({
      hostNotifications: settings,
      onHostNotificationsChange: onHostChange,
      hostNotificationsSaving: false,
      hostNotificationsStatus: null,
    });
    const row = () => container.querySelector<HTMLElement>("#agent-notification-scope")!;
    expect(row().textContent).toContain("All agents");

    await selectOption(container, "Agents", "Only my agents");
    expect(onHostChange).toHaveBeenLastCalledWith({ ...settings, agentScope: "owned_agents_only" });

    rerender({ hostNotifications: { ...settings, agentScope: "owned_agents_only" } });
    expect(row().querySelector('[role="combobox"]')?.textContent).toContain("Only my agents");

    await selectOption(container, "Agents", "All agents");
    expect(onHostChange).toHaveBeenLastCalledWith({ ...settings, agentScope: "all_agents" });
  });
});

describe("Settings › Notifications › Send test notification", () => {
  function captureNotifications(permission: NotificationPermission) {
    const Base = installNotificationMock(permission);
    const shown: Array<{ title: string; options: NotificationOptions | undefined; target: EventTarget }> = [];
    class Capturing extends Base {
      constructor(title: string, options?: NotificationOptions) {
        super();
        shown.push({ title, options, target: this });
      }
    }
    setNotificationCtor(Capturing);
    return { shown, requestPermission: Base.requestPermission };
  }

  const testButton = (container: HTMLElement) => container.querySelector<HTMLButtonElement>("#test-notification button");

  it("shows one notification through the system, and a click brings GOAT forward", async () => {
    const { shown } = captureNotifications("granted");
    const revealWindow = vi.fn(async () => undefined);
    setDesktopBridge({ platform: "linux", revealWindow });
    const focus = vi.spyOn(window, "focus").mockImplementation(() => undefined);
    const { container } = renderSettings();
    const button = testButton(container);
    expect(button?.textContent).toBe("Send test notification");
    await act(async () => button?.click());
    await flushMicrotasks();
    expect(shown).toHaveLength(1);
    expect(shown[0]?.title).toBe("GOAT test notification");
    expect(shown[0]?.options?.body).toBe("Alerts from GOAT will look like this.");
    expect(container.textContent).toContain("Test notification sent. If nothing appeared");
    await act(async () => shown[0]?.target.dispatchEvent(new Event("click")));
    expect(focus).toHaveBeenCalled();
    expect(revealWindow).toHaveBeenCalledTimes(1);
  });

  it("asks for permission first when the browser never asked, and shows nothing when the person declines", async () => {
    const { shown, requestPermission } = captureNotifications("default");
    requestPermission.mockImplementation(async () => "denied");
    const { container } = renderSettings();
    await act(async () => testButton(container)?.click());
    await flushMicrotasks();
    expect(requestPermission).toHaveBeenCalledTimes(1);
    expect(shown).toHaveLength(0);
    expect(container.querySelector("#test-notification")?.textContent).toContain(
      "Allow notifications in your browser or system settings.",
    );
  });

  it("is not offered where the browser cannot show notifications", async () => {
    captureNotifications("granted");
    Object.defineProperty(window, "isSecureContext", { value: false, configurable: true, writable: true });
    const { container } = renderSettings();
    expect(container.querySelector("#test-notification")).toBeNull();
  });
});
