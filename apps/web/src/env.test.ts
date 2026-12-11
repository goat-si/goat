// @vitest-environment jsdom
import { EnvironmentId, type ResolvedKeybindingRule } from "@goat2/contracts";
import { act, createElement, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Goat2DesktopBridge } from "./env.d.ts";

const ENV_ID = EnvironmentId.make("local");
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const MOD_T_SHORTCUT = {
  key: "t",
  metaKey: false,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  modKey: true,
} as const;

const DESKTOP_ONLY_RULE: ResolvedKeybindingRule = {
  command: "rightPanel.new",
  shortcut: MOD_T_SHORTCUT,
  whenAst: { type: "identifier", name: "isDesktop" },
};

const WEB_ONLY_RULE: ResolvedKeybindingRule = {
  command: "rightPanel.new",
  shortcut: MOD_T_SHORTCUT,
  whenAst: { type: "identifier", name: "isWeb" },
};

const UNCONDITIONAL_NEW_RULE: ResolvedKeybindingRule = {
  command: "rightPanel.new",
  shortcut: MOD_T_SHORTCUT,
};

const stubGoat2Desktop = (overrides: Partial<Goat2DesktopBridge> = {}): Goat2DesktopBridge => ({
  platform: "darwin",
  revealWindow: async () => undefined,
  setNotificationBadge: async () => undefined,
  ...overrides,
});

function clearDesktopGlobals(): void {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  delete (window as { desktopBridge?: unknown }).desktopBridge;
}

