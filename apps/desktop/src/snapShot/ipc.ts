import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  MacSnapShotError,
  captureMacSnapShot,
  type MacSnapShotDeps,
  type MacSnapShotErrorCode,
  type MacSnapShotMode,
  type MacSnapShotOptions,
  type MacSnapShotRect,
  type MacSnapShotResult,
  type ScreenRecordingAccessStatus,
} from "./MacSnapShot.ts";
import type { MacSnapShotContext } from "./macContext.ts";
import {
  DEFAULT_SNAPSHOT_SETTINGS,
  SnapShotShortcutManager,
  parseSnapShotSettingsPatch,
  readSnapShotSettings,
  writeSnapShotSettings,
  type DesktopSnapShotSettings,
  type GlobalShortcutApi,
} from "./shortcut.ts";

export { parseSnapShotSettingsPatch };

export const UNSUPPORTED_PLATFORM_REASON =
  "Screen SnapShots are currently supported on macOS. You can still paste or attach screenshots directly.";

export const SHORTCUT_COOLDOWN_MS = 250;

const VALID_MODES: ReadonlySet<string> = new Set<MacSnapShotMode>(["interactive", "window", "display", "rect"]);
const ALLOWED_OPTION_KEYS: ReadonlySet<string> = new Set([
  "mode", "displayIndex", "windowId", "rect", "includeShadow", "timeoutMs", "includeContext",
]);
const ALLOWED_RECT_KEYS: ReadonlySet<string> = new Set(["x", "y", "width", "height"]);
const MAX_SNAPSHOT_TIMEOUT_MS = 60_000;

export interface MacSnapShotIpcEvent {
  readonly sender: unknown;
  readonly senderFrame: unknown;
}

export interface MacSnapShotIpcMain<TEvent extends MacSnapShotIpcEvent = MacSnapShotIpcEvent> {
  handle(channel: string, listener: (event: TEvent, ...args: unknown[]) => unknown): void;
  removeHandler(channel: string): void;
}

export type MacSnapShotIpcErrorCode =
  | MacSnapShotErrorCode
  | "INVALID_OPTIONS"
  | "MODE_NOT_ALLOWED"
  | "CAPTURE_BUSY";

export type MacSnapShotIpcResult =
  | {
      readonly ok: true;
      readonly mimeType: "image/png";
      readonly mode: MacSnapShotMode;
      readonly byteLength: number;
      readonly base64: string;
      readonly context?: MacSnapShotContext;
    }
  | {
      readonly ok: false;
      readonly code: MacSnapShotIpcErrorCode;
      readonly message: string;
      readonly accessStatus?: ScreenRecordingAccessStatus;
    };

export interface DesktopSnapShotState {
  readonly supported: boolean;
  readonly platform: string;
  readonly unsupportedReason: string | null;
  readonly screenRecordingStatus: ScreenRecordingAccessStatus;
  readonly accessibilityGranted: boolean;
  readonly shortcutRegistered: boolean;
  readonly shortcutError: string | null;
  readonly capturing: boolean;
  readonly settings: DesktopSnapShotSettings;
}

export type DesktopSnapShotTriggerSource = "shortcut" | "composer";

export type DesktopSnapShotEvent =
  | { readonly type: "capturing"; readonly source: DesktopSnapShotTriggerSource; readonly mode: MacSnapShotMode }
  | {
      readonly type: "captured";
      readonly source: DesktopSnapShotTriggerSource;
      readonly result: Extract<MacSnapShotIpcResult, { readonly ok: true }>;
    }
  | { readonly type: "cancelled"; readonly source: DesktopSnapShotTriggerSource }
  | {
      readonly type: "error";
      readonly source: DesktopSnapShotTriggerSource;
      readonly code: MacSnapShotIpcErrorCode;
      readonly message: string;
      readonly accessStatus?: ScreenRecordingAccessStatus;
    }
  | { readonly type: "state"; readonly state: DesktopSnapShotState };

export interface SnapShotBroadcastTarget {
  isDestroyed(): boolean;
  send(channel: string, event: DesktopSnapShotEvent): void;
}

