// Recessed Precision Desktop Electron Native Material Policy (INV-06 / INV-10):
// Windows stay 100% opaque by default (liquid-glass OFF). Native macOS vibrancy and Windows 11 Mica
// activate only on explicit opt-in + verified OS capability + passing accessibility/safe-mode/lifecycle
// guards, with zero stacked CSS backdrop blur and safe fallback to solid #0B0B0D / #F1F2F4 (or the kept
// palette background via DesktopWindowAppearance).
// Pure Electron-runtime-free module (no runtime @goat2/contracts or Effect imports) for desktop boot budget.
import { release as osRelease } from "node:os";
import type * as Electron from "electron";
import {
  getInitialWindowBackgroundColor,
  isDarkWindowBackground,
  normalizeWindowBackground,
  syncTitleBarOverlay,
  type KeptWindowBackground,
} from "./DesktopWindowAppearance.ts";

export type DesktopWindowMaterialKind = "none" | "macos-glass" | "windows-mica";

export type DesktopWindowMaterialCapability =
  | { readonly supported: true; readonly material: "macos-glass" | "windows-mica" }
  | { readonly supported: false; readonly reason: "platform" | "os-version" | "api-unavailable" };

export type DesktopWindowMaterialReason =
  | "active"
  | "off"
  | "opaque"
  | "accessibility"
  | "unrevealed"
  | "fullscreen"
  | "unsupported"
  | "native-failed"
  | "restart";

export type DesktopAppearancePreset = "default" | "liquid-glass";

export interface DesktopWindowMaterialPreference {
  readonly desktopSystemMaterialEnabled: boolean;
  readonly appearancePreset: DesktopAppearancePreset;
  readonly glassOpacity: number;
}

export interface DesktopWindowMaterialResolution {
  readonly applied: DesktopWindowMaterialKind;
  readonly reason: DesktopWindowMaterialReason;
  /** Always false when native material is active or default opaque mode is used (zero stacked blur). */
  readonly allowCssBackdropBlur: boolean;
}

export interface DesktopWindowMaterialState {
  readonly revision: number;
  readonly capability: DesktopWindowMaterialCapability;
  readonly enabled: boolean;
  readonly applied: DesktopWindowMaterialKind;
  readonly reducedTransparency: boolean;
  readonly highContrast: boolean;
  readonly reason: DesktopWindowMaterialReason;
  readonly allowCssBackdropBlur: boolean;
}

export interface DesktopWindowMaterialProbeInput {
  readonly platform: NodeJS.Platform;
  readonly macOSMajor: number | null;
  readonly windowsBuild: number | null;
  readonly hasVibrancyApi: boolean;
  readonly hasBackgroundMaterialApi: boolean;
}

export interface DesktopWindowMaterialResolveInput {
  readonly capability: DesktopWindowMaterialCapability;
  readonly preference: DesktopWindowMaterialPreference;
  readonly safeMode: boolean;
  readonly reducedTransparency: boolean;
  readonly highContrast: boolean;
  readonly restartRequired: boolean;
  readonly revealed: boolean;
  readonly fullscreen: boolean;
}

export interface DesktopWindowMaterialWindowLike {
  isDestroyed(): boolean;
  setBackgroundColor(backgroundColor: string): void;
  setVibrancy?(type: Electron.BrowserWindowConstructorOptions["vibrancy"] | null): void;
  setBackgroundMaterial?(material: "auto" | "none" | "mica" | "acrylic" | "tabbed"): void;
  setTitleBarOverlay?(options: Electron.TitleBarOverlay): void;
}

export const DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE: DesktopWindowMaterialPreference = Object.freeze({
  desktopSystemMaterialEnabled: false,
  appearancePreset: "default",
  glassOpacity: 80,
});

const MIN_MACOS_VIBRANCY_MAJOR = 14;
const MIN_WINDOWS_MICA_BUILD = 22621;
const TRANSPARENT_MACOS_BACKING = "#00000000";

function parseMajorVersion(raw: string | null | undefined): number | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!/^\d+(?:\.\d+)*$/u.test(trimmed)) return null;
  const major = Number(trimmed.split(".")[0]);
  return Number.isSafeInteger(major) ? major : null;
}

function parseWindowsBuild(raw: string | null | undefined): number | null {
  if (typeof raw !== "string") return null;
  const parts = raw.trim().split(".");
  if (parts.length < 3) return null;
  const build = Number(parts[2]);
  return Number.isSafeInteger(build) && build > 0 ? build : null;
}

