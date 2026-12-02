import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

export const SCREENCAPTURE_BINARY = "/usr/sbin/screencapture";
export const DEFAULT_SNAPSHOT_TIMEOUT_MS = 60_000;
export const PNG_MAGIC_BYTES: Readonly<Uint8Array> = new Uint8Array([
  0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a,
]);

/**
 * Returns true iff `bytes` begins with the exact 8-byte PNG signature.
 */
export function isPngBuffer(bytes: Uint8Array): boolean {
  if (bytes.byteLength < PNG_MAGIC_BYTES.byteLength) {
    return false;
  }
  for (let i = 0; i < PNG_MAGIC_BYTES.byteLength; i += 1) {
    if (bytes[i] !== PNG_MAGIC_BYTES[i]) {
      return false;
    }
  }
  return true;
}

export type MacSnapShotMode = "interactive" | "window" | "display" | "rect";

export type ScreenRecordingAccessStatus =
  | "granted"
  | "denied"
  | "restricted"
  | "not-determined"
  | "unknown";

export type MacSnapShotErrorCode =
  | "UNSUPPORTED_PLATFORM"
  | "SCREEN_RECORDING_PERMISSION_DENIED"
  | "CAPTURE_CANCELLED"
  | "CAPTURE_TIMEOUT"
  | "CAPTURE_FAILED"
  | "CAPTURE_EMPTY"
  | "CAPTURE_INVALID_PNG";

export class MacSnapShotError extends Error {
  readonly code: MacSnapShotErrorCode;
  readonly accessStatus: ScreenRecordingAccessStatus | undefined;

  constructor(
    code: MacSnapShotErrorCode,
    message: string,
    accessStatus?: ScreenRecordingAccessStatus,
  ) {
    super(message);
    this.name = "MacSnapShotError";
    this.code = code;
    this.accessStatus = accessStatus;
  }
}

export interface MacSnapShotRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface MacSnapShotOptions {
  readonly mode: MacSnapShotMode;
  readonly displayIndex?: number;
  readonly windowId?: number;
  readonly rect?: MacSnapShotRect;
  readonly includeShadow?: boolean;
  readonly timeoutMs?: number;
  readonly includeContext?: boolean;
}

export interface MacSnapShotResult {
  readonly bytes: Uint8Array;
  readonly mimeType: "image/png";
  readonly mode: MacSnapShotMode;
  readonly byteLength: number;
}

export interface ExecFileOutput {
  readonly stdout: string;
  readonly stderr: string;
}

export interface MacSnapShotDeps {
  readonly platform?: NodeJS.Platform;
  readonly binaryPath?: string;
  readonly checkScreenRecordingAccess: () =>
    | Promise<ScreenRecordingAccessStatus>
    | ScreenRecordingAccessStatus;
  readonly execFile?: (
    file: string,
    args: readonly string[],
    options: { readonly timeout: number },
  ) => Promise<ExecFileOutput>;
  readonly mkdtemp?: (prefix: string) => Promise<string>;
  readonly readFile?: (path: string) => Promise<Uint8Array>;
  readonly rm?: (
    path: string,
    options: { readonly recursive: boolean; readonly force: boolean },
  ) => Promise<void>;
  readonly tmpdir?: () => string;
}

function defaultExecFile(
  file: string,
  args: readonly string[],
  options: { readonly timeout: number },
): Promise<ExecFileOutput> {
  return new Promise<ExecFileOutput>((resolve, reject) => {
    NodeChildProcess.execFile(
      file,
      [...args],
      { timeout: options.timeout, windowsHide: true },
      (error, stdout, stderr) => {
        if (error !== null) {
          reject(error);
          return;
        }
        resolve({ stdout, stderr });
      },
    );
  });
}

function hasErrnoCode(error: unknown, expected: string): boolean {
  if (typeof error !== "object" || error === null || !("code" in error)) {
    return false;
  }
  return (error as { code?: unknown }).code === expected;
}

function isTimeoutError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) {
    return false;
  }
  const record = error as { killed?: unknown; signal?: unknown; code?: unknown };
  if (record.code === "ETIMEDOUT") {
    return true;
  }
  const hasNonTimeoutCode =
    record.code !== undefined && record.code !== null && record.code !== "ETIMEDOUT";
  if (hasNonTimeoutCode) {
    return false;
  }
  return record.killed === true && record.signal === "SIGTERM";
}

/**
 * Builds the explicit argv array passed to `/usr/sbin/screencapture` (never shell-interpolated).
 */
export function buildScreenCaptureArgs(
  options: MacSnapShotOptions,
  outputPath: string,
): string[] {
  const args: string[] = ["-x", "-t", "png"];

  if (options.includeShadow === false) {
    args.push("-o");
  }

  switch (options.mode) {
    case "interactive":
      args.push("-i");
      break;
    case "window":
      if (options.windowId !== undefined) {
        if (!Number.isSafeInteger(options.windowId) || options.windowId <= 0) {
          throw new MacSnapShotError(
            "CAPTURE_FAILED",
            "windowId must be a positive safe integer",
          );
        }
        args.push("-l", String(options.windowId));
      } else {
        args.push("-i", "-W");
      }
      break;
    case "display":
      if (options.displayIndex !== undefined) {
        if (!Number.isSafeInteger(options.displayIndex) || options.displayIndex <= 0) {
          throw new MacSnapShotError(
            "CAPTURE_FAILED",
            "displayIndex must be a positive safe integer",
          );
        }
        args.push("-D", String(options.displayIndex));
      }
      break;
    case "rect": {
      const rect = options.rect;
      if (
        rect === undefined ||
        !Number.isFinite(rect.x) ||
        !Number.isFinite(rect.y) ||
        !Number.isFinite(rect.width) ||
        !Number.isFinite(rect.height) ||
        rect.width <= 0 ||
        rect.height <= 0
      ) {
        throw new MacSnapShotError(
          "CAPTURE_FAILED",
          "rect mode requires finite x, y and positive width, height",
        );
      }
      const rx = Math.round(rect.x);
      const ry = Math.round(rect.y);
      const rw = Math.round(rect.width);
      const rh = Math.round(rect.height);
      if (rw <= 0 || rh <= 0) {
        throw new MacSnapShotError(
          "CAPTURE_FAILED",
          "rect mode requires rounded width and height >= 1",
        );
      }
      args.push("-R", `${rx},${ry},${rw},${rh}`);
      break;
    }
  }

  args.push(outputPath);
  return args;
}

