// Adapted from GOAT 1 apps/desktop/src/permissions/MacPermissionHelper.ts:1-276 @ 916b5ccc1b2.
// @effect-diagnostics globalTimers:off -- Poll TCC only while the native permission helper is open.
// GOAT 1 packages/contracts/src/cua.ts:551 @ 916b5ccc1b2.
const CUA_UNANSWERED_AFTER = 2;
import { basename } from "node:path";
import type * as Electron from "electron";
import { IPC_CHANNELS } from "../ipcChannels.ts";
const MAC_PERMISSION_HELPER_CHANNEL = IPC_CHANNELS.MAC_PERMISSION_HELPER;

import {
  settingsHelperBounds,
  watchMacSettingsWindow,
  type SettingsWindow,
} from "./MacSettingsWindow.ts";

type MacPermission = "accessibility" | "screen-recording";
const MAC_PERMISSION_TITLES: Record<MacPermission, string> = { accessibility: "Accessibility", "screen-recording": "Screen Recording" };

function macAppBundlePath(executable: string): string | undefined {
  return /^(.+\.app)\/Contents\/MacOS\/[^/]+$/.exec(executable)?.[1];
}

const escapeHtml = (value: string) =>
  value.replace(/[&<>"']/g, (character) => {
    switch (character) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      case '"':
        return "&quot;";
      default:
        return "&#39;";
    }
  });

/** The app the person drags into a System Settings list, when it is not GOAT itself. */
export interface MacPermissionTarget {
  readonly bundlePath: string;
  readonly name: string;
}

function helperHtml(permission: MacPermission, icon: string, name: string) {
  const title = MAC_PERMISSION_TITLES[permission];
  const label = escapeHtml(name);
  const waiting = `Drag ${label} into the list, then turn it on`;
  // The page runs no script: the preload swaps the header between these two lines.
  const unanswered = `${label} is not answering. See GOAT for why.`;
  return `<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">
<title>Set up ${title}</title><style>
:root { color-scheme: light dark; --base: #fff; --row: #e7e7e7; --text: #292929; --line: #e3e3e3; }
@media (prefers-color-scheme: dark) { :root { --base: #242424; --row: #383838; --text: #f5f5f5; --line: #484848; } }
* { box-sizing: border-box; }
html { background: transparent; }
body { margin: 0; background: transparent; color: var(--text); font: 15px/22px -apple-system, BlinkMacSystemFont, sans-serif; user-select: none; }
#panel { position: relative; margin: 2px; padding: 20px; height: 136px; border: 1px solid var(--line); border-radius: 24px; background: var(--base); }
header { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
button { font: inherit; color: inherit; }
button:focus-visible { outline: 2px solid #007aff; outline-offset: -2px; }
#close { position: absolute; right: 8px; top: 6px; width: 22px; height: 22px; padding: 0; border: 0; border-radius: 50%; background: var(--base); font-size: 18px; cursor: pointer; opacity: 0; }
#panel:hover #close, #close:focus-visible { opacity: 1; }
#app { display: flex; align-items: center; gap: 12px; width: 100%; height: 52px; margin-top: 20px; padding: 8px 12px; border: 0; border-radius: 10px; background: var(--row); cursor: grab; text-align: left; font-size: 16px; font-weight: 600; }
#app span { margin-left: auto; font-size: 13px; font-weight: 400; opacity: 0.7; white-space: nowrap; }
#app:active { cursor: grabbing; }
img { width: 32px; height: 32px; pointer-events: none; }
</style></head><body><main id="panel">
<button id="close" aria-label="Close permission helper">×</button>
<header id="status" role="status" data-waiting="${waiting}" data-unanswered="${unanswered}">${waiting}</header>
<button id="app" draggable="true" aria-label="Drag ${label} to System Settings, or click to reveal in Finder"><img src="${escapeHtml(icon)}" alt="" draggable="false">${label}<span>Click to show in Finder</span></button>
</main></body></html>`;
}

// Finder's own icon for the bundle is what System Settings lists, so the panel shows the same one.
async function bundleIcon(electron: typeof Electron, bundlePath: string): Promise<Electron.NativeImage | undefined> {
  try {
    const image = await electron.nativeImage.createThumbnailFromPath(bundlePath, {
      width: 64,
      height: 64,
    });
    return image.isEmpty() ? undefined : image;
  } catch {
    return undefined;
  }
}

export class MacPermissionHelper {
  private readonly electron: typeof Electron;
  private readonly watch: typeof watchMacSettingsWindow;
  private readonly timers: { setInterval: typeof setInterval; clearInterval: typeof clearInterval };
  constructor(electron: typeof Electron, watch: typeof watchMacSettingsWindow = watchMacSettingsWindow,
    timers: { setInterval: typeof setInterval; clearInterval: typeof clearInterval } = { setInterval, clearInterval }) {
    this.electron = electron; this.watch = watch; this.timers = timers;
  }
  private generation = 0;
  private window: Electron.BrowserWindow | undefined;

  close() {
    this.generation++;
    this.window?.destroy();
    this.window = undefined;
  }

