// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  DesktopSnapShotCaptureResult,
  DesktopSnapShotSettingsPatch,
  DesktopSnapShotState,
  Goat2DesktopBridge,
} from "../env.d.ts";
import {
  BROWSER_SNAPSHOT_UNSUPPORTED_REASON,
  NON_MAC_SNAPSHOT_UNSUPPORTED_REASON,
  resetSnapShotStoreForTest,
} from "../desktop/snapShot.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { SnapShotSettingsMain } from "./SnapShotSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function setSelectValue(select: HTMLSelectElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")?.set;
  setter?.call(select, value);
  select.dispatchEvent(new Event("change", { bubbles: true }));
}

function makeState(overrides: Partial<DesktopSnapShotState> = {}): DesktopSnapShotState {
  return {
    supported: true,
    platform: "darwin",
    unsupportedReason: null,
    screenRecordingStatus: "granted",
    accessibilityGranted: true,
    shortcutRegistered: true,
    shortcutError: null,
    capturing: false,
    settings: {
      enabled: true,
      shortcut: "CommandOrControl+Shift+2",
      includeAccessibility: true,
      defaultMode: "interactive",
      playSound: true,
    },
    ...overrides,
  };
}

function installDesktopBridge(
  initialState: DesktopSnapShotState,
  overrides: Partial<Goat2DesktopBridge> = {},
) {
  let current = initialState;
  const getSnapShotState = vi.fn(async () => current);
  const updateSnapShotSettings = vi.fn(async (patch: DesktopSnapShotSettingsPatch) => {
    current = {
      ...current,
      settings: {
        ...current.settings,
        ...patch,
      },
    };
    return current;
  });
  const captureMacSnapShot = vi.fn<NonNullable<Goat2DesktopBridge["captureMacSnapShot"]>>(
    async (): Promise<DesktopSnapShotCaptureResult> => ({
      ok: true,
      mimeType: "image/png",
      mode: current.settings.defaultMode,
      byteLength: 2048,
      base64: "iVBORw0KGgo=",
      context: {
        appName: "Ghostty",
        windowTitle: "zsh — goat2",
        capturedAt: "2026-12-02T14:30:00.000Z",
      },
    }),
  );
  const openPermissionGuide = vi.fn(async () => true);

  const bridge: Goat2DesktopBridge = {
    platform: initialState.platform,
    revealWindow: vi.fn(async () => undefined),
    setNotificationBadge: vi.fn(async () => undefined),
    getSnapShotState,
    updateSnapShotSettings,
    captureMacSnapShot,
    openPermissionGuide,
    ...overrides,
  };
  window.goat2Desktop = bridge;

  return {
    getSnapShotState: bridge.getSnapShotState,
    updateSnapShotSettings: bridge.updateSnapShotSettings,
    captureMacSnapShot: bridge.captureMacSnapShot,
    openPermissionGuide: bridge.openPermissionGuide,
  };
}

beforeEach(() => {
  document.body.innerHTML = "";
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetSnapShotStoreForTest();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetSnapShotStoreForTest();
  vi.restoreAllMocks();
});

