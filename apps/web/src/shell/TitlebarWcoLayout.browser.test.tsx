import "../app.css";
import "../index.css";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { App } from "../App.tsx";
import type { Goat2DesktopBridge } from "../env.d.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { syncDocumentWindowControlsOverlayClass } from "../lib/windowControlsOverlay.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { DEFAULT_UI, UiStore, type UiState } from "../ui-state/uiState.ts";

interface MockOverlayController {
  setState(next: { readonly visible: boolean; readonly x: number; readonly y: number; readonly width: number; readonly height: number }): void;
  restore(): void;
}

function installMockWco(initial: {
  readonly visible: boolean;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}): MockOverlayController {
  const original = Object.getOwnPropertyDescriptor(navigator, "windowControlsOverlay");
  const listeners = new Set<EventListener>();
  let state = initial;
  const overlay = {
    get visible() {
      return state.visible;
    },
    getTitlebarAreaRect() {
      return new DOMRect(state.x, state.y, state.width, state.height);
    },
    addEventListener(type: string, listener: EventListener) {
      if (type === "geometrychange") listeners.add(listener);
    },
    removeEventListener(type: string, listener: EventListener) {
      if (type === "geometrychange") listeners.delete(listener);
    },
  };
  Object.defineProperty(navigator, "windowControlsOverlay", {
    configurable: true,
    value: overlay,
  });
  return {
    setState(next) {
      state = next;
      const event = new Event("geometrychange");
      for (const listener of listeners) listener(event);
    },
    restore() {
      if (original) Object.defineProperty(navigator, "windowControlsOverlay", original);
      else delete (navigator as { windowControlsOverlay?: unknown }).windowControlsOverlay;
    },
  };
}

function stubDesktop(platform: "win32" | "linux" | "darwin"): Goat2DesktopBridge {
  return {
    platform,
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
  };
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  delete (window as { desktopBridge?: unknown }).desktopBridge;
  document.documentElement.classList.remove("wco", "electron", "electron-windows", "dark");
  for (const prop of ["--wco-right-inset-px", "--wco-left-inset-px", "--wco-titlebar-height", "--wco-titlebar-x", "--wco-titlebar-y"]) {
    document.documentElement.style.removeProperty(prop);
  }
  document.body.innerHTML = "";
  window.history.replaceState(null, "");
});

async function mountWorkspace(initialUi: Partial<UiState>, desktop: boolean) {
  const world = demoWorld();
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "integration" });
  const ui = new UiStore({ ...DEFAULT_UI, ...initialUi }, null);
  const host = document.createElement("div");
  host.style.width = "100vw";
  host.style.height = "100vh";
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop, build: null }}>
      <div data-host-shell="" style={{ height: "100%", display: "flex", flexDirection: "column" }}>
        <div data-host-app="" style={{ flex: 1, minHeight: 0 }}>
          <App ui={ui} scene="1NEM-1" />
        </div>
      </div>
    </HostProvider>,
  );
  cleanups.push(() => {
    root.unmount();
    client.close();
    host.remove();
  });
  return { host, ui, client };
}

