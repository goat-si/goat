import * as Util from "node:util";

export const PROTOCOL_VERSION = 1 as const;
export const MAX_FRAME_BYTES = 8 * 1024 * 1024;
export const DEFAULT_MAX_IN_FLIGHT = 64;

export const PROTOCOL_METHODS = ["initialize", "probe", "tab_request", "set_policy", "cancel", "shutdown"] as const;
export type ProtocolMethod = (typeof PROTOCOL_METHODS)[number];
type DispatchedProtocolMethod = Exclude<ProtocolMethod, "cancel">;

const PROTOCOL_METHOD_SET: ReadonlySet<string> = new Set(PROTOCOL_METHODS);
const REQUEST_KEYS: ReadonlySet<string> = new Set(["id", "method", "params"]);
const CANCEL_NOTIFICATION_KEYS: ReadonlySet<string> = new Set(["method", "params"]);
const CANCEL_PARAM_KEYS: ReadonlySet<string> = new Set(["wireId", "requestId", "threadKey"]);
const MAX_CANCEL_REQUEST_ID_LENGTH = 128;

export type ProtocolErrorCode =
  | "bad_request"
  | "unsupported"
  | "version_unsupported"
  | "busy"
  | "unavailable"
  | "browser_not_installed"
  | "internal";

export interface ProtocolErrorBody {
  readonly code: ProtocolErrorCode;
  readonly message: string;
  readonly installHint?: string;
}

export interface ProtocolRequest {
  readonly id: number;
  readonly method: DispatchedProtocolMethod;
  readonly params?: Readonly<Record<string, unknown>>;
}

export interface ProtocolHandlerContext {
  readonly signal: AbortSignal;
}

export interface CancelParams {
  readonly wireId?: number;
  readonly requestId?: string;
  readonly threadKey?: string;
}

export type ProtocolResponse =
  | { readonly id: number; readonly result: unknown }
  | { readonly id: number; readonly error: ProtocolErrorBody };

export class ProtocolError extends Error {
  readonly code: ProtocolErrorCode;
  readonly installHint?: string;

  constructor(code: ProtocolErrorCode, message: string, installHint?: string) {
    super(message);
    this.name = "ProtocolError";
    this.code = code;
    if (installHint !== undefined) {
      this.installHint = installHint;
    }
  }
}

export interface StdioGuardHandle {
  readonly writeFrame: (line: string) => void;
  readonly writeDiagnostic: (message: string) => void;
}

/**
 * Protects protocol stdout from accidental writes and removes ELECTRON_RUN_AS_NODE
 * before launching Chromium or loading browser libraries.
 */
export function installStdioGuards(): StdioGuardHandle {
  delete process.env["ELECTRON_RUN_AS_NODE"];

  const originalStdoutWrite = process.stdout.write.bind(process.stdout);
  const redirectedWrite: typeof process.stdout.write = (
    chunk: string | Uint8Array,
    encodingOrCb?: BufferEncoding | ((err?: Error | null) => void),
    cb?: (err?: Error | null) => void,
  ): boolean => {
    if (typeof encodingOrCb === "function") {
      return process.stderr.write(chunk, encodingOrCb);
    }
    if (encodingOrCb !== undefined) {
      return process.stderr.write(chunk, encodingOrCb, cb);
    }
    return process.stderr.write(chunk);
  };
  process.stdout.write = redirectedWrite;

  for (const method of ["log", "info", "debug", "warn", "error", "trace"] as const) {
    console[method] = (...args: unknown[]) => {
      process.stderr.write(`${Util.format(...args)}\n`);
    };
  }

  return {
    writeFrame(line: string): void {
      originalStdoutWrite(`${line}\n`);
    },
    writeDiagnostic(message: string): void {
      process.stderr.write(`[browser-helper] ${message}\n`);
    },
  };
}

export interface ProtocolHandlers {
  readonly initialize: (
    params: Readonly<Record<string, unknown>>,
    context?: ProtocolHandlerContext,
  ) => Promise<unknown> | unknown;
  readonly probe: (
    params: Readonly<Record<string, unknown>>,
    context?: ProtocolHandlerContext,
  ) => Promise<unknown> | unknown;
  readonly tab_request: (
    params: Readonly<Record<string, unknown>>,
    context?: ProtocolHandlerContext,
  ) => Promise<unknown> | unknown;
  /** Track 6A-2: installs the person's agent browser policy and closes the tabs it no longer allows. */
  readonly set_policy: (
    params: Readonly<Record<string, unknown>>,
    context?: ProtocolHandlerContext,
  ) => Promise<unknown> | unknown;
  readonly shutdown: (
    params: Readonly<Record<string, unknown>>,
    context?: ProtocolHandlerContext,
  ) => Promise<unknown> | unknown;
  readonly cancel?: (params: CancelParams) => boolean | void;
}