  async show(
    permission: MacPermission,
    preload: string,
    owner: Electron.BrowserWindow | null,
    iconPaths: readonly string[],
    isGranted: () => boolean | Promise<boolean>,
    target?: MacPermissionTarget,
    expired?: () => boolean,
  ) {
    this.close();
    const generation = this.generation;
    // A read that fails is not a grant that is off: the panel opens and counts it.
    let failures = 0;
    const alreadyGranted = await Promise.resolve()
      .then(isGranted)
      .catch(() => {
        failures = 1;
        return false;
      });
    if (alreadyGranted) return false;
    if (generation !== this.generation || expired?.()) return false;
    const bundle = target?.bundlePath ?? macAppBundlePath(this.electron.app.getPath("exe"));
    if (!bundle) return false;
    if (owner?.isDestroyed()) return false;
    // For GOAT itself, Finder's bundle-icon lookup can return the generic app icon for mounted
    // artifacts, so use the same PNG that packaging uses to generate the app's macOS icon.
    const appIcon =
      (target ? await bundleIcon(this.electron, target.bundlePath) : undefined) ??
      iconPaths
        .map((iconPath) => this.electron.nativeImage.createFromPath(iconPath))
        .find((image) => !image.isEmpty());
    if (generation !== this.generation || expired?.()) return false;
    if (!appIcon) throw new Error("The packaged GOAT icon is missing.");
    const icon = appIcon.resize({ width: 64, height: 64 });
    const window = new this.electron.BrowserWindow({
      width: 560,
      height: 140,
      show: false,
      frame: false,
      transparent: true,
      roundedCorners: false,
      backgroundColor: "#00000000",
      hasShadow: false,
      resizable: false,
      minimizable: false,
      maximizable: false,
      fullscreenable: false,
      alwaysOnTop: true,
      skipTaskbar: true,
      title: `Set up ${MAC_PERMISSION_TITLES[permission]}`,
      webPreferences: { preload, sandbox: true, contextIsolation: true, nodeIntegration: false },
    });
    this.window = window;
    const finish = () => {
      window.close();
      if (owner && !owner.isDestroyed()) {
        owner.show();
        owner.focus();
      }
    };
    let checking = false;
    let unanswered = false;
    // Nothing reaches the page before it has loaded, so its state is sent again once it has.
    let loaded = false;
    const say = (state: "waiting" | "unanswered") => {
      unanswered = state === "unanswered";
      if (loaded && !window.isDestroyed())
        window.webContents.send(MAC_PERMISSION_HELPER_CHANNEL, state);
    };
    const check = async () => {
      if (checking || window.isDestroyed()) return;
      checking = true;
      try {
        const granted = await isGranted();
        failures = 0;
        if (window.isDestroyed()) return;
        if (granted) finish();
        else if (unanswered) say("waiting");
      } catch {
        failures += 1;
        if (failures >= CUA_UNANSWERED_AFTER && !unanswered) say("unanswered");
      } finally {
        checking = false;
      }
    };
    const onMessage = (event: Electron.IpcMainEvent, action: unknown) => {
      if (event.sender !== window.webContents || event.senderFrame !== window.webContents.mainFrame)
        return;
      if (action === "drag") {
        try {
          window.webContents.startDrag({ file: bundle, icon });
        } catch {
          this.electron.shell.showItemInFolder(bundle);
        }
      } else if (action === "finder") {
        this.electron.shell.showItemInFolder(bundle);
      } else if (action === "close") {
        finish();
      }
    };
    let settingsWindow: SettingsWindow = null;
    let foundSettings = false;
    let trackingAvailable = true;
    const syncPosition = () => {
      if (window.isDestroyed()) return;
      if (!trackingAvailable) {
        window.hide();
        return;
      }
      if (!settingsWindow && foundSettings) {
        finish();
        return;
      }
      if (!settingsWindow || (!settingsWindow.frontmost && !window.isFocused())) {
        window.hide();
        return;
      }
      const bounds = settingsHelperBounds(
        settingsWindow,
        this.electron.screen.getDisplayMatching(settingsWindow).workArea,
      );
      const current = window.getBounds();
      if (
        current.x !== bounds.x ||
        current.y !== bounds.y ||
        current.width !== bounds.width ||
        current.height !== bounds.height
      ) {
        window.setBounds(bounds, false);
      }
      if (!window.isVisible()) window.showInactive();
    };
    let stopTracking = () => {};
    window.on("blur", syncPosition);
    const onOwnerClosed = () => window.destroy();
    this.electron.ipcMain.on(MAC_PERMISSION_HELPER_CHANNEL, onMessage);
    // A helper check starts two processes, so it runs less often than GOAT's in-process one.
    const timer = this.timers.setInterval(check, target ? 1_500 : 1_000);
    owner?.once("closed", onOwnerClosed);
    window.once("closed", () => {
      this.timers.clearInterval(timer);
      stopTracking();
      this.electron.ipcMain.removeListener(MAC_PERMISSION_HELPER_CHANNEL, onMessage);
      owner?.removeListener("closed", onOwnerClosed);
      if (this.window === window) this.window = undefined;
    });
    window.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    window.webContents.on("will-navigate", (event) => event.preventDefault());
    try {
      const fallbackName = basename(bundle, ".app").trim();
      const displayName = target?.name.trim() || (fallbackName && fallbackName !== ".app" ? fallbackName : "GOAT");
      await window.loadURL(
        `data:text/html;charset=utf-8,${encodeURIComponent(helperHtml(permission, icon.toDataURL(), displayName))}`,
      );
      if (expired?.()) { if (!window.isDestroyed()) window.destroy(); return false; }
      if (!window.isDestroyed()) {
        loaded = true;
        if (unanswered) say("unanswered");
        stopTracking = this.watch(
          (current) => {
            trackingAvailable = true;
            settingsWindow = current;
            if (current) foundSettings = true;
            syncPosition();
          },
          () => {
            trackingAvailable = false;
            syncPosition();
          },
        );
      }
      return !window.isDestroyed();
    } catch (error) {
      if (!window.isDestroyed()) window.destroy();
      throw error;
    }
  }
}
