import { DESKTOP_TEXT_EN, desktopText, desktopPluralId, getDesktopLocale, subscribeDesktopUiStrings, type DesktopTextId } from "../i18n/desktopText.ts";
// Floating Computer Use Mini-Popup HUD (Lane CM-4).
// Always-on-top, non-focus-stealing control pill shown while Computer Use is active on a desktop
// app or browser tab. Window flags and capture protection follow GOAT v1 PreviewSessionPopout.ts
// (@ aff016ec4486) and MacPermissionHelper.ts: type:"panel" on macOS, focusable:false,
// showInactive(), setAlwaysOnTop(true, "floating"), visibleOnAllWorkspaces with
// skipTransformProcessType:true, and setContentProtection(true).
//
// Positioned at bottom-center above the Dock so it never collides with Overlay.swift's normal-level
// 2px target window border or top-left target badge.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import type * as Electron from "electron";
import { IPC_CHANNELS } from "../ipcChannels.ts";

export const MINI_HUD_WIDTH = 516;
export const MINI_HUD_HEIGHT = 56;
export const MINI_HUD_BOTTOM_MARGIN = 20;
export const MINI_HUD_EDGE_PADDING = 8;
const MAX_DRAG_DELTA = 4_000;

export type MiniHudPhase = "acting" | "thinking" | "paused" | "needs_you";
export type MiniHudTargetKind = "desktop" | "browser";
export type MiniHudPendingAction = "pausing" | "resuming" | "taking_over" | "stopping";

export interface MiniHudState {
  readonly visible: boolean;
  readonly phase: MiniHudPhase;
  readonly targetKind: MiniHudTargetKind;
  readonly targetLabel: string;
  readonly actionSummary: string;
  readonly startedAtMs: number;
  readonly pausedAtMs?: number;
  readonly activeCount: number;
  readonly threadId?: string;
  readonly targetAppName?: string;
  readonly targetTabId?: string;
  readonly canResume: boolean;
  readonly escAvailable?: boolean;
  readonly pendingAction?: MiniHudPendingAction;
}

export type MiniHudAction =
  | { readonly kind: "pause" }
  | { readonly kind: "resume" }
  | { readonly kind: "take-over" }
  | { readonly kind: "stop" }
  | { readonly kind: "drag-delta"; readonly dx: number; readonly dy: number };

export interface MiniHudRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface MiniHudDisplay {
  readonly workArea: MiniHudRect;
}

export interface MiniHudScreen {
  getPrimaryDisplay(): MiniHudDisplay;
  getDisplayNearestPoint?(point: { x: number; y: number }): MiniHudDisplay;
  on?(event: "display-metrics-changed" | "display-removed", listener: () => void): void;
  removeListener?(event: "display-metrics-changed" | "display-removed", listener: () => void): void;
}

export interface MiniHudWebContents {
  readonly mainFrame: unknown;
  isDestroyed(): boolean;
  send(channel: string, payload: unknown): void;
  setZoomFactor?(factor: number): void;
  setWindowOpenHandler(handler: () => { action: "deny" }): void;
  on(event: "will-navigate" | "will-attach-webview", listener: (event: { preventDefault(): void }) => void): void;
}

export interface MiniHudWindow {
  readonly webContents: MiniHudWebContents;
  isDestroyed(): boolean;
  isVisible(): boolean;
  getBounds(): MiniHudRect;
  setBounds(bounds: MiniHudRect, animate?: boolean): void;
  setPosition?(x: number, y: number, animate?: boolean): void;
  setAlwaysOnTop(flag: boolean, level?: string): void;
  setVisibleOnAllWorkspaces?(
    visible: boolean,
    options?: { visibleOnFullScreen?: boolean; skipTransformProcessType?: boolean },
  ): void;
  setContentProtection?(enable: boolean): void;
  showInactive(): void;
  hide(): void;
  destroy(): void;
  loadURL(url: string): Promise<void>;
  once(event: "closed", listener: () => void): void;
}

