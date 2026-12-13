import { desktopText, getDesktopLocale } from "../i18n/desktopText.ts";
// Native macOS permission guide window that floats beside System Settings while the user
// enables Accessibility or Screen Recording for the active GOAT helper app.
// @effect-diagnostics globalTimers:off -- Poll TCC only while the native permission helper is open.
import { basename } from "node:path";
import type * as Electron from "electron";
import { classifyHelperGrantRead, formatGrantReadLog } from "../cua/helperReadiness.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  settingsHelperBounds,
  watchMacSettingsWindow,
  type SettingsWindow,
} from "./MacSettingsWindow.ts";

const CUA_UNANSWERED_AFTER = 2;
const MAC_PERMISSION_HELPER_CHANNEL = IPC_CHANNELS.MAC_PERMISSION_HELPER;

export type MacPermission = "accessibility" | "screen-recording";
const macPermissionTitle = (permission: MacPermission) => desktopText(permission === "accessibility" ? "permissionAccessibility" : "permissionScreenRecording");

/**
 * Structured, secret-free telemetry entry emitted for every permission grant read.
 * Distinguishes an unanswered helper from an explicit missing grant without logging
 * command lines, tokens, or environment variables.
 */
export interface GrantReadLogEntry {
  readonly permission: MacPermission;
  readonly targetName: string;
  readonly outcome: "granted" | "missing" | "unanswered";
  readonly consecutiveFailures: number;
  readonly durationMs: number;
}

export type GrantReadLogger = (entry: GrantReadLogEntry) => void;

/**
 * Default structured, secret-free grant-read logger backed by `formatGrantReadLog`.
 * Deduplicates identical steady-state polls so it only logs when readiness classification or
 * grant state changes, or when an unanswered/unreachable probe occurs, without leaking tokens or argv.
 */
export function createDefaultGrantReadLogger(
  write: (line: string) => void = (line) => console.info(line),
): GrantReadLogger {
  let lastStateKey: string | undefined;
  return (entry) => {
    const snapshot =
      entry.outcome === "unanswered"
        ? null
        : {
            accessibility: entry.permission === "accessibility" ? entry.outcome === "granted" : true,
            screenRecording: entry.permission === "screen-recording" ? entry.outcome === "granted" : true,
            waitedMs: entry.durationMs,
          };
    const classification = classifyHelperGrantRead(
      snapshot,
      entry.outcome === "unanswered"
        ? `consecutive_failures=${entry.consecutiveFailures}`
        : undefined,
    );
    const stateKey = JSON.stringify([
      entry.targetName,
      entry.permission,
      classification.kind,
      snapshot?.accessibility ?? null,
      snapshot?.screenRecording ?? null,
    ]);
    if (entry.outcome !== "unanswered" && stateKey === lastStateKey) {
      return;
    }
    lastStateKey = stateKey;
    write(formatGrantReadLog(entry.targetName, classification, snapshot));
  };
}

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
  const title = macPermissionTitle(permission);
  const label = escapeHtml(name);
  const waiting = escapeHtml(desktopText("permissionDrag", { name }));
  // The page runs no script: the preload swaps the header between these two lines.
  const unanswered = escapeHtml(desktopText("permissionUnanswered", { name }));
  return `<!doctype html><html lang="${getDesktopLocale()}"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">
<title>${escapeHtml(desktopText("permissionSetup", { permission: title }))}</title><style>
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
<button id="close" aria-label="${escapeHtml(desktopText("permissionClose"))}">×</button>
<header id="status" role="status" data-waiting="${waiting}" data-unanswered="${unanswered}">${waiting}</header>
<button id="app" draggable="true" aria-label="${escapeHtml(desktopText("permissionDragAria", { name }))}"><img src="${escapeHtml(icon)}" alt="" draggable="false">${label}<span>${escapeHtml(desktopText("permissionReveal"))}</span></button>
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

function resolveDisplayName(bundle: string, target?: MacPermissionTarget): string {
  const explicit = target?.name.trim();
  if (explicit) return explicit;
  const fallback = basename(bundle, ".app").trim();
  return fallback && fallback !== ".app" ? fallback : "GOAT";
}

export class MacPermissionHelper {
  private readonly electron: typeof Electron;
  private readonly watch: typeof watchMacSettingsWindow;
  private readonly timers: { setInterval: typeof setInterval; clearInterval: typeof clearInterval };
  private readonly onGrantRead: GrantReadLogger;

  constructor(
    electron: typeof Electron,
    watch: typeof watchMacSettingsWindow = watchMacSettingsWindow,
    timers: { setInterval: typeof setInterval; clearInterval: typeof clearInterval } = { setInterval, clearInterval },
    onGrantRead: GrantReadLogger = createDefaultGrantReadLogger(),
  ) {
    this.electron = electron;
    this.watch = watch;
    this.timers = timers;
    this.onGrantRead = onGrantRead;
  }

  private generation = 0;
  private window: Electron.BrowserWindow | undefined;

  close() {
    this.generation++;
    this.window?.destroy();
    this.window = undefined;
  }

  /** True only while the TCC guide window exists. App windows mounting IPC listeners are not this. */
  isOpen(): boolean {
    return this.window !== undefined && !this.window.isDestroyed();
  }

  async show(
    permission: MacPermission,
    preload: string,
    owner: Electron.BrowserWindow | null,
    iconPaths: readonly string[],
    isGranted: () => boolean | Promise<boolean>,
    target?: MacPermissionTarget,
    expired?: () => boolean,
    onGrantRead: GrantReadLogger | undefined = this.onGrantRead,
  ) {
    this.close();
    const generation = this.generation;
    const bundle = target?.bundlePath ?? macAppBundlePath(this.electron.app.getPath("exe"));
    const targetName = bundle ? resolveDisplayName(bundle, target) : (target?.name.trim() || "GOAT");

    const recordRead = (
      outcome: GrantReadLogEntry["outcome"],
      consecutiveFailures: number,
      startedAt: number,
    ) => {
      onGrantRead?.({
        permission,
        targetName,
        outcome,
        consecutiveFailures,
        durationMs: Math.max(0, Date.now() - startedAt),
      });
    };

    // A read that fails is not a grant that is off: the panel opens and counts it.
    let failures = 0;
    const initialStartedAt = Date.now();
    const alreadyGranted = await Promise.resolve()
      .then(isGranted)
      .then((granted) => {
        recordRead(granted ? "granted" : "missing", 0, initialStartedAt);
        return granted;
      })
      .catch(() => {
        failures = 1;
        recordRead("unanswered", failures, initialStartedAt);
        return false;
      });
    if (alreadyGranted) return false;
    if (generation !== this.generation || expired?.()) return false;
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
    if (!appIcon) throw new Error(desktopText("permissionIconMissing"));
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
      title: desktopText("permissionSetup", { permission: macPermissionTitle(permission) }),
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
      const startedAt = Date.now();
      try {
        const granted = await isGranted();
        failures = 0;
        recordRead(granted ? "granted" : "missing", 0, startedAt);
        if (window.isDestroyed()) return;
        if (granted) finish();
        else if (unanswered) say("waiting");
      } catch {
        failures += 1;
        recordRead("unanswered", failures, startedAt);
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
      await window.loadURL(
        `data:text/html;charset=utf-8,${encodeURIComponent(helperHtml(permission, icon.toDataURL(), targetName))}`,
      );
      if (expired?.()) {
        if (!window.isDestroyed()) window.destroy();
        return false;
      }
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