export function isDesktopWindowMaterialRequested(preference: DesktopWindowMaterialPreference): boolean {
  return preference.desktopSystemMaterialEnabled || preference.appearancePreset === "liquid-glass";
}

/**
 * Probes OS and Electron API capability without loading native FFI addons.
 * - macOS: requires macOS 14+ and BrowserWindow.prototype.setVibrancy (native Electron vibrancy).
 * - Windows: requires Windows 11 22H2+ (build >= 22621, matching GOAT 1) and setBackgroundMaterial.
 * - Linux and other OSes: always unsupported to prevent X11/Wayland compositor bleed.
 */
export function probeDesktopWindowMaterialCapability(
  input: DesktopWindowMaterialProbeInput,
): DesktopWindowMaterialCapability {
  if (input.platform === "darwin") {
    if (input.macOSMajor === null || input.macOSMajor < MIN_MACOS_VIBRANCY_MAJOR) {
      return { supported: false, reason: "os-version" };
    }
    if (!input.hasVibrancyApi) {
      return { supported: false, reason: "api-unavailable" };
    }
    return { supported: true, material: "macos-glass" };
  }
  if (input.platform === "win32") {
    if (input.windowsBuild === null || input.windowsBuild < MIN_WINDOWS_MICA_BUILD) {
      return { supported: false, reason: "os-version" };
    }
    if (!input.hasBackgroundMaterialApi) {
      return { supported: false, reason: "api-unavailable" };
    }
    return { supported: true, material: "windows-mica" };
  }
  return { supported: false, reason: "platform" };
}

export function probeRuntimeWindowMaterialCapability(input: {
  readonly platform: NodeJS.Platform;
  readonly browserWindowProto: { readonly setVibrancy?: unknown; readonly setBackgroundMaterial?: unknown } | undefined;
  readonly getSystemVersion?: (() => string) | undefined;
  readonly release?: string | undefined;
}): DesktopWindowMaterialCapability {
  let macOSMajor: number | null = null;
  if (input.platform === "darwin" && typeof input.getSystemVersion === "function") {
    try {
      macOSMajor = parseMajorVersion(input.getSystemVersion());
    } catch {
      macOSMajor = null;
    }
  }
  const windowsBuild = input.platform === "win32" ? parseWindowsBuild(input.release ?? osRelease()) : null;
  return probeDesktopWindowMaterialCapability({
    platform: input.platform,
    macOSMajor,
    windowsBuild,
    hasVibrancyApi: typeof input.browserWindowProto?.setVibrancy === "function",
    hasBackgroundMaterialApi: typeof input.browserWindowProto?.setBackgroundMaterial === "function",
  });
}

/**
 * Evaluates native material policy in strict fail-closed precedence order (matching GOAT 1 materialPolicy.ts):
 * unsupported -> off (incl. safe-mode) -> accessibility -> opaque (100%) -> restart -> unrevealed -> fullscreen -> active.
 */
export function resolveDesktopWindowMaterial(
  input: DesktopWindowMaterialResolveInput,
): DesktopWindowMaterialResolution {
  if (!input.capability.supported) {
    return { applied: "none", reason: "unsupported", allowCssBackdropBlur: false };
  }
  if (input.safeMode || !isDesktopWindowMaterialRequested(input.preference)) {
    return { applied: "none", reason: "off", allowCssBackdropBlur: false };
  }
  if (input.reducedTransparency || input.highContrast) {
    return { applied: "none", reason: "accessibility", allowCssBackdropBlur: false };
  }
  if (input.preference.glassOpacity >= 100) {
    return { applied: "none", reason: "opaque", allowCssBackdropBlur: false };
  }
  if (input.restartRequired) {
    return { applied: "none", reason: "restart", allowCssBackdropBlur: false };
  }
  if (!input.revealed) {
    return { applied: "none", reason: "unrevealed", allowCssBackdropBlur: false };
  }
  if (input.fullscreen) {
    return { applied: "none", reason: "fullscreen", allowCssBackdropBlur: false };
  }
  return {
    applied: input.capability.material,
    reason: "active",
    allowCssBackdropBlur: false,
  };
}

export type WindowMaterialConstructorOptions = Pick<
  Electron.BrowserWindowConstructorOptions,
  "backgroundColor" | "vibrancy" | "visualEffectState" | "backgroundMaterial"