/**
 * Captures a PNG snapshot on macOS using `/usr/sbin/screencapture` after verifying TCC
 * Screen Recording access. Always removes its temporary directory in `finally`.
 *
 * Fails closed whenever Screen Recording access is not `"granted"` (including `"not-determined"`)
 * so callers trigger the OS Screen Recording permission prompt explicitly before calling
 * `captureMacSnapShot`.
 */
export async function captureMacSnapShot(
  options: MacSnapShotOptions,
  deps: MacSnapShotDeps,
): Promise<MacSnapShotResult> {
  const platform = deps.platform ?? process.platform;
  if (platform !== "darwin") {
    throw new MacSnapShotError(
      "UNSUPPORTED_PLATFORM",
      `macOS snapshot capture is only supported on darwin (got ${platform})`,
    );
  }

  const timeoutMs = options.timeoutMs ?? DEFAULT_SNAPSHOT_TIMEOUT_MS;
  if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) {
    throw new MacSnapShotError("CAPTURE_FAILED", "timeoutMs must be a positive finite number");
  }

  // Validate options before touching TCC or disk.
  buildScreenCaptureArgs(options, "placeholder.png");

  // TCC Screen Recording guard: fail closed BEFORE creating temp dirs or spawning a process.
  const accessStatus = await deps.checkScreenRecordingAccess();
  if (accessStatus !== "granted") {
    throw new MacSnapShotError(
      "SCREEN_RECORDING_PERMISSION_DENIED",
      `Screen Recording permission is required (status: ${accessStatus})`,
      accessStatus,
    );
  }

  const binaryPath = deps.binaryPath ?? SCREENCAPTURE_BINARY;
  const execFile = deps.execFile ?? defaultExecFile;
  const mkdtemp = deps.mkdtemp ?? ((prefix: string) => NodeFS.mkdtemp(prefix));
  const readFile = deps.readFile ?? ((filePath: string) => NodeFS.readFile(filePath));
  const rm =
    deps.rm ??
    ((targetPath: string, opts: { readonly recursive: boolean; readonly force: boolean }) =>
      NodeFS.rm(targetPath, opts));
  const tmpdir = deps.tmpdir ?? (() => NodeOS.tmpdir());

  const tempDir = await mkdtemp(NodePath.join(tmpdir(), "goat2-snapshot-"));
  const outputPath = NodePath.join(tempDir, "capture.png");

  try {
    const args = buildScreenCaptureArgs(options, outputPath);
    try {
      await execFile(binaryPath, args, { timeout: timeoutMs });
    } catch (err: unknown) {
      if (isTimeoutError(err)) {
        throw new MacSnapShotError(
          "CAPTURE_TIMEOUT",
          `screencapture timed out after ${timeoutMs}ms`,
        );
      }
      const detail = err instanceof Error ? err.message : String(err);
      throw new MacSnapShotError("CAPTURE_FAILED", `screencapture failed: ${detail}`);
    }

    let rawBytes: Uint8Array;
    try {
      rawBytes = await readFile(outputPath);
    } catch (err: unknown) {
      // Pressing Escape in interactive capture exits 0 without writing the output file.
      if (hasErrnoCode(err, "ENOENT")) {
        throw new MacSnapShotError("CAPTURE_CANCELLED", "screen capture was cancelled by user");
      }
      const detail = err instanceof Error ? err.message : String(err);
      throw new MacSnapShotError("CAPTURE_FAILED", `failed to read captured image: ${detail}`);
    }

    if (rawBytes.byteLength === 0) {
      throw new MacSnapShotError("CAPTURE_EMPTY", "screencapture produced an empty PNG file");
    }

    const bytes = new Uint8Array(rawBytes.buffer, rawBytes.byteOffset, rawBytes.byteLength);
    if (!isPngBuffer(bytes)) {
      throw new MacSnapShotError(
        "CAPTURE_INVALID_PNG",
        "screencapture did not produce a valid PNG signature",
      );
    }
    return {
      bytes,
      mimeType: "image/png",
      mode: options.mode,
      byteLength: bytes.byteLength,
    };
  } finally {
    try {
      await rm(tempDir, { recursive: true, force: true });
    } catch {
      // Best-effort temp cleanup must not mask a capture outcome or error.
    }
  }
}

/**
 * Convenience wrapper binding dependencies for repeated macOS snapshot captures.
 */
export class MacSnapShotCapturer {
  readonly #deps: MacSnapShotDeps;

  constructor(deps: MacSnapShotDeps) {
    this.#deps = deps;
  }

  capture(options: MacSnapShotOptions): Promise<MacSnapShotResult> {
    return captureMacSnapShot(options, this.#deps);
  }
}
