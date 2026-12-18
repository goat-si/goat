// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import type { Goat2DesktopBridge } from "../env.d.ts";
import { getTitlebarLeftLayout } from "../shell/TopBar.tsx";
import {
  isMacDesktop,
  macTrafficLightClearance,
  onMacWindowChromeChange,
  readMacWindowChromeState,
  readWindowControlsOverlayInsets,
  resolveMacTitlebarControlsLeft,
  syncDocumentWindowControlsOverlayClass,
} from "./windowControlsOverlay.ts";

function installMockOverlay(initial: {
  readonly visible: boolean;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}) {
  const original = Object.getOwnPropertyDescriptor(navigator, "windowControlsOverlay");
  const listeners = new Set<EventListener>();
  let state = initial;
  Object.defineProperty(navigator, "windowControlsOverlay", {
    configurable: true,
    value: {
      get visible() {
        return state.visible;
      },
      getTitlebarAreaRect() {
        return {
          x: state.x,
          y: state.y,
          width: state.width,
          height: state.height,
          top: state.y,
          left: state.x,
          right: state.x + state.width,
          bottom: state.y + state.height,
          toJSON() {
            return {};
          },
        } as DOMRect;
      },
      addEventListener(type: string, listener: EventListener) {
        if (type === "geometrychange") listeners.add(listener);
      },
      removeEventListener(type: string, listener: EventListener) {
        if (type === "geometrychange") listeners.delete(listener);
      },
    },
  });
  return {
    setState(next: typeof initial) {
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

const originalPlatform = Object.getOwnPropertyDescriptor(navigator, "platform");
const originalInnerWidth = Object.getOwnPropertyDescriptor(window, "innerWidth");

function setViewportWidth(width: number) {
  Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
}

function stubDesktop(platform: string): Goat2DesktopBridge {
  return {
    platform,
    revealWindow: async () => undefined,
    setNotificationBadge: async () => undefined,
  };
}

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  delete (window as { desktopBridge?: unknown }).desktopBridge;
  if (originalPlatform) Object.defineProperty(navigator, "platform", originalPlatform);
  if (originalInnerWidth) Object.defineProperty(window, "innerWidth", originalInnerWidth);
  document.documentElement.classList.remove("wco", "electron", "electron-windows");
  for (const prop of [
    "--wco-right-inset-px",
    "--wco-left-inset-px",
    "--wco-titlebar-height",
    "--wco-titlebar-x",
    "--wco-titlebar-y",
  ]) {
    document.documentElement.style.removeProperty(prop);
  }
});

describe("isMacDesktop & getTitlebarLeftLayout", () => {
  it("returns true ONLY in macOS Electron and never in Web, Windows, or Linux", () => {
    Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
    expect(isMacDesktop()).toBe(false);

    window.goat2Desktop = stubDesktop("win32");
    expect(isMacDesktop()).toBe(false);

    window.goat2Desktop = stubDesktop("linux");
    expect(isMacDesktop()).toBe(false);

    window.goat2Desktop = stubDesktop("darwin");
    expect(isMacDesktop()).toBe(true);
  });

  it("computes compact 8px left layout for Win/Linux/Web, 94px for macOS Tahoe at 100%, and clears Linux left-placed WM buttons", () => {
    expect(getTitlebarLeftLayout({ macDesktop: true })).toEqual({
      controlsLeft: 94,
      insetLeft: 50,
      hasMacTrafficLights: true,
    });
    expect(getTitlebarLeftLayout({ macDesktop: false, wcoLeftInset: 0 })).toEqual({
      controlsLeft: 8,
      insetLeft: -36,
      hasMacTrafficLights: false,
    });
    expect(getTitlebarLeftLayout({ macDesktop: false, wcoLeftInset: 76 })).toEqual({
      controlsLeft: 84,
      insetLeft: 40,
      hasMacTrafficLights: false,
    });
  });
});

describe("macOS traffic lights vs the zoomed top bar (owner screenshot 2026-12-18: green light over the sidebar toggle)", () => {
  const TAHOE = { generation: "tahoe", buttonsRightEdge: 76 } as const;
  const SEQUOIA = { generation: "sequoia", buttonsRightEdge: 70 } as const;
  const ZOOMS = [0.5, 0.75, 0.8, 0.9, 1, 1.25, 1.5, 2, 1.2 ** -1, 1.2 ** -1.5, 1.2 ** -2] as const;

  it("keeps the toggle past the green button plus an 18 pt gap at every zoom, on Tahoe and on Sequoia", () => {
    for (const metrics of [TAHOE, SEQUOIA]) {
      const clearance = macTrafficLightClearance(metrics);
      expect(clearance).toBe(metrics.buttonsRightEdge + 18);
      for (const zoomFactor of ZOOMS) {
        const { controlsLeft, insetLeft, hasMacTrafficLights } = getTitlebarLeftLayout({ macDesktop: true, macMetrics: metrics, zoomFactor });
        expect(hasMacTrafficLights).toBe(true);
        expect(controlsLeft * zoomFactor, metrics.generation + " at " + zoomFactor).toBeGreaterThanOrEqual(clearance);
        // Rounded up by less than one CSS px: no extra drift to the right.
        expect((controlsLeft - 1) * zoomFactor).toBeLessThan(clearance);
        expect(insetLeft).toBe(controlsLeft - 44);
      }
    }
  });

  it("is the case the old fixed 91px broke: 80% on Tahoe needs 118px, 72.8 pt is left of the 76 pt green edge", () => {
    expect(91 * 0.8).toBeLessThan(TAHOE.buttonsRightEdge);
    expect(resolveMacTitlebarControlsLeft({ metrics: TAHOE, zoomFactor: 0.8 })).toBe(118);
    expect(resolveMacTitlebarControlsLeft({ metrics: TAHOE, zoomFactor: 0.75 })).toBe(126);
    expect(resolveMacTitlebarControlsLeft({ metrics: TAHOE, zoomFactor: 0.9 })).toBe(105);
    expect(resolveMacTitlebarControlsLeft({ metrics: TAHOE, zoomFactor: 1 })).toBe(94);
    expect(resolveMacTitlebarControlsLeft({ metrics: TAHOE, zoomFactor: 1.25 })).toBe(76);
    expect(resolveMacTitlebarControlsLeft({ metrics: SEQUOIA, zoomFactor: 1 })).toBe(88);
    expect(resolveMacTitlebarControlsLeft({ metrics: SEQUOIA, zoomFactor: 0.8 })).toBe(110);
  });

  it("reads an unknown, missing or broken zoom as 100% and assumes Tahoe without metrics", () => {
    expect(resolveMacTitlebarControlsLeft({})).toBe(94);
    expect(resolveMacTitlebarControlsLeft({ zoomFactor: Number.NaN })).toBe(94);
    expect(resolveMacTitlebarControlsLeft({ zoomFactor: 0 })).toBe(94);
    expect(resolveMacTitlebarControlsLeft({ zoomFactor: -1 })).toBe(94);
  });

  it("collapses to the compact 8px offset in macOS full screen, where the traffic lights are hidden", () => {
    for (const zoomFactor of [0.8, 1, 1.25]) {
      expect(getTitlebarLeftLayout({ macDesktop: true, macMetrics: TAHOE, zoomFactor, fullscreen: true })).toEqual({
        controlsLeft: 8,
        insetLeft: -36,
        hasMacTrafficLights: false,
      });
    }
  });

  it("follows the live zoom, full screen and macOS generation from the desktop bridge", () => {
    let zoom = 1;
    let fullscreen = false;
    const fullscreenListeners = new Set<(value: boolean) => void>();
    window.goat2Desktop = {
      ...stubDesktop("darwin"),
      getWindowZoomFactor: () => zoom,
      getWindowFullscreenState: () => fullscreen,
      onWindowFullscreenStateChange: (listener) => {
        fullscreenListeners.add(listener);
        return () => fullscreenListeners.delete(listener);
      },
      getMacosTitlebarMetrics: () => SEQUOIA,
    };
    let changes = 0;
    const stop = onMacWindowChromeChange(() => changes++);
    const first = readMacWindowChromeState();
    expect(first).toEqual({ generation: "sequoia", buttonsRightEdge: 70, zoomFactor: 1, fullscreen: false });
    expect(readMacWindowChromeState()).toBe(first);

    zoom = 0.8;
    window.dispatchEvent(new Event("resize"));
    expect(changes).toBe(1);
    expect(readMacWindowChromeState().zoomFactor).toBe(0.8);

    fullscreen = true;
    for (const listener of fullscreenListeners) listener(true);
    expect(changes).toBe(2);
    expect(readMacWindowChromeState().fullscreen).toBe(true);

    stop();
    expect(fullscreenListeners.size).toBe(0);
    window.dispatchEvent(new Event("resize"));
    expect(changes).toBe(2);
  });
});

describe("syncDocumentWindowControlsOverlayClass & JS getTitlebarAreaRect() fallback", () => {
  it("populates .wco and --wco-* fallback CSS vars on Windows/Linux and clears them on fullscreen or cleanup", () => {
    setViewportWidth(1440);
    const mock = installMockOverlay({ visible: true, x: 0, y: 0, width: 1302, height: 40 });
    const stop = syncDocumentWindowControlsOverlayClass();
    try {
      expect(document.documentElement.classList.contains("wco")).toBe(true);
      expect(document.documentElement.style.getPropertyValue("--wco-right-inset-px")).toBe("138px");
      expect(document.documentElement.style.getPropertyValue("--wco-left-inset-px")).toBe("0px");
      expect(document.documentElement.style.getPropertyValue("--wco-titlebar-height")).toBe("40px");

      // Window resize updates inset reactively
      setViewportWidth(1200);
      mock.setState({ visible: true, x: 0, y: 0, width: 1088, height: 40 });
      expect(document.documentElement.style.getPropertyValue("--wco-right-inset-px")).toBe("112px");

      // Fullscreen hides WCO and strips stale CSS vars
      mock.setState({ visible: false, x: 0, y: 0, width: 0, height: 0 });
      expect(document.documentElement.classList.contains("wco")).toBe(false);
      expect(document.documentElement.style.getPropertyValue("--wco-right-inset-px")).toBe("");
    } finally {
      stop();
      mock.restore();
    }
  });

  it("ignores invalid 0x0 or out-of-range WM rects so .wco never collapses the topbar to 0px", () => {
    setViewportWidth(1440);
    const mock = installMockOverlay({ visible: true, x: 0, y: 0, width: 0, height: 40 });
    const stop = syncDocumentWindowControlsOverlayClass();
    try {
      expect(readWindowControlsOverlayInsets().visible).toBe(false);
      expect(document.documentElement.classList.contains("wco")).toBe(false);
      expect(document.documentElement.style.getPropertyValue("--wco-right-inset-px")).toBe("");
    } finally {
      stop();
      mock.restore();
    }
  });
});