describe("FA-P0-2: v1 env desktop detection and consumers", () => {
  const originalPlatformDescriptor = Object.getOwnPropertyDescriptor(navigator, "platform");

  beforeEach(() => {
    clearDesktopGlobals();
    vi.resetModules();
  });

  afterEach(() => {
    clearDesktopGlobals();
    vi.restoreAllMocks();
    if (originalPlatformDescriptor) {
      Object.defineProperty(navigator, "platform", originalPlatformDescriptor);
    }
  });

  it("detects GOAT 2 Desktop preload (window.goat2Desktop), legacy desktopBridge, and web-only mode", async () => {
    // 1. Plain browser web mode (neither preload present)
    let envMod = await import("./electronEnv");
    expect(envMod.isElectron).toBe(false);
    expect(envMod.isElectronRenderer()).toBe(false);

    // 2. GOAT 2 Desktop preload (window.goat2Desktop present)
    window.goat2Desktop = stubGoat2Desktop();
    vi.resetModules();
    envMod = await import("./electronEnv");
    expect(envMod.isElectron).toBe(true);
    expect(envMod.isElectronRenderer()).toBe(true);

    // 3. Legacy v1 preload (window.desktopBridge present)
    clearDesktopGlobals();
    (window as { desktopBridge?: unknown }).desktopBridge = {};
    vi.resetModules();
    envMod = await import("./electronEnv");
    expect(envMod.isElectron).toBe(true);
    expect(envMod.isElectronRenderer()).toBe(true);
  });

  it("wires openEnvironmentUrl isDesktopRenderer dynamically and opens external links safely", async () => {
    const openSpy = vi.spyOn(window, "open").mockImplementation(() => null);
    const { readEnvironmentMediaConnection, openEnvironmentUrlExternally } = await import(
      "./browser/openEnvironmentUrl"
    );

    expect(readEnvironmentMediaConnection(ENV_ID).isDesktopRenderer).toBe(false);

    window.goat2Desktop = stubGoat2Desktop();
    expect(readEnvironmentMediaConnection(ENV_ID).isDesktopRenderer).toBe(true);

    await openEnvironmentUrlExternally(ENV_ID, "https://example.com/docs");
    expect(openSpy).toHaveBeenCalledWith("https://example.com/docs", "_blank", "noopener,noreferrer");

    clearDesktopGlobals();
    expect(readEnvironmentMediaConnection(ENV_ID).isDesktopRenderer).toBe(false);
  });

  it("propagates isDesktop/isWeb context into keybindings, titlebar height, and markdown external links", async () => {
    Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });
    const keyEvent = { key: "t", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false };

    // Web-only mode
    {
      const { resolveShortcutCommand } = await import("./keybindings");
      const { useNativeTitlebarHeight } = await import("./lib/windowControlsOverlay");
      const { markdownLinkNeedsExternalBridge } = await import(
        "./components/chat/markdownSystemBrowserLink"
      );

      expect(resolveShortcutCommand(keyEvent, [DESKTOP_ONLY_RULE])).toBeNull();
      expect(resolveShortcutCommand(keyEvent, [WEB_ONLY_RULE])).toBe("rightPanel.new");
      expect(markdownLinkNeedsExternalBridge(null, "https://example.com", true)).toBe(false);
      expect(markdownLinkNeedsExternalBridge(null, "vscode://file/tmp/a.ts", false)).toBe(false);

      let measuredHeight = -1;
      function Probe() {
        measuredHeight = useNativeTitlebarHeight();
        return null;
      }
      const host = document.createElement("div");
      const root = createRoot(host);
      await act(async () => {
        root.render(createElement(Probe));
      });
      expect(measuredHeight).toBe(0);
      await act(async () => root.unmount());
    }

    // GOAT 2 Desktop Electron mode
    window.goat2Desktop = stubGoat2Desktop();
    vi.resetModules();
    {
      const { resolveShortcutCommand } = await import("./keybindings");
      const { useNativeTitlebarHeight } = await import("./lib/windowControlsOverlay");
      const { markdownLinkNeedsExternalBridge } = await import(
        "./components/chat/markdownSystemBrowserLink"
      );

      expect(resolveShortcutCommand(keyEvent, [DESKTOP_ONLY_RULE])).toBe("rightPanel.new");
      expect(resolveShortcutCommand(keyEvent, [WEB_ONLY_RULE])).toBeNull();
      expect(markdownLinkNeedsExternalBridge(null, "https://example.com", true)).toBe(true);
      expect(markdownLinkNeedsExternalBridge(null, "vscode://file/tmp/a.ts", false)).toBe(true);

      let measuredHeight = -1;
      function Probe() {
        measuredHeight = useNativeTitlebarHeight();
        return null;
      }
      const host = document.createElement("div");
      const root = createRoot(host);
      await act(async () => {
        root.render(createElement(Probe));
      });
      expect(measuredHeight).toBe(52);
      await act(async () => root.unmount());
    }
  });

  it("handles useRightPanelNewShortcut cleanly in desktop (goat2Desktop + partial desktopBridge) and web modes", async () => {
    let emitMenuAction: ((action: string) => void) | null = null;
    const unsubscribeSpy = vi.fn();
    window.goat2Desktop = stubGoat2Desktop({
      onMenuAction: (listener) => {
        emitMenuAction = listener;
        return unsubscribeSpy;
      },
    });
    // Partial legacy desktopBridge stub without onMenuAction must not throw
    (window as { desktopBridge?: unknown }).desktopBridge = {};

    const { useRightPanelNewShortcut } = await import("./components/useRightPanelNewShortcut");

    let latestOpen = false;
    function Harness() {
      const triggerRef = useRef<HTMLButtonElement | null>(null);
      const { addSurfaceMenuOpen } = useRightPanelNewShortcut(
        {
          open: true,
          keybindings: [UNCONDITIONAL_NEW_RULE],
          getShortcutContext: () => ({} as ReturnType<Parameters<typeof useRightPanelNewShortcut>[0]["getShortcutContext"]>),
        },
        [{ available: true }],
        triggerRef,
      );
      latestOpen = addSurfaceMenuOpen;
      return createElement("button", { ref: triggerRef, type: "button" }, "Add");
    }

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(createElement(Harness));
    });
    expect(latestOpen).toBe(false);
    expect(emitMenuAction).not.toBeNull();

    await act(async () => {
      emitMenuAction?.("rightPanel.new");
    });
    expect(latestOpen).toBe(true);

    await act(async () => root.unmount());
    expect(unsubscribeSpy).toHaveBeenCalledTimes(1);
    host.remove();

    // Web-only mode (no desktop bridge): keyboard shortcut mod+t still opens the add-surface menu
    clearDesktopGlobals();
    vi.resetModules();
    Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });
    const webHook = await import("./components/useRightPanelNewShortcut");
    let webMenuOpen = false;
    function WebHarness() {
      const triggerRef = useRef<HTMLButtonElement | null>(null);
      const { addSurfaceMenuOpen } = webHook.useRightPanelNewShortcut(
        {
          open: true,
          keybindings: [WEB_ONLY_RULE],
          getShortcutContext: () => ({} as ReturnType<Parameters<typeof webHook.useRightPanelNewShortcut>[0]["getShortcutContext"]>),
        },
        [{ available: true }],
        triggerRef,
      );
      webMenuOpen = addSurfaceMenuOpen;
      return createElement("button", { ref: triggerRef, type: "button" }, "Add");
    }
    const webHost = document.createElement("div");
    document.body.append(webHost);
    const webRoot = createRoot(webHost);
    await act(async () => {
      webRoot.render(createElement(WebHarness));
    });
    expect(webMenuOpen).toBe(false);
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", { key: "t", metaKey: true, bubbles: true, cancelable: true }),
      );
    });
    expect(webMenuOpen).toBe(true);
    await act(async () => webRoot.unmount());
    webHost.remove();
  });

  it("forwards notification badges and system locale via window.goat2Desktop (R3-A-P1-4)", async () => {
    const setNotificationBadge = vi.fn().mockResolvedValue(undefined);
    window.goat2Desktop = stubGoat2Desktop({
      platform: "darwin",
      setNotificationBadge,
      getSystemLocale: () => "ko-KR",
    });
    vi.resetModules();

    const { setNotificationBadge: updateBadge } = await import("./threadNotifications");
    updateBadge(3);
    expect(setNotificationBadge).toHaveBeenCalledWith({ count: 3, image: null });
    expect(document.head.querySelector('link[rel="icon"]')).toBeNull();

    const { timestampLocale } = await import("./timestampFormat");
    expect(timestampLocale).toBe("ko-KR");
  });

  it("exposes built-in and configured browserProfiles on Desktop while keeping web-only mode empty (R3-A-P1-3)", async () => {
    const { getBrowserDefaults } = await import("./browser/browserDefaults");
    const { updateClientSettings, __resetClientSettingsForTests } = await import("./hooks/useSettings");
    __resetClientSettingsForTests();

    // Web-only mode: no desktop partitions advertised.
    clearDesktopGlobals();
    expect(getBrowserDefaults().profiles).toEqual([]);
    expect(getBrowserDefaults().profileId).toBe("default");

    // Desktop mode: Default + Incognito built-in profiles plus user-configured persistent profiles.
    window.goat2Desktop = stubGoat2Desktop();
    const initialDesktop = getBrowserDefaults();
    expect(initialDesktop.profiles.map((p) => p.id)).toEqual(["default", "incognito"]);
    expect(initialDesktop.profileId).toBe("default");

    await updateClientSettings({
      browserProfiles: [{ id: "work", name: "Work", kind: "persistent" }],
      browserDefaultProfileId: "work",
    });
    const configuredDesktop = getBrowserDefaults();
    expect(configuredDesktop.profiles.map((p) => p.id)).toEqual(["default", "incognito", "work"]);
    expect(configuredDesktop.profileId).toBe("work");

    // Reset client settings back to defaults after test.
    window.localStorage.removeItem("goat2:v1-client-settings");
    __resetClientSettingsForTests();
  });
});