describe("SnapShotSettingsMain", () => {
  it("switches the page to the ko catalog while mounted", async () => {
    installDesktopBridge(makeState());
    const host = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();
    expect(host.querySelector("h1")?.textContent).toBe("SnapShots");
    try {
      await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
      expect(host.querySelector("h1")?.textContent).toBe("스냅샷");
      expect(host.querySelector("[data-snapshot-status-badge]")?.textContent).toContain("준비됨");
      expect(host.querySelector("[data-snapshot-shortcut-status]")?.textContent).toContain("등록됨");
      expect(host.textContent).toContain("테스트 스냅샷 찍기");
    } finally {
      await act(async () => { setWebLocaleForTest(null); });
    }
  });

  it("renders Ready status, permissions, shortcut, and zero native title attributes on macOS", async () => {
    installDesktopBridge(makeState());
    const host = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector('[data-settings-page="snap-shot"]')).not.toBeNull();
    expect(host.querySelectorAll("[title]").length).toBe(0);
    expect(host.querySelector("[data-snapshot-status-badge]")?.textContent).toContain("Ready");
    expect(host.querySelector("[data-snapshot-screen-recording-status]")?.textContent).toContain(
      "Granted",
    );
    expect(host.querySelector("[data-snapshot-accessibility-status]")?.textContent).toContain(
      "Granted",
    );
    expect(host.querySelector("[data-snapshot-shortcut-status]")?.textContent).toContain(
      "Registered",
    );
    expect(host.textContent).toContain("⌘⇧2");
  });

  it("shows Permission needed on macOS when Screen Recording is denied and opens Screen Recording Settings", async () => {
    const mocks = installDesktopBridge(
      makeState({
        screenRecordingStatus: "denied",
        accessibilityGranted: false,
      }),
    );
    const host = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector("[data-snapshot-status-badge]")?.textContent).toContain(
      "Permission needed",
    );
    expect(host.querySelector("[data-snapshot-screen-recording-status]")?.textContent).toContain(
      "Denied",
    );

    const openBtn = host.querySelector<HTMLButtonElement>("[data-snapshot-open-screen-recording]")!;
    expect(openBtn).not.toBeNull();
    await act(async () => {
      openBtn.click();
      await Promise.resolve();
    });
    // SnapShot's grantee is GOAT 2 itself, never the Computer Use helper.
    expect(mocks.openPermissionGuide).toHaveBeenCalledWith("screen-recording", { self: true });
  });

  it("renders honest non-macOS and browser fallback messages without fake-active toggles", async () => {
    // 1. Browser fallback
    const browserHost = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();
    expect(browserHost.querySelector("[data-snapshot-status-badge]")?.textContent).toContain(
      "Desktop required",
    );
    expect(browserHost.querySelector("[data-snapshot-unsupported-notice]")?.textContent).toContain(
      BROWSER_SNAPSHOT_UNSUPPORTED_REASON,
    );
    expect(browserHost.querySelector("[data-snapshot-config-card]")).toBeNull();
    cleanup?.();
    cleanup = null;
    resetSnapShotStoreForTest();

    // 2. Linux desktop fallback
    installDesktopBridge(
      makeState({
        supported: false,
        platform: "linux",
        unsupportedReason: null,
      }),
    );
    const linuxHost = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();
    expect(linuxHost.querySelector("[data-snapshot-status-badge]")?.textContent).toContain(
      "macOS only",
    );
    expect(linuxHost.querySelector("[data-snapshot-unsupported-notice]")?.textContent).toContain(
      NON_MAC_SNAPSHOT_UNSUPPORTED_REASON,
    );
    expect(linuxHost.querySelector("[data-snapshot-config-card]")).toBeNull();
  });

  it("toggles enabled, accessibility, playSound, and updates default capture mode", async () => {
    const mocks = installDesktopBridge(makeState());
    const host = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();

    const enabledToggle = host.querySelector<HTMLButtonElement>("[data-snapshot-enabled-toggle]")!;
    await act(async () => {
      enabledToggle.click();
      await Promise.resolve();
    });
    expect(mocks.updateSnapShotSettings).toHaveBeenCalledWith({ enabled: false });
    expect(enabledToggle.getAttribute("aria-checked")).toBe("false");

    const accToggle = host.querySelector<HTMLButtonElement>("[data-snapshot-accessibility-toggle]")!;
    await act(async () => {
      accToggle.click();
      await Promise.resolve();
    });
    expect(mocks.updateSnapShotSettings).toHaveBeenCalledWith({ includeAccessibility: false });

    const soundToggle = host.querySelector<HTMLButtonElement>("[data-snapshot-sound-toggle]")!;
    await act(async () => {
      soundToggle.click();
      await Promise.resolve();
    });
    expect(mocks.updateSnapShotSettings).toHaveBeenCalledWith({ playSound: false });

    const modeSelect = host.querySelector<HTMLSelectElement>("[data-snapshot-mode-select]")!;
    await act(async () => {
      setSelectValue(modeSelect, "window");
      await Promise.resolve();
    });
    expect(mocks.updateSnapShotSettings).toHaveBeenCalledWith({ defaultMode: "window" });
    expect(modeSelect.value).toBe("window");
  });

  it("validates custom shortcuts inline (rejects Esc), applies valid presets, and surfaces backend shortcutError", async () => {
    const mocks = installDesktopBridge(makeState(), {
      updateSnapShotSettings: vi.fn(async (patch: DesktopSnapShotSettingsPatch) => {
        if (patch.shortcut === "CommandOrControl+Shift+9") {
          return makeState({
            shortcutRegistered: false,
            shortcutError: "Shortcut is already registered by another app.",
            settings: {
              ...makeState().settings,
              shortcut: patch.shortcut,
            },
          });
        }
        return makeState({
          settings: {
            ...makeState().settings,
            ...patch,
          },
        });
      }),
    });

    const host = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();

    const input = host.querySelector<HTMLInputElement>("[data-snapshot-shortcut-input]")!;
    const applyBtn = host.querySelector<HTMLButtonElement>("[data-snapshot-shortcut-apply]")!;

    // Invalid Esc shortcut caught inline before IPC
    act(() => {
      setInputValue(input, "Esc");
    });
    await act(async () => {
      applyBtn.click();
      await Promise.resolve();
    });
    expect(host.querySelector("[data-snapshot-shortcut-error]")?.textContent).toContain("Escape");
    expect(mocks.updateSnapShotSettings).not.toHaveBeenCalled();

    // Reserved macOS system shortcuts (e.g., Command+Space, Command+Shift+Q) caught inline before IPC
    for (const reserved of ["Command+Space", "Command+Shift+Q", "Command+Control+Shift+4"]) {
      act(() => {
        setInputValue(input, reserved);
      });
      await act(async () => {
        applyBtn.click();
        await Promise.resolve();
      });
      expect(host.querySelector("[data-snapshot-shortcut-error]")).not.toBeNull();
    }
    expect(mocks.updateSnapShotSettings).not.toHaveBeenCalled();

    // Backend registration conflict surfaced inline
    act(() => {
      setInputValue(input, "CommandOrControl+Shift+9");
    });
    await act(async () => {
      applyBtn.click();
      await Promise.resolve();
    });
    expect(mocks.updateSnapShotSettings).toHaveBeenCalledWith({
      shortcut: "CommandOrControl+Shift+9",
    });
    expect(host.querySelector("[data-snapshot-shortcut-error]")?.textContent).toContain(
      "already registered",
    );

    // Preset button applies cleanly and clears conflict
    const presetBtn = host.querySelector<HTMLButtonElement>(
      '[data-snapshot-shortcut-preset="CommandOrControl+Alt+S"]',
    )!;
    await act(async () => {
      presetBtn.click();
      await Promise.resolve();
    });
    expect(mocks.updateSnapShotSettings).toHaveBeenCalledWith({
      shortcut: "CommandOrControl+Alt+S",
    });
    expect(host.querySelector("[data-snapshot-shortcut-error]")).toBeNull();
  });

  it("runs Test Capture and renders captured filename, size, and active-window context", async () => {
    const mocks = installDesktopBridge(makeState());
    const host = render(createElement(SnapShotSettingsMain));
    await flushMicrotasks();

    const captureBtn = host.querySelector<HTMLButtonElement>("[data-snapshot-test-capture]")!;
    await act(async () => {
      captureBtn.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mocks.captureMacSnapShot).toHaveBeenCalledWith({
      mode: "interactive",
      includeContext: false,
    });
    expect(host.querySelector("[data-snapshot-feedback]")?.textContent).toContain("Ghostty");
    const lastCaptureBox = host.querySelector("[data-snapshot-last-capture]");
    expect(lastCaptureBox?.textContent).toContain("snapshot-ghostty-20261202-143000.png");
    expect(lastCaptureBox?.textContent).toContain("2.0 KB");
    expect(lastCaptureBox?.textContent).toContain("zsh — goat2");
  });
});
