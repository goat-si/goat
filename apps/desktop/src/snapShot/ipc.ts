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

const VALID_MODES: ReadonlySet<string> = new Set<MacSnapShotMode>([
  "interactive",
  "window",
  "display",
  "rect",
]);

const ALLOWED_OPTION_KEYS: ReadonlySet<string> = new Set([
  "mode",
  "displayIndex",
  "windowId",
  "rect",
  "includeShadow",
  "timeoutMs",
]);

const ALLOWED_RECT_KEYS: ReadonlySet<string> = new Set(["x", "y", "width", "height"]);

const MAX_SNAPSHOT_TIMEOUT_MS = 60_000;

const DEFAULT_RENDERER_ALLOWED_MODES: ReadonlySet<MacSnapShotMode> = new Set<MacSnapShotMode>([
  "interactive",
]);

export interface MacSnapShotIpcEvent {
  readonly sender: unknown;
  readonly senderFrame: unknown;
}

export interface MacSnapShotIpcMain<TEvent extends MacSnapShotIpcEvent = MacSnapShotIpcEvent> {
  handle(
    channel: string,
    listener: (event: TEvent, ...args: unknown[]) => unknown,
  ): void;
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
    }
  | {
      readonly ok: false;
      readonly code: MacSnapShotIpcErrorCode;
      readonly message: string;
      readonly accessStatus?: ScreenRecordingAccessStatus;
    };

export interface InstallMacSnapShotIpcOptions<
  TEvent extends MacSnapShotIpcEvent = MacSnapShotIpcEvent,
> {
  readonly ipcMain: MacSnapShotIpcMain<TEvent>;
  readonly isTrustedInvoke: (event: TEvent) => boolean;
  readonly deps: MacSnapShotDeps;
  readonly allowedModes?: ReadonlySet<MacSnapShotMode>;
  readonly capture?: (
    options: MacSnapShotOptions,
    deps: MacSnapShotDeps,
  ) => Promise<MacSnapShotResult>;
}

export interface MacSnapShotIpcController {
  dispose(): void;
}

export function normalizeScreenRecordingAccessStatus(raw: unknown): ScreenRecordingAccessStatus {
  if (
    raw === "granted" ||
    raw === "denied" ||
    raw === "restricted" ||
    raw === "not-determined"
  ) {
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
    if (!ALLOWED_RECT_KEYS.has(key)) {
      return { ok: false, message: `unexpected rect field: ${key}` };
    }
  }
  const x = record["x"];
  const y = record["y"];
  const width = record["width"];
  const height = record["height"];
  if (
    typeof x !== "number" ||
    typeof y !== "number" ||
    typeof width !== "number" ||
    typeof height !== "number" ||
    !Number.isFinite(x) ||
    !Number.isFinite(y) ||
    !Number.isFinite(width) ||
    !Number.isFinite(height) ||
    width <= 0 ||
    height <= 0 ||
    Math.round(width) <= 0 ||
    Math.round(height) <= 0
  ) {
    return {
      ok: false,
      message: "rect requires finite x, y and positive width, height rounding to >= 1",
    };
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
    if (!ALLOWED_OPTION_KEYS.has(key)) {
      return { ok: false, message: `unexpected snapshot option: ${key}` };
    }
  }

  const mode = record["mode"];
  if (typeof mode !== "string" || !VALID_MODES.has(mode)) {
    return { ok: false, message: "mode must be one of interactive, window, display, or rect" };
  }

  const displayIndex = record["displayIndex"];
  if (displayIndex !== undefined) {
    if (typeof displayIndex !== "number" || !Number.isSafeInteger(displayIndex) || displayIndex <= 0) {
      return { ok: false, message: "displayIndex must be a positive safe integer" };
    }
  }

  const windowId = record["windowId"];
  if (windowId !== undefined) {
    if (typeof windowId !== "number" || !Number.isSafeInteger(windowId) || windowId <= 0) {
      return { ok: false, message: "windowId must be a positive safe integer" };
    }
  }

  const includeShadow = record["includeShadow"];
  if (includeShadow !== undefined && typeof includeShadow !== "boolean") {
    return { ok: false, message: "includeShadow must be a boolean" };
  }

  const timeoutMs = record["timeoutMs"];
  if (timeoutMs !== undefined) {
    if (
      typeof timeoutMs !== "number" ||
      !Number.isFinite(timeoutMs) ||
      timeoutMs <= 0 ||
      timeoutMs > MAX_SNAPSHOT_TIMEOUT_MS
    ) {
      return {
        ok: false,
        message: `timeoutMs must be a positive finite number up to ${MAX_SNAPSHOT_TIMEOUT_MS}`,
      };
    }
  }

  const rawRect = record["rect"];
  let parsedRect: MacSnapShotRect | undefined;
  if (rawRect !== undefined) {
    const rectResult = parseRect(rawRect);
    if (!rectResult.ok) {
      return rectResult;
    }
    parsedRect = rectResult.rect;
  } else if (mode === "rect") {
    return { ok: false, message: "rect mode requires a valid rect" };
  }

  const normalized: MacSnapShotOptions = {
    mode: mode as MacSnapShotMode,
    ...(displayIndex !== undefined ? { displayIndex } : {}),
    ...(windowId !== undefined ? { windowId } : {}),
    ...(parsedRect !== undefined ? { rect: parsedRect } : {}),
    ...(includeShadow !== undefined ? { includeShadow } : {}),
    ...(timeoutMs !== undefined ? { timeoutMs } : {}),
  };
  return { ok: true, options: normalized };
}