export interface StdioProtocolServerOptions {
  readonly handlers: ProtocolHandlers;
  readonly writeFrame: (line: string) => void;
  readonly writeDiagnostic?: (message: string) => void;
  readonly onShutdownComplete?: () => Promise<void> | void;
  readonly maxFrameBytes?: number;
  readonly maxInFlight?: number;
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isValidRequestId(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function parseCancelParams(
  rawParams: unknown,
): { readonly ok: true; readonly params: CancelParams } | { readonly ok: false; readonly message: string } {
  if (!isPlainRecord(rawParams)) {
    return { ok: false, message: "Cancel 'params' must be a JSON object." };
  }
  for (const key of Object.keys(rawParams)) {
    if (!CANCEL_PARAM_KEYS.has(key)) {
      return { ok: false, message: `Unknown cancel param key '${key}'.` };
    }
  }
  const rawWireId = rawParams["wireId"];
  let wireId: number | undefined;
  if (rawWireId !== undefined) {
    if (!isValidRequestId(rawWireId)) {
      return { ok: false, message: "Cancel 'wireId' must be a non-negative safe integer." };
    }
    wireId = rawWireId;
  }
  const rawRequestId = rawParams["requestId"];
  let requestId: string | undefined;
  if (rawRequestId !== undefined) {
    if (
      typeof rawRequestId !== "string" ||
      rawRequestId.length === 0 ||
      rawRequestId.length > MAX_CANCEL_REQUEST_ID_LENGTH
    ) {
      return {
        ok: false,
        message: `Cancel 'requestId' must be a non-empty string up to ${MAX_CANCEL_REQUEST_ID_LENGTH} characters.`,
      };
    }
    requestId = rawRequestId;
  }
  const rawThreadKey = rawParams["threadKey"];
  let threadKey: string | undefined;
  if (rawThreadKey !== undefined) {
    if (typeof rawThreadKey !== "string" || rawThreadKey.length === 0 || rawThreadKey.length > MAX_CANCEL_REQUEST_ID_LENGTH) {
      return {
        ok: false,
        message: `Cancel 'threadKey' must be a non-empty string up to ${MAX_CANCEL_REQUEST_ID_LENGTH} characters.`,
      };
    }
    threadKey = rawThreadKey;
  }
  if (wireId === undefined && requestId === undefined) {
    return { ok: false, message: "Cancel 'params' must specify at least one of 'wireId' or 'requestId'." };
  }
  return {
    ok: true,
    params: {
      ...(wireId !== undefined ? { wireId } : {}),
      ...(requestId !== undefined ? { requestId } : {}),
      ...(threadKey !== undefined ? { threadKey } : {}),
    },
  };
}

/**
 * Byte-framed NDJSON stdio server.
 * Splits strictly on 0x0a (LF) and strips a single trailing 0x0d (CR) so U+2028/U+2029 stay intact.
 */
export class StdioProtocolServer {
  private readonly handlers: ProtocolHandlers;
  private readonly writeFrame: (line: string) => void;
  private readonly writeDiagnostic: (message: string) => void;
  private readonly onShutdownComplete: (() => Promise<void> | void) | undefined;
  private readonly maxFrameBytes: number;
  private readonly maxInFlight: number;
  private readonly decoder = new TextDecoder("utf-8", { fatal: true });

  private chunks: Buffer[] = [];
  private bufferedBytes = 0;
  private discardingOversized = false;
  private readonly inFlightIds = new Set<number>();
  private readonly inFlightControllers = new Map<number, AbortController>();
  private readonly inFlightPromises = new Set<Promise<void>>();
  private shuttingDown = false;
  private shutdownHookRan = false;
  private shutdownPromise: Promise<void> | null = null;

  constructor(options: StdioProtocolServerOptions) {
    this.handlers = options.handlers;
    this.writeFrame = options.writeFrame;
    this.writeDiagnostic = options.writeDiagnostic ?? (() => undefined);
    this.onShutdownComplete = options.onShutdownComplete;
    this.maxFrameBytes = options.maxFrameBytes ?? MAX_FRAME_BYTES;
    this.maxInFlight = options.maxInFlight ?? DEFAULT_MAX_IN_FLIGHT;
  }

  get activeRequestCount(): number {
    return this.inFlightIds.size;
  }

  get isShuttingDown(): boolean {
    return this.shuttingDown;
  }

  /** Feeds a raw byte chunk from stdin into the LF-framed NDJSON parser. */
  pushChunk(chunk: Buffer | Uint8Array): void {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    let offset = 0;
    while (offset < buf.length) {
      const nl = buf.indexOf(0x0a, offset);
      if (nl === -1) {
        const tail = buf.subarray(offset);
        this.appendSegment(tail);
        return;
      }
      const segment = buf.subarray(offset, nl);
      offset = nl + 1;
      if (this.discardingOversized) {
        this.discardingOversized = false;
        this.chunks = [];
        this.bufferedBytes = 0;
        continue;
      }
      if (this.bufferedBytes + segment.length > this.maxFrameBytes) {
        this.chunks = [];
        this.bufferedBytes = 0;
        this.writeDiagnostic(`discarded oversized frame exceeding ${this.maxFrameBytes} bytes`);
        continue;
      }
      const lineBytes = this.collectLine(segment);
      this.handleFrameBytes(lineBytes);
    }
  }

  /** Flushes any trailing unterminated frame on stdin EOF and drains in-flight requests. */
  async end(): Promise<void> {
    if (!this.discardingOversized && this.bufferedBytes > 0) {
      const lineBytes = this.collectLine(Buffer.alloc(0));
      this.handleFrameBytes(lineBytes);
    } else {
      this.chunks = [];
      this.bufferedBytes = 0;
      this.discardingOversized = false;
    }
    this.shuttingDown = true;
    await this.drain();
    await this.runShutdownHookOnce();
  }

  /** Waits for all currently in-flight request handlers to settle. */
  async drain(): Promise<void> {
    while (this.inFlightPromises.size > 0) {
      await Promise.allSettled([...this.inFlightPromises]);
    }
  }

  private appendSegment(segment: Buffer): void {
    if (segment.length === 0 || this.discardingOversized) return;
    if (this.bufferedBytes + segment.length > this.maxFrameBytes) {
      this.discardingOversized = true;
      this.chunks = [];
      this.bufferedBytes = 0;
      this.writeDiagnostic(`discarding oversized frame exceeding ${this.maxFrameBytes} bytes`);
      return;
    }
    this.chunks.push(Buffer.from(segment));
    this.bufferedBytes += segment.length;
  }

  private collectLine(tail: Buffer): Buffer {
    const parts = this.chunks;
    if (tail.length > 0) parts.push(tail);
    const combined = parts.length === 1 ? (parts[0] ?? Buffer.alloc(0)) : Buffer.concat(parts, this.bufferedBytes + tail.length);
    this.chunks = [];
    this.bufferedBytes = 0;
    if (combined.length > 0 && combined[combined.length - 1] === 0x0d) {
      return combined.subarray(0, combined.length - 1);
    }
    return combined;
  }

  private handleFrameBytes(lineBytes: Buffer): void {
    if (lineBytes.length === 0) return;
    let text: string;
    try {
      text = this.decoder.decode(lineBytes);
    } catch {
      this.writeDiagnostic("dropped frame with invalid UTF-8");
      return;
    }
    if (text.trim().length === 0) return;

    let parsed: unknown;
    try {
      parsed = JSON.parse(text) as unknown;
    } catch {
      this.writeDiagnostic("dropped frame with invalid JSON");
      return;
    }

    if (!isPlainRecord(parsed)) {
      this.writeDiagnostic("dropped non-object request frame");
      return;
    }

    const hasId = Object.prototype.hasOwnProperty.call(parsed, "id");
    const rawId = parsed["id"];

    if (!hasId) {
      if (parsed["method"] !== "cancel") {
        this.writeDiagnostic("dropped request frame with missing or invalid id");
        return;
      }
      for (const key of Object.keys(parsed)) {
        if (!CANCEL_NOTIFICATION_KEYS.has(key)) {
          this.writeDiagnostic(`dropped cancel notification with unknown top-level key '${key}'`);
          return;
        }
      }
      const checked = parseCancelParams(parsed["params"]);
      if (!checked.ok) {
        this.writeDiagnostic(`dropped invalid cancel notification: ${checked.message}`);
        return;
      }
      this.handleCancel(checked.params);
      return;
    }

    if (!isValidRequestId(rawId)) {
      this.writeDiagnostic("dropped request frame with missing or invalid id");
      return;
    }
    const id = rawId;

    for (const key of Object.keys(parsed)) {
      if (!REQUEST_KEYS.has(key)) {
        this.sendError(id, "bad_request", `Unknown top-level request key '${key}'.`);
        return;
      }
    }

    const rawMethod = parsed["method"];
    if (typeof rawMethod !== "string") {
      this.sendError(id, "bad_request", "Request 'method' must be a string.");
      return;
    }
    if (!PROTOCOL_METHOD_SET.has(rawMethod)) {
      this.sendError(id, "unsupported", `Unsupported method '${rawMethod}'.`);
      return;
    }
    const method = rawMethod as ProtocolMethod;

    // Handle cancel BEFORE shuttingDown and BEFORE maxInFlight saturation checks.
    if (method === "cancel") {
      const checked = parseCancelParams(parsed["params"]);
      if (!checked.ok) {
        this.sendError(id, "bad_request", checked.message);
        return;
      }
      const cancelled = this.handleCancel(checked.params);
      this.sendResult(id, { ok: true, cancelled });
      return;
    }

    const rawParams = parsed["params"];
    if (rawParams !== undefined && !isPlainRecord(rawParams)) {
      this.sendError(id, "bad_request", "Request 'params' must be a JSON object when provided.");
      return;
    }
    const params: Readonly<Record<string, unknown>> = rawParams ?? {};

    if (this.shuttingDown) {
      this.sendError(id, "unavailable", "Browser helper is shutting down.");
      return;
    }
    if (this.inFlightIds.has(id)) {
      this.sendError(id, "bad_request", `Request id ${id} is already in flight.`);
      return;
    }
    if (this.inFlightIds.size >= this.maxInFlight) {
      this.sendError(id, "busy", `Too many concurrent requests (limit ${this.maxInFlight}).`);
      return;
    }

    this.dispatch({ id, method, params });
  }

  private handleCancel(params: CancelParams): boolean {
    if (params.wireId !== undefined) {
      const controller = this.inFlightControllers.get(params.wireId);
      if (controller !== undefined && !controller.signal.aborted) {
        controller.abort();
        return true;
      }
      return false;
    }
    if (this.handlers.cancel) {
      try {
        return this.handlers.cancel(params) === true;
      } catch (err) {
        this.writeDiagnostic(`cancel handler error: ${err instanceof Error ? err.message : String(err)}`);
      }
    }
    return false;
  }

  private dispatch(request: ProtocolRequest): void {
    const { id, method, params = {} } = request;
    if (method === "shutdown") {
      this.shuttingDown = true;
    }
    const controller = new AbortController();
    this.inFlightIds.add(id);
    this.inFlightControllers.set(id, controller);

    const priorInFlight = method === "shutdown" ? [...this.inFlightPromises] : [];

    const run = async (): Promise<void> => {
      try {
        if (method === "shutdown") {
          if (priorInFlight.length > 0) {
            await Promise.allSettled(priorInFlight);
          }
          const result = await this.handlers.shutdown(params, { signal: controller.signal });
          await this.runShutdownHookOnce();
          this.sendResult(id, result);
          return;
        }
        const result = await this.handlers[method](params, { signal: controller.signal });
        this.sendResult(id, result);
      } catch (err) {
        if (err instanceof ProtocolError) {
          this.sendError(id, err.code, err.message, err.installHint);
        } else {
          const message = err instanceof Error ? err.message : String(err);
          this.sendError(id, "internal", message);
        }
      } finally {
        this.inFlightIds.delete(id);
        this.inFlightControllers.delete(id);
      }
    };

    const task = run().finally(() => {
      this.inFlightPromises.delete(task);
    });
    this.inFlightPromises.add(task);
  }

  private async runShutdownHookOnce(): Promise<void> {
    if (this.shutdownHookRan) {
      if (this.shutdownPromise) await this.shutdownPromise;
      return;
    }
    this.shutdownHookRan = true;
    const hook = this.onShutdownComplete;
    if (!hook) return;
    this.shutdownPromise = Promise.resolve(hook()).catch((err: unknown) => {
      this.writeDiagnostic(`shutdown cleanup error: ${err instanceof Error ? err.message : String(err)}`);
    });
    await this.shutdownPromise;
  }

  private sendResult(id: number, result: unknown): void {
    const response: ProtocolResponse = { id, result };
    this.writeFrame(JSON.stringify(response));
  }

  private sendError(id: number, code: ProtocolErrorCode, message: string, installHint?: string): void {
    const error: ProtocolErrorBody = {
      code,
      message,
      ...(installHint !== undefined ? { installHint } : {}),
    };
    const response: ProtocolResponse = { id, error };
    this.writeFrame(JSON.stringify(response));
  }
}