export interface InstallMacSnapShotIpcOptions<TEvent extends MacSnapShotIpcEvent = MacSnapShotIpcEvent> {
  readonly ipcMain: MacSnapShotIpcMain<TEvent>;
  readonly isTrustedInvoke: (event: TEvent) => boolean;
  readonly deps: MacSnapShotDeps;
  readonly allowedModes?: ReadonlySet<MacSnapShotMode>;
  readonly capture?: (options: MacSnapShotOptions, deps: MacSnapShotDeps) => Promise<MacSnapShotResult>;
  readonly globalShortcut?: GlobalShortcutApi;
  readonly settingsFilePath?: string;
  readonly initialSettings?: DesktopSnapShotSettings;
  readonly getBroadcastTargets?: () => Iterable<SnapShotBroadcastTarget>;
  readonly revealMainWindow?: () => void;
  readonly checkAccessibilityAccess?: () => Promise<boolean> | boolean;
  readonly readActiveWindowContext?: (options: {
    readonly includeAccessibility: boolean;
  }) => Promise<MacSnapShotContext | undefined>;
  readonly now?: () => number;
  readonly log?: (line: string) => void;
}

export interface MacSnapShotIpcController {
  syncShortcut(): void;
  triggerShortcutCapture(): Promise<MacSnapShotIpcResult | null>;
  getState(): Promise<DesktopSnapShotState>;
  dispose(): void;
}

export function normalizeScreenRecordingAccessStatus(raw: unknown): ScreenRecordingAccessStatus {
  if (raw === "granted" || raw === "denied" || raw === "restricted" || raw === "not-determined") {
    return raw;
  }
  return "unknown";
}

function parseRect(
  raw: unknown,
): { readonly ok: true; readonly rect: MacSnapShotRect } | { readonly ok: false; readonly message: string } {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return { ok: false, message: "rect must be an object with x, y, width, and height" };
  }
  const record = raw as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (!ALLOWED_RECT_KEYS.has(key)) return { ok: false, message: `unexpected rect field: ${key}` };
  }
  const { x, y, width, height } = record;
  if (
    typeof x !== "number" || typeof y !== "number" || typeof width !== "number" || typeof height !== "number" ||
    !Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(width) || !Number.isFinite(height) ||
    width <= 0 || height <= 0 || Math.round(width) <= 0 || Math.round(height) <= 0
  ) {
    return { ok: false, message: "rect requires finite x, y and positive width, height rounding to >= 1" };
  }
  return { ok: true, rect: { x, y, width, height } };
}

export function parseMacSnapShotOptions(
  raw: unknown,
): { readonly ok: true; readonly options: MacSnapShotOptions } | { readonly ok: false; readonly message: string } {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return { ok: false, message: "snapshot options must be an object" };
  }
  const record = raw as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (!ALLOWED_OPTION_KEYS.has(key)) return { ok: false, message: `unexpected snapshot option: ${key}` };
  }

  const mode = record["mode"];
  if (typeof mode !== "string" || !VALID_MODES.has(mode)) {
    return { ok: false, message: "mode must be one of interactive, window, display, or rect" };
  }

  const displayIndex = record["displayIndex"];
  if (displayIndex !== undefined && (typeof displayIndex !== "number" || !Number.isSafeInteger(displayIndex) || displayIndex <= 0)) {
    return { ok: false, message: "displayIndex must be a positive safe integer" };
  }

  const windowId = record["windowId"];
  if (windowId !== undefined && (typeof windowId !== "number" || !Number.isSafeInteger(windowId) || windowId <= 0)) {
    return { ok: false, message: "windowId must be a positive safe integer" };
  }

  const includeShadow = record["includeShadow"];
  if (includeShadow !== undefined && typeof includeShadow !== "boolean") {
    return { ok: false, message: "includeShadow must be a boolean" };
  }

  const includeContext = record["includeContext"];
  if (includeContext !== undefined && typeof includeContext !== "boolean") {
    return { ok: false, message: "includeContext must be a boolean" };
  }

  const timeoutMs = record["timeoutMs"];
  if (
    timeoutMs !== undefined &&
    (typeof timeoutMs !== "number" || !Number.isFinite(timeoutMs) || timeoutMs <= 0 || timeoutMs > MAX_SNAPSHOT_TIMEOUT_MS)
  ) {
    return { ok: false, message: `timeoutMs must be a positive finite number up to ${MAX_SNAPSHOT_TIMEOUT_MS}` };
  }

  const rawRect = record["rect"];
  let parsedRect: MacSnapShotRect | undefined;
  if (rawRect !== undefined) {
    const rectResult = parseRect(rawRect);
    if (!rectResult.ok) return rectResult;
    parsedRect = rectResult.rect;
  } else if (mode === "rect") {
    return { ok: false, message: "rect mode requires a valid rect" };
  }

  return {
    ok: true,
    options: {
      mode: mode as MacSnapShotMode,
      ...(displayIndex !== undefined ? { displayIndex } : {}),
      ...(windowId !== undefined ? { windowId } : {}),
      ...(parsedRect !== undefined ? { rect: parsedRect } : {}),
      ...(includeShadow !== undefined ? { includeShadow } : {}),
      ...(timeoutMs !== undefined ? { timeoutMs } : {}),
      ...(includeContext !== undefined ? { includeContext } : {}),
    },
  };
}

