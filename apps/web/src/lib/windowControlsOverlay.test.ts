// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import type { Goat2DesktopBridge } from "../env.d.ts";
import { getTitlebarLeftLayout } from "../shell/TopBar.tsx";
import {
  isMacDesktop,
  readWindowControlsOverlayInsets,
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

  it("computes compact 8px left layout for Win/Linux/Web, 91px for macOS, and clears Linux left-placed WM buttons", () => {
    expect(getTitlebarLeftLayout({ macDesktop: true })).toEqual({
      controlsLeft: 91,
      insetLeft: 47,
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