export function installMacSnapShotIpc<TEvent extends MacSnapShotIpcEvent = MacSnapShotIpcEvent>(
  options: InstallMacSnapShotIpcOptions<TEvent>,
): MacSnapShotIpcController {
  const { ipcMain, isTrustedInvoke, deps } = options;
  const captureFn = options.capture ?? captureMacSnapShot;
  const allowedModes = options.allowedModes ?? DEFAULT_RENDERER_ALLOWED_MODES;
  let disposed = false;
  let inFlight = false;

  ipcMain.handle(
    IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE,
    async (event, rawOptions: unknown): Promise<MacSnapShotIpcResult> => {
      if (!isTrustedInvoke(event)) {
        throw new Error("Untrusted IPC sender.");
      }

      const parsed = parseMacSnapShotOptions(rawOptions);
      if (!parsed.ok) {
        return {
          ok: false,
          code: "INVALID_OPTIONS",
          message: parsed.message,
        };
      }

      if (!allowedModes.has(parsed.options.mode)) {
        return {
          ok: false,
          code: "MODE_NOT_ALLOWED",
          message: "renderer snapshot IPC only permits interactive capture mode",
        };
      }

      if (inFlight) {
        return {
          ok: false,
          code: "CAPTURE_BUSY",
          message: "another screen capture is already in progress",
        };
      }

      inFlight = true;
      try {
        const result = await captureFn(parsed.options, deps);
        const base64 = Buffer.from(
          result.bytes.buffer,
          result.bytes.byteOffset,
          result.bytes.byteLength,
        ).toString("base64");
        return {
          ok: true,
          mimeType: result.mimeType,
          mode: result.mode,
          byteLength: result.byteLength,
          base64,
        };
      } catch (err: unknown) {
        if (err instanceof MacSnapShotError) {
          return {
            ok: false,
            code: err.code,
            message: err.message,
            ...(err.accessStatus !== undefined ? { accessStatus: err.accessStatus } : {}),
          };
        }
        return {
          ok: false,
          code: "CAPTURE_FAILED",
          message: err instanceof Error ? err.message : String(err),
        };
      } finally {
        inFlight = false;
      }
    },
  );

  return {
    dispose(): void {
      if (disposed) return;
      disposed = true;
      ipcMain.removeHandler(IPC_CHANNELS.MAC_SNAPSHOT_CAPTURE);
    },
  };
}
