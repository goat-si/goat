// Electron OS tiling Stage Mode controller (PRD Part 6).
// Pure bounds math + pre-stage window snapshot/restore; zero focus-stealing APIs (os-side-effect-apis: 0).
import { MIN_MAIN_WINDOW_SIZE, type DesktopWindowBounds } from "../settings/DesktopAppSettings.ts";
import { fitsWithinDisplays, type DisplayBounds } from "./DesktopWindowBounds.ts";
import { resolveInitialMainWindowBounds } from "./mainWindowPlacement.ts";

export type StageModeTilingPreset = "split-left" | "split-right" | "focus-stage" | "restore";

export interface StageModeTilingRequest {
  readonly preset: StageModeTilingPreset;
}

export interface StageModeTilingState {
  readonly active: boolean;
  readonly preset: StageModeTilingPreset | null;
  readonly applied: boolean;
  readonly reason?: "fullscreen" | "no_window" | "invalid_preset";
}

export interface TileableWindowPort {
  isDestroyed(): boolean;
  isFullScreen(): boolean;
  isMaximized(): boolean;
  getBounds(): DesktopWindowBounds;
  setBounds(bounds: DesktopWindowBounds, animate?: boolean): void;
  unmaximize(): void;
  maximize(): void;
  once(event: "closed", listener: () => void): unknown;
}

interface SavedWindowGeometry {
  readonly bounds: DesktopWindowBounds;
  readonly maximized: boolean;
}

const VALID_PRESETS: ReadonlySet<string> = new Set<StageModeTilingPreset>([
  "split-left",
  "split-right",
  "focus-stage",
  "restore",
]);

/** Validates an IPC request from the untrusted renderer (closed 4-preset enum only, never raw coordinates). */
export function parseStageModeTilingRequest(raw: unknown): StageModeTilingRequest | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const preset = (raw as Record<string, unknown>)["preset"];
  if (typeof preset !== "string" || !VALID_PRESETS.has(preset)) return null;
  return { preset: preset as StageModeTilingPreset };
}

/** Computes OS tiling bounds inside `workArea`, clamped to `MIN_MAIN_WINDOW_SIZE` and display limits. */
export function computeStageModeBounds(
  workArea: DisplayBounds,
  preset: Exclude<StageModeTilingPreset, "restore">,
): DesktopWindowBounds {
  const safeW = Math.max(MIN_MAIN_WINDOW_SIZE.width, Math.floor(workArea.width));
  const safeH = Math.max(MIN_MAIN_WINDOW_SIZE.height, Math.floor(workArea.height));
  if (preset === "focus-stage") {
    const width = Math.min(safeW, Math.max(MIN_MAIN_WINDOW_SIZE.width, Math.round(workArea.width * 0.84)));
    const height = Math.min(safeH, Math.max(MIN_MAIN_WINDOW_SIZE.height, Math.round(workArea.height * 0.88)));
    const x = Math.round(workArea.x + Math.max(0, (workArea.width - width) / 2));
    const y = Math.round(workArea.y + Math.max(0, (workArea.height - height) / 2));
    return { x, y, width, height };
  }
  // Default split ratio: 38% GOAT Stage rail/chat, leaving 62% of the display for the target OS app.
  const splitWidth = Math.min(
    Math.floor(workArea.width),
    Math.max(MIN_MAIN_WINDOW_SIZE.width, Math.round(workArea.width * 0.38)),
  );
  const height = Math.min(Math.floor(workArea.height), safeH);
  const x =
    preset === "split-left"
      ? Math.round(workArea.x)
      : Math.round(workArea.x + Math.max(0, workArea.width - splitWidth));
  return { x, y: Math.round(workArea.y), width: splitWidth, height };
}

export interface StageModeTilingController {
  apply(win: TileableWindowPort | null, preset: StageModeTilingPreset): StageModeTilingState;
  getState(win: TileableWindowPort | null): StageModeTilingState;
}

export function createStageModeTilingController(deps: {
  readonly getWorkAreaForBounds: (bounds: DesktopWindowBounds) => DisplayBounds;
  readonly getAllWorkAreas: () => readonly DisplayBounds[];
}): StageModeTilingController {
  const saved = new WeakMap<TileableWindowPort, SavedWindowGeometry>();
  const activePreset = new WeakMap<TileableWindowPort, Exclude<StageModeTilingPreset, "restore">>();
  const closeHooked = new WeakSet<TileableWindowPort>();

  const trackClose = (win: TileableWindowPort) => {
    if (closeHooked.has(win)) return;
    closeHooked.add(win);
    win.once("closed", () => {
      saved.delete(win);
      activePreset.delete(win);
    });
  };

  return {
    getState(win) {
      if (!win || win.isDestroyed()) {
        return { active: false, preset: null, applied: false, reason: "no_window" };
      }
      const preset = activePreset.get(win) ?? null;
      return { active: preset !== null, preset, applied: true };
    },
    apply(win, preset) {
      if (!win || win.isDestroyed()) {
        return { active: false, preset: null, applied: false, reason: "no_window" };
      }
      if (win.isFullScreen()) {
        const current = activePreset.get(win) ?? null;
        return { active: current !== null, preset: current, applied: false, reason: "fullscreen" };
      }
      if (preset === "restore") {
        const prior = saved.get(win);
        saved.delete(win);
        activePreset.delete(win);
        if (!prior) {
          return { active: false, preset: null, applied: true };
        }
        const displays = deps.getAllWorkAreas();
        const safeBounds = fitsWithinDisplays(prior.bounds, displays)
          ? prior.bounds
          : resolveInitialMainWindowBounds(prior.bounds, displays);
        if ("x" in safeBounds) {
          win.setBounds(safeBounds, true);
        }
        if (prior.maximized) {
          win.maximize();
        }
        return { active: false, preset: null, applied: true };
      }
      trackClose(win);
      if (!saved.has(win)) {
        saved.set(win, { bounds: win.getBounds(), maximized: win.isMaximized() });
      }
      if (win.isMaximized()) {
        win.unmaximize();
      }
      const workArea = deps.getWorkAreaForBounds(win.getBounds());
      const nextBounds = computeStageModeBounds(workArea, preset);
      win.setBounds(nextBounds, true);
      activePreset.set(win, preset);
      return { active: true, preset, applied: true };
    },
  };
}