describe("Titlebar & WCO topbar layout across Windows, Linux, macOS, and Web", () => {
  it("Windows Desktop WCO: reserves 138px right inset with 0px overlap (Threads closed/inline/maximized + TopBar) and no phantom left macOS gap", async () => {
    await page.viewport(1440, 900);
    window.goat2Desktop = stubDesktop("win32");
    const wco = installMockWco({ visible: true, x: 0, y: 0, width: 1440 - 138, height: 40 });
    cleanups.push(() => wco.restore());
    const stopWco = syncDocumentWindowControlsOverlayClass();
    cleanups.push(stopWco);

    const ref = rightPanelThreadRef("t-billing");
    useRightPanelStore.getState().setThreadPanelOpen(ref, "inline", false);
    useRightPanelStore.getState().setMaximized(ref, false);

    const { host, ui } = await mountWorkspace({ mode: "threads", threadId: "t-billing", sidebarOpen: true }, true);
    await vi.waitFor(() => expect(host.querySelector('[data-sidebar="trigger"]')).not.toBeNull(), { timeout: 5000 });
    await vi.waitFor(() => expect(host.querySelector("[data-right-panel-toggle]")).not.toBeNull(), { timeout: 5000 });

    // 1. Document gets .wco, left controls sit compactly at x = 8px (no 91px macOS gap), and GOAT logo aligns flush to sidebar right edge.
    expect(document.documentElement.classList.contains("wco")).toBe(true);
    const toggleBtn = host.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
    expect(Math.round(toggleBtn.getBoundingClientRect().left)).toBe(8);
    const sidebarCol = host.querySelector<HTMLElement>("[data-sidebar-col]")!;
    const brandLink = host.querySelector<HTMLElement>("[data-goat-brand]")!;
    expect(Math.abs(sidebarCol.getBoundingClientRect().right - 12 - brandLink.getBoundingClientRect().right)).toBeLessThanOrEqual(2);

    // 2. Right Panel closed: [data-chat-header] reserves right WCO inset, 0px overlap with [1302..1440].
    const chatHeader = host.querySelector<HTMLElement>("[data-chat-header]")!;
    const rightPanelToggle = chatHeader.querySelector<HTMLElement>("[data-right-panel-toggle]")!;
    expect(rightPanelToggle.getBoundingClientRect().right).toBeLessThanOrEqual(1440 - 138);

    // 3. Right Panel open inline: RightPanelTabs owns the top-right edge (0px overlap) and [data-chat-header] does NOT double-pad!
    await userEvent.click(rightPanelToggle);
    await vi.waitFor(() => expect(host.querySelector("[data-right-panel-tabbar] [data-panel-layout-controls]")).not.toBeNull(), { timeout: 5000 });

    const tabbar = host.querySelector<HTMLElement>("[data-right-panel-tabbar]")!;
    expect(tabbar.getAttribute("data-right-panel-titlebar-owner")).toBe("true");
    const panelControls = tabbar.querySelector<HTMLElement>("[data-panel-layout-controls]")!;
    expect(panelControls.getBoundingClientRect().right).toBeLessThanOrEqual(1440 - 138);
    const chatHeaderPr = parseFloat(getComputedStyle(chatHeader).paddingRight);
    expect(chatHeaderPr).toBeLessThanOrEqual(20);

    // 4. Right Panel maximized with sidebar collapsed: clears BOTH left controls and right WCO caption buttons.
    ui.set({ sidebarOpen: false });
    useRightPanelStore.getState().setMaximized(ref, true);
    await vi.waitFor(() => {
      const titlebarControlsBox = host.querySelector<HTMLElement>("[data-thread-titlebar-controls]")!.getBoundingClientRect();
      const tabListBox = tabbar.querySelector<HTMLElement>("[data-right-panel-tab-list]")!.getBoundingClientRect();
      expect(tabListBox.left).toBeGreaterThanOrEqual(titlebarControlsBox.right);
      expect(panelControls.getBoundingClientRect().right).toBeLessThanOrEqual(1440 - 138);
    }, { timeout: 5000 });

    // 5. Shared TopBar screen (BotHome): right actions clear 138px WCO caption zone and left toggle sits at x = 8px.
    ui.set({ mode: "bots", sidebarOpen: true });
    await vi.waitFor(() => expect(host.querySelector("[data-shared-topbar] [data-top-actions]")).not.toBeNull(), { timeout: 5000 });
    const sharedTopBar = host.querySelector<HTMLElement>("[data-shared-topbar]")!;
    const botToggle = sharedTopBar.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
    expect(Math.round(botToggle.getBoundingClientRect().left)).toBe(8);
    const topActions = sharedTopBar.querySelector<HTMLElement>("[data-top-actions]")!;
    expect(topActions.getBoundingClientRect().right).toBeLessThanOrEqual(1440 - 138);

    // 6. Fullscreen transition (WCO visible -> false) clears .wco and restores normal padding.
    wco.setState({ visible: false, x: 0, y: 0, width: 0, height: 0 });
    await vi.waitFor(() => {
      expect(document.documentElement.classList.contains("wco")).toBe(false);
      const topRight = sharedTopBar.querySelector<HTMLElement>("[data-top-right]")!;
      expect(parseFloat(getComputedStyle(topRight).paddingRight)).toBe(20);
    }, { timeout: 5000 });
  });

  it("Linux Desktop WCO: JS getTitlebarAreaRect() fallback clears 112px right inset and adapts to left-placed WM buttons", async () => {
    await page.viewport(1440, 900);
    window.goat2Desktop = stubDesktop("linux");
    const wco = installMockWco({ visible: true, x: 0, y: 0, width: 1440 - 112, height: 40 });
    cleanups.push(() => wco.restore());
    const stopWco = syncDocumentWindowControlsOverlayClass();
    cleanups.push(stopWco);

    const { host } = await mountWorkspace({ mode: "bots", sidebarOpen: true }, true);
    await vi.waitFor(() => expect(host.querySelector("[data-shared-topbar] [data-top-actions]")).not.toBeNull(), { timeout: 5000 });

    const sharedTopBar = host.querySelector<HTMLElement>("[data-shared-topbar]")!;
    const topActions = sharedTopBar.querySelector<HTMLElement>("[data-top-actions]")!;
    expect(topActions.getBoundingClientRect().right).toBeLessThanOrEqual(1440 - 112);

    // Simulate Linux WM with left-placed caption buttons (x = 76, right inset = 0)
    wco.setState({ visible: true, x: 76, y: 0, width: 1440 - 76, height: 40 });
    await vi.waitFor(() => {
      const toggleBtn = sharedTopBar.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
      expect(toggleBtn.getBoundingClientRect().left).toBeGreaterThanOrEqual(76);
      expect(topActions.getBoundingClientRect().right).toBeLessThanOrEqual(1440 - 12);
    });
  });

  it("macOS Desktop (hiddenInset): keeps the 94px left traffic-light inset (Tahoe, 100% zoom) and 0 right WCO inset", async () => {
    await page.viewport(1440, 900);
    window.goat2Desktop = stubDesktop("darwin");
    const wco = installMockWco({ visible: false, x: 0, y: 0, width: 0, height: 0 });
    cleanups.push(() => wco.restore());
    const stopWco = syncDocumentWindowControlsOverlayClass();
    cleanups.push(stopWco);

    const { host, ui } = await mountWorkspace({ mode: "threads", threadId: "t-billing", sidebarOpen: true }, true);
    await vi.waitFor(() => expect(host.querySelector('[data-sidebar="trigger"]')).not.toBeNull());

    expect(document.documentElement.classList.contains("wco")).toBe(false);
    const threadToggle = host.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
    expect(Math.round(threadToggle.getBoundingClientRect().left)).toBe(94);
    const chatHeader = host.querySelector<HTMLElement>("[data-chat-header]")!;
    expect(parseFloat(getComputedStyle(chatHeader).paddingRight)).toBe(13);

    ui.set({ mode: "bots", sidebarOpen: true });
    await vi.waitFor(() => expect(host.querySelector("[data-shared-topbar]")).not.toBeNull());
    const botToggle = host.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
    expect(Math.round(botToggle.getBoundingClientRect().left)).toBe(94);
    const bar = host.querySelector<HTMLElement>("[data-shared-topbar]")!;
    expect(getComputedStyle(bar).getPropertyValue("-webkit-app-region")).toBe("drag");
    await vi.waitFor(() => {
      const tile = host.querySelector<HTMLElement>("[data-bot-roster] [data-tile]")!;
      expect(tile.getBoundingClientRect().top).toBeGreaterThan(bar.getBoundingClientRect().bottom);
      expect(getComputedStyle(tile).getPropertyValue("-webkit-app-region")).not.toBe("drag");
    });
    const topRight = host.querySelector<HTMLElement>("[data-top-right]")!;
    expect(parseFloat(getComputedStyle(topRight).paddingRight)).toBe(20);
  });

  it("Web Browser (Light & Dark, desktop + narrow): clean left alignment with no phantom traffic-light gap and 0 overlap", async () => {
    for (const dark of [false, true]) {
      document.documentElement.classList.toggle("dark", dark);
      for (const size of [{ width: 1440, height: 900 }, { width: 700, height: 640 }]) {
        await page.viewport(size.width, size.height);
        const { host, ui } = await mountWorkspace({ mode: "bots", sidebarOpen: true }, false);
        await vi.waitFor(() => expect(host.querySelector("[data-shared-topbar] [data-top-actions]")).not.toBeNull());

        expect(document.documentElement.classList.contains("wco")).toBe(false);
        const sharedTopBar = host.querySelector<HTMLElement>("[data-shared-topbar]")!;
        const toggleBtn = sharedTopBar.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
        expect(Math.round(toggleBtn.getBoundingClientRect().left)).toBe(8);
        const topTitle = sharedTopBar.querySelector<HTMLElement>("[data-top-title]")!;
        const topActions = sharedTopBar.querySelector<HTMLElement>("[data-top-actions]")!;
        expect(topTitle.getBoundingClientRect().right).toBeLessThanOrEqual(topActions.getBoundingClientRect().left);
        expect(topActions.getBoundingClientRect().right).toBeLessThanOrEqual(size.width);

        // Threads mode on Web: no phantom traffic-light gap, zero overlap
        ui.set({ mode: "threads", threadId: "t-billing" });
        await vi.waitFor(() => expect(host.querySelector("[data-chat-header] [data-window-controls]")).not.toBeNull());
        const threadToggle = host.querySelector<HTMLElement>('[data-sidebar="trigger"]')!;
        expect(Math.round(threadToggle.getBoundingClientRect().left)).toBe(8);
        const chatHeader = host.querySelector<HTMLElement>("[data-chat-header]")!;
        const windowControls = chatHeader.querySelector<HTMLElement>("[data-window-controls]")!;
        expect(windowControls.getBoundingClientRect().right).toBeLessThanOrEqual(size.width);

        // Clean up this iteration's mount before next viewport/theme
        cleanups.pop()?.();
        window.history.replaceState(null, "");
      }
    }
  });
});