>;

/**
 * Computes safe BrowserWindow constructor options.
 * Default opaque mode returns only `{ backgroundColor }` (solid #0B0B0D / #F1F2F4 or kept palette background).
 * Native vibrancy / Mica constructor properties are attached strictly when opt-in + capability + guards pass.
 */
export function getWindowMaterialConstructorOptions(input: {
  readonly shouldUseDarkColors: boolean;
  readonly keptBackground: KeptWindowBackground | null;
  readonly capability: DesktopWindowMaterialCapability;
  readonly preference: DesktopWindowMaterialPreference;
  readonly safeMode: boolean;
  readonly reducedTransparency: boolean;
  readonly highContrast: boolean;
}): WindowMaterialConstructorOptions {
  const solidBackground = getInitialWindowBackgroundColor(
    input.shouldUseDarkColors,
    input.safeMode ? null : input.keptBackground,
  );
  const resolution = resolveDesktopWindowMaterial({
    capability: input.capability,
    preference: input.preference,
    safeMode: input.safeMode,
    reducedTransparency: input.reducedTransparency,
    highContrast: input.highContrast,
    restartRequired: false,
    revealed: true,
    fullscreen: false,
  });
  if (resolution.applied === "macos-glass") {
    return {
      backgroundColor: TRANSPARENT_MACOS_BACKING,
      vibrancy: "under-window",
      visualEffectState: "followWindow",
    };
  }
  if (resolution.applied === "windows-mica") {
    return {
      backgroundColor: solidBackground,
      backgroundMaterial: "mica",
    };
  }
  return { backgroundColor: solidBackground };
}

function clearNativeMaterial(
  win: DesktopWindowMaterialWindowLike,
  platform: NodeJS.Platform,
  solidBackground: string,
  shouldUseDarkColors: boolean,
): void {
  try {
    if (platform === "darwin") win.setVibrancy?.(null);
    else if (platform === "win32") win.setBackgroundMaterial?.("none");
  } catch {
    // Clearing material on an OS/window without active native material is best-effort.
  }
  win.setBackgroundColor(solidBackground);
  if (platform !== "darwin") {
    const dark = isDarkWindowBackground(solidBackground) ?? shouldUseDarkColors;
    syncTitleBarOverlay(win as unknown as Electron.BrowserWindow, dark, platform);
  }
}

export interface DesktopWindowMaterialController {
  getState(): DesktopWindowMaterialState;
  isTranslucentActive(): boolean;
  setPreference(preference: DesktopWindowMaterialPreference): DesktopWindowMaterialState;
  setRevealed(revealed: boolean): DesktopWindowMaterialState;
  setFullscreen(fullscreen: boolean): DesktopWindowMaterialState;
  setAccessibility(next: {
    readonly reducedTransparency: boolean;
    readonly highContrast: boolean;
    readonly shouldUseDarkColors?: boolean;
  }): DesktopWindowMaterialState;
  setSolidBackground(rawColor: unknown): void;
  subscribe(listener: (state: DesktopWindowMaterialState) => void): () => void;
  sync(): DesktopWindowMaterialState;
}

/**
 * Per-window native material lifecycle controller:
 * - Defaults to 100% opaque solid backing (#0B0B0D / #F1F2F4 or kept palette background).
 * - Applies macOS vibrancy or Windows Mica only when opted in and all guards pass.
 * - Reverts cleanly to solid opaque backing (and restores Windows WCO symbol contrast) on opt-out,
 *   accessibility changes, fullscreen, or native API failure.
 */