export interface MiniHudElectron {
  readonly BrowserWindow: new (options: Electron.BrowserWindowConstructorOptions) => MiniHudWindow;
  readonly ipcMain: {
    on(channel: string, listener: (event: { sender: unknown; senderFrame: unknown }, payload: unknown) => void): void;
    removeListener(
      channel: string,
      listener: (event: { sender: unknown; senderFrame: unknown }, payload: unknown) => void,
    ): void;
  };
  readonly screen: MiniHudScreen;
}

export interface MiniHudActionHandlers {
  onPause(): void | Promise<void>;
  onResume(): void | Promise<void>;
  onTakeOver(): void | Promise<void>;
  onStop(): void | Promise<void>;
}

export interface MiniHudPlatformCapabilities {
  readonly platform: NodeJS.Platform;
  readonly isWayland: boolean;
  readonly captureExcluded: boolean;
  readonly programmaticPlacementSupported: boolean;
  readonly safeToDisplayFloating: boolean;
  readonly diagnostic: string | null;
}

export function resolveMiniHudPlatformCapabilities(
  platform: NodeJS.Platform = process.platform,
  env: Readonly<Record<string, string | undefined>> = process.env,
): MiniHudPlatformCapabilities {
  const sessionType = env["XDG_SESSION_TYPE"]?.trim().toLowerCase() ?? "";
  const isWayland =
    platform === "linux" &&
    (sessionType === "wayland" || (sessionType !== "x11" && Boolean(env["WAYLAND_DISPLAY"]?.trim())));
  const captureExcluded = platform === "darwin" || platform === "win32";
  const programmaticPlacementSupported = !isWayland;
  const safeToDisplayFloating = captureExcluded && programmaticPlacementSupported;
  let diagnostic: string | null = null;
  if (isWayland) {
    diagnostic =
      "Linux Wayland does not support capture exclusion or programmatic HUD placement; use the tray or GOAT Stop button.";
  } else if (!captureExcluded) {
    diagnostic =
      "Linux cannot exclude the floating Mini-HUD from screen captures; use the tray or GOAT Stop button.";
  }
  return {
    platform,
    isWayland,
    captureExcluded,
    programmaticPlacementSupported,
    safeToDisplayFloating,
    diagnostic,
  };
}

export interface ComputerUseMiniHudOptions {
  readonly electron: MiniHudElectron;
  readonly preload: string;
  readonly platform?: NodeJS.Platform;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly requireCaptureExclusion?: boolean;
  readonly enabled?: boolean;
  readonly handlers: MiniHudActionHandlers;
  readonly log?: (message: string) => void;
}

export const HIDDEN_MINI_HUD_STATE: MiniHudState = Object.freeze({
  visible: false,
  phase: "acting",
  targetKind: "desktop",
  targetLabel: "",
  actionSummary: "",
  startedAtMs: 0,
  activeCount: 0,
  canResume: false,
});

