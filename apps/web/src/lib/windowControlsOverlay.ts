import { useSyncExternalStore } from "react";

import { isElectronRenderer } from "~/electronEnv";

import { isMacPlatform, isWindowsPlatform } from "./utils";

const WCO_CLASS_NAME = "wco";
const ELECTRON_CLASS_NAME = "electron";
const ELECTRON_WINDOWS_CLASS_NAME = "electron-windows";
// macOS has no overlay API; traffic lights stay inside this topbar at every zoom level.
const MACOS_TITLEBAR_HEIGHT = 52;

const WCO_CSS_VARS = [
  "--wco-right-inset-px",
  "--wco-left-inset-px",
  "--wco-titlebar-height",
  "--wco-titlebar-x",
  "--wco-titlebar-y",
] as const;

export interface WindowControlsOverlayInsets {
  readonly visible: boolean;
  readonly leftInset: number;
  readonly rightInset: number;
  readonly height: number;
  readonly x: number;
  readonly y: number;
}

const EMPTY_WCO_INSETS: WindowControlsOverlayInsets = Object.freeze({
  visible: false,
  leftInset: 0,
  rightInset: 0,
  height: 0,
  x: 0,
  y: 0,
});

interface WindowControlsOverlayLike {
  readonly visible: boolean;
  getTitlebarAreaRect(): DOMRect;
  addEventListener(type: "geometrychange", listener: EventListener): void;
  removeEventListener(type: "geometrychange", listener: EventListener): void;
}

interface NavigatorWithWindowControlsOverlay extends Navigator {
  readonly windowControlsOverlay?: WindowControlsOverlayLike;
}

function getWindowControlsOverlay(): WindowControlsOverlayLike | null {
  if (typeof navigator === "undefined") {
    return null;
  }

  return (navigator as NavigatorWithWindowControlsOverlay).windowControlsOverlay ?? null;
}

/**
 * True only in macOS Electron (`hiddenInset` native traffic lights on the top-left).
 * Never true on Web browsers, Windows Electron, or Linux Electron.
 */
export function isMacDesktop(): boolean {
  if (!isElectronRenderer()) {
    return false;
  }
  const desktopPlatform = typeof window !== "undefined" ? window.goat2Desktop?.platform : undefined;
  if (typeof desktopPlatform === "string" && desktopPlatform.length > 0) {
    return desktopPlatform === "darwin" || isMacPlatform(desktopPlatform);
  }
  return typeof navigator !== "undefined" && isMacPlatform(navigator.platform);
}

/** Reads the current WCO geometry safely, guarding against 0x0 or out-of-range WM rects. */
export function readWindowControlsOverlayInsets(): WindowControlsOverlayInsets {
  const overlay = getWindowControlsOverlay();
  if (!overlay || !overlay.visible || typeof window === "undefined") {
    return EMPTY_WCO_INSETS;
  }
  const viewportWidth = window.innerWidth;
  if (!Number.isFinite(viewportWidth) || viewportWidth <= 0) {
    return EMPTY_WCO_INSETS;
  }
  const rect = overlay.getTitlebarAreaRect();
  if (
    !rect ||
    !Number.isFinite(rect.x) ||
    !Number.isFinite(rect.width) ||
    rect.width <= 0 ||
    rect.x < 0 ||
    rect.x >= viewportWidth
  ) {
    return EMPTY_WCO_INSETS;
  }
  const x = Math.max(0, Math.round(rect.x));
  const y = Number.isFinite(rect.y) && rect.y >= 0 ? Math.round(rect.y) : 0;
  const height = Number.isFinite(rect.height) && rect.height > 0 ? Math.round(rect.height) : 0;
  const leftInset = x;
  const rightInset = Math.max(0, Math.round(viewportWidth - rect.x - rect.width));
  return {
    visible: true,
    leftInset,
    rightInset,
    height,
    x,
    y,
  };
}

let cachedWcoInsets: WindowControlsOverlayInsets = EMPTY_WCO_INSETS;