export function createDesktopWindowMaterialController(deps: {
  readonly win: DesktopWindowMaterialWindowLike;
  readonly platform: NodeJS.Platform;
  readonly capability: DesktopWindowMaterialCapability;
  readonly safeMode: boolean;
  readonly initialPreference?: DesktopWindowMaterialPreference;
  readonly initialShouldUseDarkColors: boolean;
  readonly initialKeptBackground?: KeptWindowBackground | null;
  readonly initialReducedTransparency?: boolean;
  readonly initialHighContrast?: boolean;
  readonly initialRevealed?: boolean;
  readonly initialFullscreen?: boolean;
  readonly log?: (line: string) => void;
}): DesktopWindowMaterialController {
  let preference: DesktopWindowMaterialPreference =
    deps.initialPreference ?? DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE;
  let shouldUseDarkColors = deps.initialShouldUseDarkColors;
  let keptBackground: KeptWindowBackground | null = deps.initialKeptBackground ?? null;
  let revealed = deps.initialRevealed ?? false;
  let fullscreen = deps.initialFullscreen ?? false;
  let reducedTransparency = deps.initialReducedTransparency ?? false;
  let highContrast = deps.initialHighContrast ?? false;
  let appliedOnWindow: DesktopWindowMaterialKind = "none";
  let revision = 0;

  const listeners = new Set<(state: DesktopWindowMaterialState) => void>();

  const currentSolidBackground = (): string =>
    getInitialWindowBackgroundColor(shouldUseDarkColors, deps.safeMode ? null : keptBackground);

  const buildState = (
    applied: DesktopWindowMaterialKind,
    reason: DesktopWindowMaterialReason,
  ): DesktopWindowMaterialState =>
    Object.freeze({
      revision,
      capability: deps.capability,
      enabled: !deps.safeMode && isDesktopWindowMaterialRequested(preference),
      applied,
      reducedTransparency,
      highContrast,
      reason,
      allowCssBackdropBlur: false,
    });

  let state: DesktopWindowMaterialState = buildState("none", deps.capability.supported ? "off" : "unsupported");

  const publish = (nextApplied: DesktopWindowMaterialKind, nextReason: DesktopWindowMaterialReason) => {
    const nextEnabled = !deps.safeMode && isDesktopWindowMaterialRequested(preference);
    const unchanged =
      state.applied === nextApplied &&
      state.reason === nextReason &&
      state.enabled === nextEnabled &&
      state.reducedTransparency === reducedTransparency &&
      state.highContrast === highContrast;
    if (unchanged) return state;
    revision += 1;
    state = buildState(nextApplied, nextReason);
    for (const listener of [...listeners]) {
      try {
        listener(state);
      } catch {
        // One subscriber's error never blocks window material transitions.
      }
    }
    return state;
  };

  const sync = (): DesktopWindowMaterialState => {
    const resolved = resolveDesktopWindowMaterial({
      capability: deps.capability,
      preference,
      safeMode: deps.safeMode,
      reducedTransparency,
      highContrast,
      restartRequired: false,
      revealed,
      fullscreen,
    });
    if (deps.win.isDestroyed()) {
      appliedOnWindow = "none";
      return publish("none", resolved.reason);
    }

    const solidBackground = currentSolidBackground();

    if (resolved.applied === "none") {
      if (appliedOnWindow !== "none") {
        clearNativeMaterial(deps.win, deps.platform, solidBackground, shouldUseDarkColors);
        appliedOnWindow = "none";
      }
      return publish("none", resolved.reason);
    }

    try {
      if (resolved.applied === "macos-glass") {
        if (typeof deps.win.setVibrancy !== "function") {
          throw new Error("BrowserWindow.setVibrancy is unavailable");
        }
        deps.win.setBackgroundColor(TRANSPARENT_MACOS_BACKING);
        deps.win.setVibrancy("under-window");
        appliedOnWindow = "macos-glass";
        return publish("macos-glass", "active");
      }
      if (typeof deps.win.setBackgroundMaterial !== "function") {
        throw new Error("BrowserWindow.setBackgroundMaterial is unavailable");
      }
      deps.win.setBackgroundColor(solidBackground);
      deps.win.setBackgroundMaterial("mica");
      appliedOnWindow = "windows-mica";
      return publish("windows-mica", "active");
    } catch (error) {
      deps.log?.(`window material apply failed (${resolved.applied}): ${error instanceof Error ? error.message : String(error)}`);
      clearNativeMaterial(deps.win, deps.platform, solidBackground, shouldUseDarkColors);
      appliedOnWindow = "none";
      return publish("none", "native-failed");
    }
  };

  return {
    getState: () => state,
    isTranslucentActive: () => state.applied === "macos-glass",
    setPreference(nextPreference) {
      preference = nextPreference;
      return sync();
    },
    setRevealed(nextRevealed) {
      revealed = nextRevealed;
      return sync();
    },
    setFullscreen(nextFullscreen) {
      fullscreen = nextFullscreen;
      return sync();
    },
    setAccessibility(next) {
      reducedTransparency = next.reducedTransparency;
      highContrast = next.highContrast;
      if (typeof next.shouldUseDarkColors === "boolean") {
        shouldUseDarkColors = next.shouldUseDarkColors;
      }
      return sync();
    },
    setSolidBackground(rawColor) {
      const normalized = normalizeWindowBackground(rawColor);
      if (normalized !== null) {
        keptBackground = { color: normalized, dark: shouldUseDarkColors };
      }
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    sync,
  };
}

export interface MainWindowMaterialEnv {
  readonly platform: NodeJS.Platform;
  readonly browserWindowProto: { readonly setVibrancy?: unknown; readonly setBackgroundMaterial?: unknown } | undefined;
  readonly getSystemVersion?: (() => string) | undefined;
  readonly nativeTheme: {
    readonly shouldUseDarkColors: boolean;
    readonly shouldUseHighContrastColors: boolean;
    readonly prefersReducedTransparency?: boolean;
    on(event: "updated", listener: () => void): unknown;
    removeListener(event: "updated", listener: () => void): unknown;
  };
  readonly systemPreferences: {
    readonly getUserDefault?: (key: string, type: "boolean") => boolean;
  };
  readonly keptBackground: KeptWindowBackground | null;
  readonly safeMode: boolean;
  readonly log?: (line: string) => void;
}

function readReducedTransparency(env: MainWindowMaterialEnv): boolean {
  try {
    if (env.nativeTheme.prefersReducedTransparency === true) return true;
  } catch {
    // Fall through safely if nativeTheme getter throws in a restricted environment.
  }
  if (env.platform === "darwin" && typeof env.systemPreferences.getUserDefault === "function") {
    try {
      return Boolean(env.systemPreferences.getUserDefault("reduceTransparency", "boolean"));
    } catch {
      return false;
    }
  }
  return false;
}

/**
 * Prepares opaque-default BrowserWindow material constructor options and a lifecycle attacher for main.ts.
 * Keeps Electron window creation under main.ts's line budget while wiring full per-window lifecycle guards.
 */
export function prepareMainWindowMaterial(env: MainWindowMaterialEnv): {
  readonly constructorOptions: WindowMaterialConstructorOptions;
  attach(
    win: DesktopWindowMaterialWindowLike & {
      on(event: "enter-full-screen" | "leave-full-screen", listener: () => void): unknown;
      once(event: "ready-to-show" | "closed", listener: () => void): unknown;
      readonly webContents: { on(event: "did-change-theme-color", listener: (_event: unknown, color: string | null) => void): unknown };
    },
  ): DesktopWindowMaterialController;
} {
  const capability = probeRuntimeWindowMaterialCapability({
    platform: env.platform,
    browserWindowProto: env.browserWindowProto,
    getSystemVersion: env.getSystemVersion,
  });
  const reducedTransparency = readReducedTransparency(env);
  const highContrast = env.nativeTheme.shouldUseHighContrastColors;
  const shouldUseDarkColors = env.nativeTheme.shouldUseDarkColors;
  const constructorOptions = getWindowMaterialConstructorOptions({
    shouldUseDarkColors,
    keptBackground: env.keptBackground,
    capability,
    preference: DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
    safeMode: env.safeMode,
    reducedTransparency,
    highContrast,
  });

  return {
    constructorOptions,
    attach(win) {
      const controller = createDesktopWindowMaterialController({
        win,
        platform: env.platform,
        capability,
        safeMode: env.safeMode,
        initialPreference: DEFAULT_DESKTOP_WINDOW_MATERIAL_PREFERENCE,
        initialShouldUseDarkColors: shouldUseDarkColors,
        initialKeptBackground: env.keptBackground,
        initialReducedTransparency: reducedTransparency,
        initialHighContrast: highContrast,
        ...(env.log ? { log: env.log } : {}),
      });
      const onThemeUpdated = () => {
        controller.setAccessibility({
          reducedTransparency: readReducedTransparency(env),
          highContrast: env.nativeTheme.shouldUseHighContrastColors,
          shouldUseDarkColors: env.nativeTheme.shouldUseDarkColors,
        });
      };
      win.webContents.on("did-change-theme-color", (_event, rawColor) => controller.setSolidBackground(rawColor));
      env.nativeTheme.on("updated", onThemeUpdated);
      win.on("enter-full-screen", () => controller.setFullscreen(true));
      win.on("leave-full-screen", () => controller.setFullscreen(false));
      win.once("ready-to-show", () => controller.setRevealed(true));
      win.once("closed", () => env.nativeTheme.removeListener("updated", onThemeUpdated));
      return controller;
    },
  };
}