/** Formats an elapsed duration in ms as `m:ss` or `h:mm:ss`. */
export function formatElapsedDuration(elapsedMs: number): string {
  const totalSeconds = Math.max(0, Math.floor(elapsedMs / 1000));
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  const paddedSeconds = String(seconds).padStart(2, "0");
  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${paddedSeconds}`;
  }
  return `${minutes}:${paddedSeconds}`;
}

/** Clamps a Mini-HUD rectangle inside a display workArea with edge padding. */
export function clampMiniHudBounds(
  rect: MiniHudRect,
  workArea: MiniHudRect,
  padding = MINI_HUD_EDGE_PADDING,
): MiniHudRect {
  const width = Math.max(240, Math.min(rect.width, workArea.width));
  const height = Math.max(40, Math.min(rect.height, workArea.height));
  const minX = workArea.x + Math.min(padding, Math.max(0, Math.floor((workArea.width - width) / 2)));
  const maxX = workArea.x + workArea.width - width - Math.min(padding, Math.max(0, Math.floor((workArea.width - width) / 2)));
  const minY = workArea.y + Math.min(padding, Math.max(0, Math.floor((workArea.height - height) / 2)));
  const maxY = workArea.y + workArea.height - height - Math.min(padding, Math.max(0, Math.floor((workArea.height - height) / 2)));
  return {
    x: Math.round(Math.max(minX, Math.min(maxX, rect.x))),
    y: Math.round(Math.max(minY, Math.min(maxY, rect.y))),
    width: Math.round(width),
    height: Math.round(height),
  };
}

/**
 * Default floating Mini-HUD bounds: bottom-center above the Dock / taskbar within `workArea`,
 * clear of Overlay.swift's top-left target window status badge.
 */
export function computeMiniHudBounds(
  workArea: MiniHudRect,
  size: { readonly width: number; readonly height: number } = {
    width: MINI_HUD_WIDTH,
    height: MINI_HUD_HEIGHT,
  },
): MiniHudRect {
  const width = Math.min(size.width, workArea.width);
  const height = Math.min(size.height, workArea.height);
  const x = workArea.x + Math.round((workArea.width - width) / 2);
  const y = workArea.y + workArea.height - height - MINI_HUD_BOTTOM_MARGIN;
  return clampMiniHudBounds({ x, y, width, height }, workArea);
}

/** Applies a pointer drag delta and clamps the resulting bounds to the target display workArea. */
export function applyMiniHudDrag(
  current: MiniHudRect,
  dx: number,
  dy: number,
  workArea: MiniHudRect,
): MiniHudRect {
  return clampMiniHudBounds(
    {
      x: current.x + dx,
      y: current.y + dy,
      width: current.width,
      height: current.height,
    },
    workArea,
  );
}

/** Validates an untrusted IPC payload arriving from the Mini-HUD preload. */
export function parseMiniHudAction(value: unknown): MiniHudAction | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  if (v.kind === "pause" || v.kind === "resume" || v.kind === "take-over" || v.kind === "stop") {
    return { kind: v.kind };
  }
  if (
    v.kind === "drag-delta" &&
    typeof v.dx === "number" &&
    typeof v.dy === "number" &&
    Number.isFinite(v.dx) &&
    Number.isFinite(v.dy) &&
    Math.abs(v.dx) <= MAX_DRAG_DELTA &&
    Math.abs(v.dy) <= MAX_DRAG_DELTA
  ) {
    return { kind: "drag-delta", dx: Math.round(v.dx), dy: Math.round(v.dy) };
  }
  return null;
}

/** Reads the persisted Mini-HUD enabled preference (defaults to `true` when absent or corrupt). */
export function readMiniHudEnabledPref(file: string): boolean {
  try {
    const raw = JSON.parse(readFileSync(file, "utf8")) as Record<string, unknown>;
    return typeof raw.enabled === "boolean" ? raw.enabled : true;
  } catch {
    return true;
  }
}

/** Atomically persists the Mini-HUD enabled preference. */
export function writeMiniHudEnabledPref(file: string, enabled: boolean): void {
  mkdirSync(dirname(file), { recursive: true });
  const temp = `${file}.tmp`;
  writeFileSync(temp, JSON.stringify({ enabled }), "utf8");
  renameSync(temp, file);
}

/**
 * Calm, dark/light aware floating Mini-HUD markup.
 * Runs zero inline scripts (strict CSP `default-src 'none'; style-src 'unsafe-inline'`);
 * DOM updates, elapsed timer, drag deltas, and button clicks are owned by cua-mini-hud-preload.cts.
 */
const escapeHudText = (text: string): string => text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c] ?? c);
/** Translate the known local status labels at the UI boundary; host-provided summaries stay intact. */
function localizedHudLabel(value: string): string {
  const ids: readonly DesktopTextId[] = ["hudTarget", "hudActive", "hudWaiting", "hudPaused", "hudThinking", "hudControllingTab", "hudControllingApp", "hudBrowser", "hudOperatingTab", "hudScreenCell", "hudWaitingApproval", "hudTakeoverComplete"];
  const id = ids.find((key) => DESKTOP_TEXT_EN[key] === value);
  if (id) return desktopText(id);
  const activeApps = /^(\d+) apps? active$/.exec(value);
  if (activeApps) {
    const count = Number(activeApps[1]);
    return desktopText(desktopPluralId("hudAppActive", count), { count });
  }
  return value;
}

export function renderMiniHudHtml(): string {
  const t = (id: Parameters<typeof desktopText>[0]) => escapeHudText(desktopText(id));
  return `<!doctype html>
<html lang="${getDesktopLocale()}">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<title>${t("hudTitle")}</title>
<style>
:root {
  color-scheme: light dark;
  --surface: rgba(255, 255, 255, 0.94);
  --border: rgba(15, 23, 42, 0.11);
  --text: #0f172a;
  --muted: #526071;
  --subtle: rgba(15, 23, 42, 0.06);
  --subtle-hover: rgba(15, 23, 42, 0.11);
  --divider: rgba(15, 23, 42, 0.1);
  --stop-bg: rgba(220, 38, 38, 0.1);
  --stop-bg-hover: rgba(220, 38, 38, 0.17);
  --stop-fg: #b91c1c;
  --kbd-bg: rgba(220, 38, 38, 0.12);
  --active: #10b981;
  --active-ring: rgba(16, 185, 129, 0.24);
  --paused: #f59e0b;
  --paused-ring: rgba(245, 158, 11, 0.26);
  --shadow: 0 6px 20px rgba(15, 23, 42, 0.14), 0 1px 2px rgba(15, 23, 42, 0.08);
}
@media (prefers-color-scheme: dark) {
  :root {
    --surface: rgba(24, 24, 27, 0.94);
    --border: rgba(255, 255, 255, 0.13);
    --text: #f4f4f5;
    --muted: #a1a1aa;
    --subtle: rgba(255, 255, 255, 0.08);
    --subtle-hover: rgba(255, 255, 255, 0.14);
    --divider: rgba(255, 255, 255, 0.12);
    --stop-bg: rgba(239, 68, 68, 0.16);
    --stop-bg-hover: rgba(239, 68, 68, 0.26);
    --stop-fg: #fca5a5;
    --kbd-bg: rgba(252, 165, 165, 0.16);
    --active: #34d399;
    --active-ring: rgba(52, 211, 153, 0.24);
    --paused: #fbbf24;
    --paused-ring: rgba(251, 191, 36, 0.28);
    --shadow: 0 8px 24px rgba(0, 0, 0, 0.44), 0 1px 2px rgba(0, 0, 0, 0.28);
  }
}
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  width: 100%;
  height: 100%;
  background: transparent;
  overflow: hidden;
  user-select: none;
  -webkit-font-smoothing: antialiased;
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
}
body {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 4px;
}
#pill {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  height: 44px;
  padding: 0 8px 0 12px;
  border-radius: 999px;
  background: var(--surface);
  border: 1px solid var(--border);
  box-shadow: var(--shadow);
  color: var(--text);
  cursor: grab;
  backdrop-filter: blur(18px);
}
#pill[data-dragging="true"] {
  cursor: grabbing;
}
#dot {
  flex: 0 0 auto;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--active);
  box-shadow: 0 0 0 3px var(--active-ring);
}
#dot[data-phase="paused"],
#dot[data-phase="needs_you"] {
  background: var(--paused);
  box-shadow: 0 0 0 3px var(--paused-ring);
}
.meta {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  flex: 1 1 auto;
  font-size: 12.5px;
  line-height: 18px;
}
#target {
  flex: 0 1 auto;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 112px;
}
#sep {
  flex: 0 0 auto;
  color: var(--muted);
}
#summary {
  flex: 1 1 auto;
  min-width: 0;
  color: var(--muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
#count {
  flex: 0 0 auto;
  padding: 1px 5px;
  border-radius: 999px;
  background: var(--subtle);
  color: var(--muted);
  font-size: 10.5px;
  font-weight: 600;
  line-height: 14px;
}
#timer {
  flex: 0 0 auto;
  font-size: 11.5px;
  font-weight: 500;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
  padding-right: 2px;
}
.divider {
  flex: 0 0 auto;
  width: 1px;
  height: 18px;
  background: var(--divider);
}
.actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex: 0 0 auto;
}
button {
  appearance: none;
  border: 0;
  margin: 0;
  height: 28px;
  padding: 0 9px;
  border-radius: 999px;
  background: var(--subtle);
  color: var(--text);
  font: 500 12px/1 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  white-space: nowrap;
  transition: background-color 110ms ease, opacity 110ms ease;
}
button:hover:not(:disabled) {
  background: var(--subtle-hover);
}
button:disabled {
  opacity: 0.52;
  cursor: default;
}
button:focus-visible {
  outline: 2px solid #007aff;
  outline-offset: 1px;
}
button svg {
  width: 11px;
  height: 11px;
  flex: 0 0 auto;
}
#btn-stop {
  background: var(--stop-bg);
  color: var(--stop-fg);
  padding-right: 7px;
}
#btn-stop:hover:not(:disabled) {
  background: var(--stop-bg-hover);
}
.kbd {
  display: inline-flex;
  align-items: center;
  height: 16px;
  padding: 0 4px;
  border-radius: 4px;
  background: var(--kbd-bg);
  font-size: 10px;
  font-weight: 600;
  letter-spacing: 0.01em;
}
</style>
</head>
<body>
<div id="pill" role="region" aria-label="${t("hudControls")}" data-phase="acting" data-target-kind="desktop">
  <span id="dot" data-phase="acting" aria-hidden="true"></span>
  <div class="meta">
    <span id="target">${t("hudTarget")}</span>
    <span id="sep" aria-hidden="true">&middot;</span>
    <span id="summary">${t("hudActive")}</span>
    <span id="count" hidden></span>
  </div>
  <span id="timer" aria-label="${t("hudElapsed")}">0:00</span>
  <span class="divider" aria-hidden="true"></span>
  <div class="actions">
    <button id="btn-toggle" type="button" data-action="pause" aria-label="${t("hudPauseAria")}" data-pause-label="${t("hudPauseAria")}" data-resume-label="${t("hudResumeAria")}">
      <svg id="icon-pause" viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><rect x="2.2" y="2" width="2.6" height="8" rx="0.8"/><rect x="7.2" y="2" width="2.6" height="8" rx="0.8"/></svg>
      <svg id="icon-resume" viewBox="0 0 12 12" fill="currentColor" style="display:none" aria-hidden="true"><path d="M3 2.1c0-.5.55-.82.98-.57l6.4 3.9c.42.26.42.88 0 1.14l-6.4 3.9A.66.66 0 0 1 3 9.9V2.1Z"/></svg>
      <span id="btn-toggle-label" data-pause-label="${t("hudPause")}" data-resume-label="${t("hudResume")}">${t("hudPause")}</span>
    </button>
    <button id="btn-takeover" type="button" aria-label="${t("hudTakeOverAria")}">${t("hudTakeOver")}</button>
    <button id="btn-stop" type="button" aria-label="${t("hudStopAria")}">
      <svg viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><rect x="2.2" y="2.2" width="7.6" height="7.6" rx="1.8"/></svg>
      <span id="btn-stop-label">${t("hudStop")}</span>
      <span id="stop-esc" class="kbd" aria-hidden="true" hidden>Esc</span>
    </button>
  </div>
