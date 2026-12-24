// Wires the automatic stage (autoStageCoordinator.ts) to GOAT's main window, the host and the person's switch.
// Off until a person turns it on in Settings, and macOS only: only that helper can place another app's window.
import { readFileSync } from "node:fs";
import type { BrowserWindow } from "electron";
import { writeFileAtomicGraceful } from "../app/enospcFallback.ts";
import { MIN_MAIN_WINDOW_SIZE, type DesktopWindowBounds } from "../settings/DesktopAppSettings.ts";
import { autoStagedWindows } from "../window/autoStagedWindows.ts";
import type { DisplayBounds } from "../window/DesktopWindowBounds.ts";
import { isManuallyTiled } from "../window/stageModeTiling.ts";
import { createAutoStageCoordinator, type GoatWindowPort } from "./autoStageCoordinator.ts";
import type { CuaHostTarget, CuaSafetyBridge } from "./cuaSafetyBridge.ts";
import { createStageHostLink } from "./stageHostLink.ts";

export interface AutoStageState {
  readonly supported: boolean;
  readonly enabled: boolean;
}

export interface AutoStageControl {
  state(): AutoStageState;
  /** Answers the state that is now saved. */
  setEnabled(enabled: boolean): AutoStageState;
}

type StageableWindow = Pick<
  BrowserWindow,
  "isDestroyed" | "isVisible" | "isMinimized" | "isFullScreen" | "isMaximized" | "getBounds" | "setBounds" | "getMinimumSize" | "setMinimumSize"
>;

export interface AutoStageGlueDeps {
  readonly platform: NodeJS.Platform;
  readonly settingsFile: string;
  readonly mainWindow: () => StageableWindow | undefined;
  readonly workAreaFor: (bounds: DesktopWindowBounds) => DisplayBounds;
  readonly log: (line: string) => void;
  readonly fetch?: typeof globalThis.fetch;
  readonly setTimer?: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimer?: (handle: unknown) => void;
}

function goatWindowPort(win: StageableWindow | undefined): GoatWindowPort | null {
  if (!win || win.isDestroyed() || !win.isVisible() || win.isMinimized() || win.isFullScreen() || win.isMaximized()) return null;
  if (isManuallyTiled(win)) return null;
  const [minWidth = MIN_MAIN_WINDOW_SIZE.width, minHeight = MIN_MAIN_WINDOW_SIZE.height] = win.getMinimumSize();
  let last = win.getBounds();
  return {
    bounds: () => (win.isDestroyed() ? last : (last = win.getBounds())),
    stage(bounds, before) {
      if (win.isDestroyed()) return;
      autoStagedWindows.set(win, before);
      win.setMinimumSize(Math.min(minWidth, bounds.width), Math.min(minHeight, bounds.height));
      win.setBounds(bounds);
    },
    unstage(bounds) {
      autoStagedWindows.delete(win);
      if (win.isDestroyed()) return;
      if (bounds !== null && !win.isFullScreen()) win.setBounds(bounds);
      win.setMinimumSize(minWidth, minHeight);
    },
  };
}

function readEnabled(file: string): boolean {
  try {
    return (JSON.parse(readFileSync(file, "utf8")) as { enabled?: unknown }).enabled === true;
  } catch {
    return false;
  }
}

/** The safety bridge, which also tells the stage about the host and the app's end. */
export function withAutoStage(bridge: CuaSafetyBridge, deps: AutoStageGlueDeps): CuaSafetyBridge & { readonly autoStage: AutoStageControl } {
  const supported = deps.platform === "darwin";
  let enabled = supported && readEnabled(deps.settingsFile);
  let host: CuaHostTarget | null = null;
  const setTimer = deps.setTimer ?? ((callback, delayMs) => setTimeout(callback, delayMs).unref());
  const clearTimer = deps.clearTimer ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const link = createStageHostLink({
    onForeground: (target) => stage.setForeground(target),
    fetch: deps.fetch ?? ((...args) => globalThis.fetch(...args)),
    setTimer,
    clearTimer,
    log: deps.log,
  });
  const stage = createAutoStageCoordinator({
    goatWindow: () => goatWindowPort(deps.mainWindow()),
    workAreaFor: deps.workAreaFor,
    place: link.place,
    restore: link.restore,
    setTimer,
    clearTimer,
  });
  stage.setEnabled(enabled);
  return {
    ...bridge,
    updateHost(target) {
      bridge.updateHost(target);
      if (host?.port === target?.port && host?.token === target?.token) return;
      host = target;
      link.update(host, enabled);
    },
    dispose() {
      stage.dispose();
      link.update(null, false);
      bridge.dispose();
    },
    autoStage: {
      state: () => ({ supported, enabled }),
      setEnabled(next) {
        if (!supported || next === enabled) return { supported, enabled };
        const saved = writeFileAtomicGraceful(deps.settingsFile, JSON.stringify({ enabled: next }), {
          onDiskFull: () => deps.log("auto-stage: disk full, the choice was not saved"),
        });
        if (!saved.ok) return { supported, enabled };
        enabled = next;
        stage.setEnabled(enabled);
        link.update(host, enabled);
        return { supported, enabled };
      },
    },
  };
}
