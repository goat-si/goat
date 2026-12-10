// @vitest-environment jsdom
// Settings › Notifications › System notifications (N-3): the desktop's OS answer, its states and the settings button.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { notificationPrefs } from "../../../notifications/prefs.ts";
import { parseOsNotificationStatus } from "../../../notifications/osNotificationStatus.ts";
import { NotificationSettingsScreen } from "./NotificationSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";
import { __resetClientSettingsForTests } from "../hooks/useSettings.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type Bridge = { getNotificationStatus: () => Promise<unknown>; openNotificationSettings: () => Promise<boolean> };
let cleanup: (() => void) | null = null;

function install(bridge: Partial<Bridge> | null) {
  const target = window as { goat2Desktop?: unknown };
  if (bridge === null) delete target.goat2Desktop;
  else target.goat2Desktop = { platform: "darwin", revealWindow: async () => {}, setNotificationBadge: async () => {}, ...bridge };
}

async function render() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const props = { threadAlerts: "needs_you" as const, onThreadAlertsChange: vi.fn(), botAlerts: "needs_you" as const, onBotAlertsChange: vi.fn(), botAlertsStatus: null, botAlertsSaving: false };
  await act(async () => {
    root.render(createElement(V1I18n, null, createElement(NotificationSettingsScreen, props)));
  });
  await act(async () => {
    await Promise.resolve();
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

const row = (container: HTMLElement) => container.querySelector<HTMLElement>("[data-os-notification-state]");
const button = (container: HTMLElement) =>
  Array.from(row(container)?.querySelectorAll("button") ?? []).find((b) => b.textContent === "Open notification settings");

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest("en");
  __resetClientSettingsForTests();
  notificationPrefs.reload();
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", { writable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  install(null);
  vi.unstubAllGlobals();
  setWebLocaleForTest(null);
  __resetClientSettingsForTests();
});

describe("System notifications row", () => {
  it("is absent in a browser or an older desktop without the bridge", async () => {
    install(null);
    expect(row(await render())).toBeNull();
    cleanup?.();
    install({});
    expect(row(await render())).toBeNull();
  });

  it("shows what the OS allows and never shows Electron's own answer as the OS's", async () => {
    install({ getNotificationStatus: async () => ({ state: "unknown", reason: "os-unreadable", canOpenSettings: true }), openNotificationSettings: async () => true });
    const container = await render();
    expect(row(container)?.dataset.osNotificationState).toBe("unknown");
    expect(container.textContent).toContain("Your system does not let GOAT read this setting.");
    expect(row(container)?.textContent).toContain("Check settings");
    expect(row(container)?.textContent).not.toContain("Allowed");
  });

  it.each([
    [{ state: "granted", reason: null, canOpenSettings: true }, "Allowed", "Your system allows notifications from GOAT."],
    [{ state: "denied", reason: "system-off", canOpenSettings: true }, "Off", "turned off for all apps"],
    [{ state: "denied", reason: "app-off", canOpenSettings: true }, "Off", "Notifications from GOAT are turned off"],
    [{ state: "muted", reason: "do-not-disturb", canOpenSettings: true }, "Do Not Disturb", "Do Not Disturb is on"],
    [{ state: "unavailable", reason: "no-server", canOpenSettings: true }, "Unavailable", "No notification service is running"],
  ])("labels %o", async (status, label, description) => {
    install({ getNotificationStatus: async () => status, openNotificationSettings: async () => true });
    const container = await render();
    expect(row(container)?.dataset.osNotificationState).toBe(status.state);
    expect(row(container)?.textContent).toContain(label);
    expect(container.textContent).toContain(description);
  });

  it("hides the button where nothing can be opened and says when reading failed", async () => {
    install({ getNotificationStatus: async () => ({ state: "unavailable", reason: "unsupported", canOpenSettings: false }), openNotificationSettings: async () => true });
    const unsupported = await render();
    expect(button(unsupported)).toBeUndefined();
    expect(unsupported.textContent).toContain("This system cannot show notifications from GOAT.");
    cleanup?.();
    install({ getNotificationStatus: async () => ({ state: "granted" }), openNotificationSettings: async () => true });
    const malformed = await render();
    expect(row(malformed)?.dataset.osNotificationState).toBe("failed");
    expect(malformed.textContent).toContain("GOAT could not read your system's notification setting.");
    expect(button(malformed)).toBeDefined();
  });

  it("opens the OS settings, reports a refusal and reads the status again when the window regains focus", async () => {
    const statuses = [{ state: "denied", reason: "app-off", canOpenSettings: true }, { state: "granted", reason: null, canOpenSettings: true }];
    const getNotificationStatus = vi.fn(async () => statuses.shift() ?? null);
    const openNotificationSettings = vi.fn(async () => false);
    install({ getNotificationStatus, openNotificationSettings });
    const container = await render();
    expect(row(container)?.dataset.osNotificationState).toBe("denied");
    await act(async () => {
      button(container)?.click();
    });
    expect(openNotificationSettings).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Could not open your system's notification settings.");
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(getNotificationStatus).toHaveBeenCalledTimes(2);
    expect(row(container)?.dataset.osNotificationState).toBe("granted");
  });
});

describe("parseOsNotificationStatus", () => {
  it("accepts only the desktop's shape", () => {
    expect(parseOsNotificationStatus({ state: "muted", reason: "do-not-disturb", canOpenSettings: true })).toEqual({ state: "muted", reason: "do-not-disturb", canOpenSettings: true });
    for (const bad of [null, "granted", { state: "granted", reason: null }, { state: "yes", reason: null, canOpenSettings: true }, { state: "denied", reason: "nope", canOpenSettings: true }]) {
      expect(parseOsNotificationStatus(bad)).toBeNull();
    }
  });
});