</div>
</body>
</html>`;
}

/**
 * Manages the always-on-top, non-focus-stealing Computer Use Mini-HUD window.
 * Independent of the main GOAT window so controls stay available when main is closed or hidden.
 */
export class ComputerUseMiniHud {
  private readonly electron: MiniHudElectron;
  private readonly preload: string;
  private readonly platform: NodeJS.Platform;
  private readonly capabilities: MiniHudPlatformCapabilities;
  private readonly requireCaptureExclusion: boolean;
  private readonly handlers: MiniHudActionHandlers;
  private readonly log: (message: string) => void;
  private readonly unsubscribeStrings: () => void;

  private enabled: boolean;
  private loggedCaptureGuard = false;
  private state: MiniHudState = HIDDEN_MINI_HUD_STATE;
  private window: MiniHudWindow | undefined;
  private loaded = false;
  private loadingPromise: Promise<void> | undefined;
  private generation = 0;
  private hideTimer: ReturnType<typeof setTimeout> | undefined;
  private destroyed = false;
  private customPosition: { x: number; y: number } | null = null;
  private ipcInstalled = false;

  private readonly onIpcAction = (
    event: { sender: unknown; senderFrame: unknown },
    payload: unknown,
  ): void => {
    const win = this.window;
    if (!win || win.isDestroyed()) return;
    if (event.sender !== win.webContents || event.senderFrame !== win.webContents.mainFrame) return;
    const action = parseMiniHudAction(payload);
    if (!action) return;
    if (action.kind === "drag-delta") {
      this.handleDragDelta(action.dx, action.dy);
      return;
    }
    this.dispatchAction(action.kind);
  };

  private readonly onDisplayChange = (): void => {
    this.reclampWindowPosition();
  };

  constructor(options: ComputerUseMiniHudOptions) {
    this.electron = options.electron;
    this.preload = options.preload;
    this.platform = options.platform ?? process.platform;
    this.capabilities = resolveMiniHudPlatformCapabilities(this.platform, options.env ?? process.env);
    this.requireCaptureExclusion = options.requireCaptureExclusion === true;
    this.enabled = options.enabled ?? true;
    this.handlers = options.handlers;
    this.log = options.log ?? (() => {});
    this.unsubscribeStrings = subscribeDesktopUiStrings(() => { if (this.state.visible && this.enabled) void this.ensureVisibleAndSync(); });
  }

  getCapabilities(): MiniHudPlatformCapabilities {
    return this.capabilities;
  }

  isEnabled(): boolean {
    return this.enabled;
  }

  getState(): MiniHudState {
    return this.state;
  }

  isVisible(): boolean {
    return Boolean(this.window && !this.window.isDestroyed() && this.window.isVisible());
  }

  /** Toggles whether the floating Mini-HUD may appear (default true). */
  setEnabled(enabled: boolean): void {
    if (this.destroyed || this.enabled === enabled) return;
    this.enabled = enabled;
    if (!enabled) {
      this.hideWindow();
    } else if (this.state.visible) {
      void this.ensureVisibleAndSync();
    }
  }

  /** Updates the HUD from the live host CUA state feed. */
  update(next: MiniHudState): void {
    if (this.destroyed) return;
    this.state = next;
    if (!next.visible || !this.enabled) {
      this.hideWindow();
      return;
    }
    void this.ensureVisibleAndSync();
  }

  /** Hides and tears down the floating HUD window so no hidden window lingers or blocks app quit. */
  hide(): void {
    this.state = HIDDEN_MINI_HUD_STATE;
    this.hideWindow();
  }

  /** Cleanly destroys the HUD window, IPC listeners, and display listeners on app quit. */
  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.unsubscribeStrings();
    this.generation += 1;
    this.state = HIDDEN_MINI_HUD_STATE;
    this.teardownWindow();
  }

  private removeListeners(): void {
    if (!this.ipcInstalled) return;
    this.electron.ipcMain.removeListener(IPC_CHANNELS.CUA_MINI_HUD_ACTION, this.onIpcAction);
    this.electron.screen.removeListener?.("display-metrics-changed", this.onDisplayChange);
    this.electron.screen.removeListener?.("display-removed", this.onDisplayChange);
    this.ipcInstalled = false;
  }

  private teardownWindow(): void {
    if (this.hideTimer !== undefined) clearTimeout(this.hideTimer);
    this.hideTimer = undefined;
    this.removeListeners();
    const win = this.window;
    this.window = undefined;
    this.loaded = false;
    this.loadingPromise = undefined;
    if (win && !win.isDestroyed()) {
      win.destroy();
    }
  }

  private hideWindow(): void {
    this.generation += 1;
    if (!this.window || this.window.isDestroyed()) return;
    this.window.hide();
    if (this.hideTimer === undefined) this.hideTimer = setTimeout(() => this.teardownWindow(), 3_000);
  }

  private targetBounds(): MiniHudRect {
    if (this.customPosition) {
      const display =
        this.electron.screen.getDisplayNearestPoint?.({
          x: this.customPosition.x + Math.round(MINI_HUD_WIDTH / 2),
          y: this.customPosition.y + Math.round(MINI_HUD_HEIGHT / 2),
        }) ?? this.electron.screen.getPrimaryDisplay();
      return clampMiniHudBounds(
        {
          x: this.customPosition.x,
          y: this.customPosition.y,
          width: MINI_HUD_WIDTH,
          height: MINI_HUD_HEIGHT,
        },
        display.workArea,
      );
    }
    return computeMiniHudBounds(this.electron.screen.getPrimaryDisplay().workArea);
  }

  private ensureListenersInstalled(): void {
    if (this.ipcInstalled) return;
    this.electron.ipcMain.on(IPC_CHANNELS.CUA_MINI_HUD_ACTION, this.onIpcAction);
    this.electron.screen.on?.("display-metrics-changed", this.onDisplayChange);
    this.electron.screen.on?.("display-removed", this.onDisplayChange);
    this.ipcInstalled = true;
  }

  private async ensureVisibleAndSync(): Promise<void> {
    if (this.destroyed || !this.enabled || !this.state.visible) return;
    if (this.requireCaptureExclusion && !this.capabilities.captureExcluded) {
      if (!this.loggedCaptureGuard && this.capabilities.diagnostic) {
        this.loggedCaptureGuard = true;
        this.log(`cua mini-hud suppressed: ${this.capabilities.diagnostic}`);
      }
      this.hideWindow();
      return;
    }
    if (this.hideTimer !== undefined) clearTimeout(this.hideTimer);
    this.hideTimer = undefined;
    this.ensureListenersInstalled();
    const generation = ++this.generation;

    let win = this.window;
    if (!win || win.isDestroyed()) {
      this.loaded = false;
      this.loadingPromise = undefined;
      const bounds = this.targetBounds();
      const created = new this.electron.BrowserWindow({
        width: bounds.width,
        height: bounds.height,
        ...(this.capabilities.programmaticPlacementSupported ? { x: bounds.x, y: bounds.y } : {}),
        show: false,
        frame: false,
        transparent: true,
        backgroundColor: "#00000000",
        hasShadow: true,
        resizable: false,
        minimizable: false,
        maximizable: false,
        fullscreenable: false,
        focusable: false,
        alwaysOnTop: true,
        skipTaskbar: true,
        title: desktopText("hudTitle"),
        ...(this.platform === "darwin" ? { type: "panel" as const } : {}),
        webPreferences: {
          preload: this.preload,
          sandbox: true,
          contextIsolation: true,
          nodeIntegration: false,
        },
      });
      win = created;
      this.window = created;
      created.setAlwaysOnTop(true, "floating");
      if (this.platform === "darwin") {
        // skipTransformProcessType keeps GOAT visible in the macOS Dock (v1 PreviewSessionPopout.ts:167).
        created.setVisibleOnAllWorkspaces?.(true, {
          visibleOnFullScreen: true,
          skipTransformProcessType: true,
        });
      } else if (this.platform === "linux" && !this.capabilities.isWayland) {
        created.setVisibleOnAllWorkspaces?.(true, { visibleOnFullScreen: true });
      }
      if (this.capabilities.captureExcluded) {
        // Excludes the floating Mini-HUD from screen captures (NSWindow.sharingType on macOS, WDA_EXCLUDEFROMCAPTURE on Windows).
        created.setContentProtection?.(true);
      }
      created.webContents.setZoomFactor?.(1);
      created.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
      created.webContents.on("will-navigate", (event) => event.preventDefault());
      created.webContents.on("will-attach-webview", (event) => event.preventDefault());
      // Never intercept `close`: Electron must be able to close the frameless HUD during app quit
      // so `will-quit` fires cleanly on every platform.
      created.once("closed", () => {
        if (this.window === created) {
          if (this.hideTimer !== undefined) clearTimeout(this.hideTimer);
          this.hideTimer = undefined;
          this.window = undefined;
          this.loaded = false;
          this.loadingPromise = undefined;
          this.removeListeners();
        }
      });

      const dataUrl = `data:text/html;charset=utf-8,${encodeURIComponent(renderMiniHudHtml())}`;
      this.loadingPromise = created.loadURL(dataUrl).then(
        () => {
          if (this.window === created && !created.isDestroyed()) {
            this.loaded = true;
          }
        },
        (error: unknown) => {
          this.log(`cua mini-hud failed to load: ${String(error)}`);
          if (this.window === created) {
            this.window = undefined;
            this.loaded = false;
            this.loadingPromise = undefined;
          }
          if (!created.isDestroyed()) created.destroy();
        },
      );
    }

    if (this.loadingPromise && !this.loaded) {
      await this.loadingPromise;
    }
    if (
      this.destroyed ||
      !this.enabled ||
      !this.state.visible ||
      generation !== this.generation ||
      !this.window ||
      this.window.isDestroyed() ||
      !this.loaded
    ) {
      return;
    }

    this.reclampWindowPosition();
    this.window.webContents.send(IPC_CHANNELS.CUA_MINI_HUD_STATE, {
      ...this.state,
      targetLabel: localizedHudLabel(this.state.targetLabel),
      actionSummary: localizedHudLabel(this.state.actionSummary),
      uiStrings: {
        controls: desktopText("hudControls"), elapsed: desktopText("hudElapsed"),
        pauseAria: desktopText("hudPauseAria"), resumeAria: desktopText("hudResumeAria"),
        pause: desktopText("hudPause"), resume: desktopText("hudResume"),
        takeoverAria: desktopText("hudTakeOverAria"), takeover: desktopText("hudTakeOver"),
        stopAria: desktopText("hudStopAria"), stop: desktopText("hudStop"),
      },
    });
    if (!this.window.isVisible()) {
      // NEVER call show() or focus(): the Mini-HUD must never steal focus from the target app.
      this.window.showInactive();
    }
  }

  private reclampWindowPosition(): void {
    if (!this.capabilities.programmaticPlacementSupported) return;
    const win = this.window;
    if (!win || win.isDestroyed()) return;
    const desired = this.targetBounds();
    const current = win.getBounds();
    if (
      current.x !== desired.x ||
      current.y !== desired.y ||
      current.width !== desired.width ||
      current.height !== desired.height
    ) {
      win.setBounds(desired, false);
    }
  }

  private handleDragDelta(dx: number, dy: number): void {
    if (!this.capabilities.programmaticPlacementSupported) return;
    const win = this.window;
    if (!win || win.isDestroyed()) return;
    const current = win.getBounds();
    const probePoint = {
      x: current.x + dx + Math.round(current.width / 2),
      y: current.y + dy + Math.round(current.height / 2),
    };
    const display =
      this.electron.screen.getDisplayNearestPoint?.(probePoint) ??
      this.electron.screen.getPrimaryDisplay();
    const next = applyMiniHudDrag(current, dx, dy, display.workArea);
    this.customPosition = { x: next.x, y: next.y };
    if (win.setPosition) {
      win.setPosition(next.x, next.y, false);
    } else {
      win.setBounds(next, false);
    }
  }

  private dispatchAction(kind: "pause" | "resume" | "take-over" | "stop"): void {
    const run =
      kind === "pause"
        ? () => this.handlers.onPause()
        : kind === "resume"
          ? () => this.handlers.onResume()
          : kind === "take-over"
            ? () => this.handlers.onTakeOver()
            : () => this.handlers.onStop();
    void Promise.resolve()
      .then(run)
      .catch((error: unknown) => {
        this.log(`cua mini-hud action ${kind} failed: ${String(error)}`);
      });
  }
}