function getStableWindowControlsOverlayInsets(): WindowControlsOverlayInsets {
  const next = readWindowControlsOverlayInsets();
  if (
    cachedWcoInsets.visible === next.visible &&
    cachedWcoInsets.leftInset === next.leftInset &&
    cachedWcoInsets.rightInset === next.rightInset &&
    cachedWcoInsets.height === next.height &&
    cachedWcoInsets.x === next.x &&
    cachedWcoInsets.y === next.y
  ) {
    return cachedWcoInsets;
  }
  cachedWcoInsets = next;
  return cachedWcoInsets;
}

/** Height of the native caption strip drawn over the page, or 0 when the window has none. */
export function windowControlsOverlayHeight(): number {
  const insets = readWindowControlsOverlayInsets();
  return insets.visible ? insets.height : 0;
}

export function onWindowControlsOverlayGeometryChange(listener: () => void): () => void {
  const overlay = getWindowControlsOverlay();
  if (overlay) {
    overlay.addEventListener("geometrychange", listener);
  }
  if (typeof window !== "undefined") {
    window.addEventListener("resize", listener);
  }
  return () => {
    overlay?.removeEventListener("geometrychange", listener);
    if (typeof window !== "undefined") {
      window.removeEventListener("resize", listener);
    }
  };
}

function applyDocumentWindowControlsOverlayState(): void {
  if (typeof document === "undefined") {
    return;
  }
  const root = document.documentElement;
  const insets = readWindowControlsOverlayInsets();
  root.classList.toggle(WCO_CLASS_NAME, insets.visible);
  if (!insets.visible) {
    for (const prop of WCO_CSS_VARS) {
      root.style.removeProperty(prop);
    }
    return;
  }
  root.style.setProperty("--wco-right-inset-px", `${insets.rightInset}px`);
  root.style.setProperty("--wco-left-inset-px", `${insets.leftInset}px`);
  root.style.setProperty("--wco-titlebar-height", `${insets.height}px`);
  root.style.setProperty("--wco-titlebar-x", `${insets.x}px`);
  root.style.setProperty("--wco-titlebar-y", `${insets.y}px`);
}

function clearDocumentWindowControlsOverlayState(): void {
  if (typeof document === "undefined") {
    return;
  }
  const root = document.documentElement;
  root.classList.remove(WCO_CLASS_NAME);
  for (const prop of WCO_CSS_VARS) {
    root.style.removeProperty(prop);
  }
}

export function syncDocumentWindowControlsOverlayClass(): () => void {
  if (typeof document === "undefined") {
    return () => {};
  }

  applyDocumentWindowControlsOverlayState();
  const stopListening = onWindowControlsOverlayGeometryChange(applyDocumentWindowControlsOverlayState);
  return () => {
    stopListening();
    clearDocumentWindowControlsOverlayState();
  };
}

export function useWindowControlsOverlayInsets(): WindowControlsOverlayInsets {
  return useSyncExternalStore(
    onWindowControlsOverlayGeometryChange,
    getStableWindowControlsOverlayInsets,
    () => EMPTY_WCO_INSETS,
  );
}

function getNativeTitlebarHeight(): number {
  if (isMacDesktop()) return MACOS_TITLEBAR_HEIGHT;
  const overlay = getWindowControlsOverlay();
  if (!overlay?.visible) return 0;
  const rect = overlay.getTitlebarAreaRect();
  return Number.isFinite(rect?.bottom) && rect.bottom > 0 ? rect.bottom : 0;
}

export function useNativeTitlebarHeight(): number {
  return useSyncExternalStore(onWindowControlsOverlayGeometryChange, getNativeTitlebarHeight, () => 0);
}

function getElectronPlatformClassNames(
  platform: string,
):
  | readonly [typeof ELECTRON_CLASS_NAME]
  | readonly [typeof ELECTRON_CLASS_NAME, typeof ELECTRON_WINDOWS_CLASS_NAME] {
  return isWindowsPlatform(platform)
    ? [ELECTRON_CLASS_NAME, ELECTRON_WINDOWS_CLASS_NAME]
    : [ELECTRON_CLASS_NAME];
}

export function syncDocumentElectronPlatformClasses(platform: string): () => void {
  if (typeof document === "undefined") {
    return () => {};
  }

  const classNames = getElectronPlatformClassNames(platform);
  document.documentElement.classList.add(...classNames);
  return () => {
    document.documentElement.classList.remove(...classNames);
  };
}