function isRendererModeAllowed(
  parsed: MacSnapShotOptions,
  explicitAllowedModes: ReadonlySet<MacSnapShotMode> | undefined,
): boolean {
  if (explicitAllowedModes !== undefined) return explicitAllowedModes.has(parsed.mode);
  return parsed.mode === "interactive" || (parsed.mode === "window" && parsed.windowId === undefined);
}

export function installMacSnapShotIpc<TEvent extends MacSnapShotIpcEvent = MacSnapShotIpcEvent>(
  options: InstallMacSnapShotIpcOptions<TEvent>,
): MacSnapShotIpcController {
  const { ipcMain, isTrustedInvoke, deps } = options;
  const captureFn = options.capture ?? captureMacSnapShot;
  const platform = deps.platform ?? process.platform;
  const supported = platform === "darwin";
  const nowFn = options.now ?? (() => Date.now());

  let settings: DesktopSnapShotSettings =
    options.settingsFilePath !== undefined
      ? readSnapShotSettings(options.settingsFilePath)
      : { ...(options.initialSettings ?? DEFAULT_SNAPSHOT_SETTINGS) };

  let disposed = false;
  let inFlight = false;
  let shortcutReady = false;
  let lastShortcutTriggerAtMs = Number.NEGATIVE_INFINITY;

  const assertTrusted = (event: TEvent): void => {
    if (!isTrustedInvoke(event)) throw new Error("Untrusted IPC sender.");
  };

  const broadcastEvent = (payload: DesktopSnapShotEvent): void => {
    if (disposed || options.getBroadcastTargets === undefined) return;
    for (const target of options.getBroadcastTargets()) {
      try {
        if (target.isDestroyed()) continue;
        target.send(IPC_CHANNELS.SNAPSHOT_EVENT, payload);
      } catch (error) {
        options.log?.(`snapshot: failed to broadcast event: ${String(error)}`);
      }
    }
  };

  const shortcutManager =
    options.globalShortcut !== undefined
      ? new SnapShotShortcutManager({
          globalShortcut: options.globalShortcut,
          onTrigger: () => {
            void triggerShortcutCapture();
          },
          ...(options.log !== undefined ? { log: options.log } : {}),
        })
      : null;

  const syncShortcutInternal = (): void => {
    if (disposed || shortcutManager === null) return;
    shortcutManager.sync(supported ? settings : { enabled: false, shortcut: settings.shortcut });
  };

  const buildState = async (): Promise<DesktopSnapShotState> => {
    let screenRecordingStatus: ScreenRecordingAccessStatus = "unknown";
    if (supported) {
      try {
        screenRecordingStatus = normalizeScreenRecordingAccessStatus(await deps.checkScreenRecordingAccess());
      } catch {
        screenRecordingStatus = "unknown";
      }
    }

    let accessibilityGranted = false;
    if (supported && options.checkAccessibilityAccess !== undefined) {
      try {
        accessibilityGranted = Boolean(await options.checkAccessibilityAccess());
      } catch {
        accessibilityGranted = false;
      }
    }

    const shortcutStatus = shortcutManager !== null ? shortcutManager.getStatus() : { registered: false, error: null };
    return {
      supported,
      platform,
      unsupportedReason: supported ? null : UNSUPPORTED_PLATFORM_REASON,
      screenRecordingStatus,
      accessibilityGranted,
      shortcutRegistered: shortcutStatus.registered,
      shortcutError: shortcutStatus.error,
      capturing: inFlight,
      settings: { ...settings },
    };
  };

  const readContextBestEffort = async (
    includeContext: boolean,
    source: DesktopSnapShotTriggerSource,
  ): Promise<MacSnapShotContext | undefined> => {
    // Only shortcut captures read frontmost external app context (clicking inside GOAT's composer
    // would otherwise describe GOAT itself), and respect the user's includeAccessibility opt-out.
    if (source !== "shortcut" || !includeContext || !settings.includeAccessibility || !supported) {
      return undefined;
    }
    if (options.readActiveWindowContext === undefined) return undefined;
    try {
      return await options.readActiveWindowContext({ includeAccessibility: settings.includeAccessibility });
    } catch {
      return undefined;
    }
  };

  const runCapture = async (
    captureOptions: MacSnapShotOptions,
    source: DesktopSnapShotTriggerSource,
  ): Promise<MacSnapShotIpcResult> => {
    inFlight = true;
    broadcastEvent({ type: "capturing", source, mode: captureOptions.mode });
    try {
      // Start frontmost context lookup immediately for shortcut captures without blocking screencapture.
      const contextPromise = readContextBestEffort(captureOptions.includeContext !== false, source);
      const result = await captureFn(captureOptions, deps);
      const context = await contextPromise;
      const base64 = Buffer.from(result.bytes.buffer, result.bytes.byteOffset, result.bytes.byteLength).toString("base64");
      const okResult: Extract<MacSnapShotIpcResult, { readonly ok: true }> = {
        ok: true,
        mimeType: result.mimeType,
        mode: result.mode,
        byteLength: result.byteLength,
        base64,
        ...(context !== undefined ? { context } : {}),
      };
      if (source === "shortcut") options.revealMainWindow?.();
      broadcastEvent({ type: "captured", source, result: okResult });
      return okResult;
    } catch (err: unknown) {
      if (err instanceof MacSnapShotError) {
        if (err.code === "CAPTURE_CANCELLED") {
          broadcastEvent({ type: "cancelled", source });
          return { ok: false, code: err.code, message: err.message };
        }
        if (source === "shortcut") options.revealMainWindow?.();
        broadcastEvent({
          type: "error",
          source,
          code: err.code,
          message: err.message,
          ...(err.accessStatus !== undefined ? { accessStatus: err.accessStatus } : {}),
        });
        return {
          ok: false,
          code: err.code,
          message: err.message,
          ...(err.accessStatus !== undefined ? { accessStatus: err.accessStatus } : {}),
        };
      }
      const message = err instanceof Error ? err.message : String(err);
      if (source === "shortcut") options.revealMainWindow?.();
      broadcastEvent({ type: "error", source, code: "CAPTURE_FAILED", message });
      return { ok: false, code: "CAPTURE_FAILED", message };
    } finally {
      inFlight = false;
    }
  };

  const triggerShortcutCapture = async (): Promise<MacSnapShotIpcResult | null> => {
    if (disposed || !settings.enabled || inFlight) return null;
    const currentMs = nowFn();
    if (currentMs - lastShortcutTriggerAtMs < SHORTCUT_COOLDOWN_MS) return null;
    lastShortcutTriggerAtMs = currentMs;
    return runCapture({ mode: settings.defaultMode }, "shortcut");
  };

  ipcMain.handle(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE, async (event, rawOptions: unknown): Promise<MacSnapShotIpcResult> => {
    assertTrusted(event);
    const parsed = parseMacSnapShotOptions(rawOptions);
    if (!parsed.ok) return { ok: false, code: "INVALID_OPTIONS", message: parsed.message };
    if (!isRendererModeAllowed(parsed.options, options.allowedModes)) {
      return {
        ok: false,
        code: "MODE_NOT_ALLOWED",
        message: "renderer snapshot IPC only permits interactive selection or interactive window picker mode",
      };
    }
    if (inFlight) return { ok: false, code: "CAPTURE_BUSY", message: "another screen capture is already in progress" };
    return runCapture(parsed.options, "composer");
  });

  ipcMain.handle(IPC_CHANNELS.SNAPSHOT_GET_STATE, async (event): Promise<DesktopSnapShotState> => {
    assertTrusted(event);
    return buildState();
  });

  ipcMain.handle(
    IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS,
    async (event, rawPatch: unknown): Promise<DesktopSnapShotState> => {
      assertTrusted(event);
      const parsed = parseSnapShotSettingsPatch(rawPatch);
      if (!parsed.ok) throw new Error(parsed.message);
      const nextSettings: DesktopSnapShotSettings = { ...settings, ...parsed.patch };
      if (options.settingsFilePath !== undefined) {
        try {
          writeSnapShotSettings(options.settingsFilePath, nextSettings);
        } catch (error) {
          const detail = error instanceof Error ? error.message : String(error);
          options.log?.(`snapshot: failed to persist settings: ${detail}`);
          throw new Error(`Failed to save SnapShot settings: ${detail}`);
        }
      }
      settings = nextSettings;
      if (shortcutReady) syncShortcutInternal();
      const nextState = await buildState();
      broadcastEvent({ type: "state", state: nextState });
      return nextState;
    },
  );

  return {
    syncShortcut(): void {
      if (disposed) return;
      shortcutReady = true;
      syncShortcutInternal();
    },
    triggerShortcutCapture,
    getState: buildState,
    dispose(): void {
      if (disposed) return;
      disposed = true;
      ipcMain.removeHandler(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE);
      ipcMain.removeHandler(IPC_CHANNELS.SNAPSHOT_GET_STATE);
      ipcMain.removeHandler(IPC_CHANNELS.SNAPSHOT_UPDATE_SETTINGS);
      shortcutManager?.dispose();
    },
  };
}
