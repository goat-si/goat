import { desktopText } from "../i18n/desktopText.ts";
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { chmodSync, lstatSync, mkdirSync, unlinkSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { dirname, isAbsolute, join } from "node:path";
import type * as PasskeyPolicy from "./policy.ts";
import { isVerifiedPrivateUnixDir, verifyUnixSocketAncestorChain } from "./unixSocketAncestors.ts";
import {
  isValidAssertionResponse,
  isValidRegistrationResponse,
  isValidUnpaddedBase64Url,
  MAC_PASSKEY_BRIDGE_VERSION,
  MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
  MAX_PASSKEY_TIMEOUT_MS,
  MIN_PASSKEY_TIMEOUT_MS,
  PasskeyBridgeError,
  type DesktopPasskeyStateSnapshot,
  type MacNativePasskeyExecutor,
  type MacPasskeyBridgeRequest,
  type MacPasskeyBridgeWireError,
  type MacPasskeyBridgeWireRequest,
  type MacPasskeyBridgeWireResponse,
  type PasskeyBackendStatus,
  type PasskeyBridgeConnection,
  type PasskeyBridgeErrorCode,
  type PasskeyOperationKind,
  type PasskeyPromptPhase,
  type PasskeyRuntimePromptState,
} from "./types.ts";

/** Safe Unix domain socket path byte limit below macOS `SUN_LEN` (104 bytes). */
export const MAX_UNIX_SOCKET_PATH_BYTES = 96;

/**
 * Resolves a Unix domain socket path that always satisfies macOS `SUN_LEN` bounds.
 * When `runtimeDir` would produce a path exceeding `MAX_UNIX_SOCKET_PATH_BYTES`, derives a
 * deterministic owner-only directory in `/tmp` (`/tmp/g2pk-<uid>-<8hex>/pk.sock`).
 */
export function resolvePasskeySocketPath(options: {
  readonly socketPath?: string;
  readonly runtimeDir?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
}): string | null {
  if (options.socketPath !== undefined) {
    const byteLength = Buffer.byteLength(options.socketPath, "utf8");
    if (byteLength > MAX_UNIX_SOCKET_PATH_BYTES) {
      throw new Error(
        `Passkey bridge socket path exceeds ${MAX_UNIX_SOCKET_PATH_BYTES} bytes (${byteLength} bytes)`,
      );
    }
    return options.socketPath;
  }
  if (options.runtimeDir === undefined) {
    return null;
  }
  const candidate = join(options.runtimeDir, "pk.sock");
  if (Buffer.byteLength(candidate, "utf8") <= MAX_UNIX_SOCKET_PATH_BYTES) {
    return candidate;
  }
  const env = options.env ?? process.env;
  const uid = typeof process.getuid === "function" ? process.getuid() : 0;
  const hash = createHash("sha256").update(options.runtimeDir, "utf8").digest("hex").slice(0, 8);
  const xdgRuntimeDir = env["XDG_RUNTIME_DIR"];
  if (typeof xdgRuntimeDir === "string" && xdgRuntimeDir.length > 0 && isVerifiedPrivateUnixDir(xdgRuntimeDir)) {
    const xdgCandidate = join(xdgRuntimeDir, `g2pk-${hash}.sock`);
    if (Buffer.byteLength(xdgCandidate, "utf8") <= MAX_UNIX_SOCKET_PATH_BYTES) {
      return xdgCandidate;
    }
  }
  const tmpDir = env["TMPDIR"];
  if (typeof tmpDir === "string" && tmpDir.length > 0 && isAbsolute(tmpDir)) {
    const tmpCandidate = join(tmpDir, `g2pk-${uid}-${hash}`, "pk.sock");
    if (Buffer.byteLength(tmpCandidate, "utf8") <= MAX_UNIX_SOCKET_PATH_BYTES) {
      return tmpCandidate;
    }
  }
  return join("/tmp", `g2pk-${uid}-${hash}`, "pk.sock");
}

export interface PasskeyBridgeServerOptions {
  readonly executor: MacNativePasskeyExecutor;
  /** Runtime directory where the owner-only Unix socket will be created. */
  readonly runtimeDir?: string;
  /** Explicit socket path (overrides `runtimeDir`). */
  readonly socketPath?: string;
  /** Optional explicit per-session bearer token (primarily for deterministic tests). */
  readonly authToken?: string;
  /** Maximum accepted wire request size in bytes (defaults to 64 KiB). */
  readonly maxMessageBytes?: number;
  readonly now?: () => Date;
  readonly log?: (line: string) => void;
}

interface ActiveCeremony {
  readonly finished: Promise<void>;
  readonly finish: () => void;
  readonly requestId: string;
  readonly controller: AbortController;
  readonly timer: ReturnType<typeof setTimeout>;
  readonly startedAt: string;
  readonly operation: "assert" | "register";
  readonly rpId: string;
  readonly origin: string;
}

function sha256(value: string): Buffer {
  return createHash("sha256").update(value, "utf8").digest();
}

function verifyBearerToken(expected: string, candidate: unknown): boolean {
  if (typeof candidate !== "string" || candidate.length === 0) return false;
  return timingSafeEqual(sha256(expected), sha256(candidate));
}

function safeUnlink(filePath: string): void {
  try {
    unlinkSync(filePath);
  } catch {
    // Already absent.
  }
}

function mapErrorCodeToPromptPhase(code: PasskeyBridgeErrorCode): PasskeyPromptPhase {
  if (code === "user_cancelled") return "cancelled";
  if (code === "timed_out") return "timed_out";
  if (code === "blocked_origin") return "blocked_origin";
  return "unavailable";
}

function extractPromptTarget(payload: unknown): {
  readonly operation: PasskeyOperationKind;
  readonly rpId: string;
  readonly origin: string;
} | null {
  if (typeof payload !== "object" || payload === null || Array.isArray(payload)) return null;
  const p = payload as Record<string, unknown>;
  const operation = p["operation"];
  if (operation !== "assert" && operation !== "register") return null;
  const req = p["request"];
  if (typeof req !== "object" || req === null || Array.isArray(req)) return null;
  const r = req as Record<string, unknown>;
  if (typeof r["rpId"] !== "string" || typeof r["origin"] !== "string") return null;
  return { operation, rpId: r["rpId"], origin: r["origin"] };
}

// The origin policy and its vendored public suffix list load with the first bridge request, so app startup does not
// load them (the bridge only runs on macOS). A failed load is retried on the next request.
let passkeyPolicy: Promise<typeof PasskeyPolicy> | undefined;
function loadPasskeyPolicy(): Promise<typeof PasskeyPolicy> {
  passkeyPolicy ??= import("./policy.ts").catch((cause: unknown) => {
    passkeyPolicy = undefined;
    throw cause;
  });
  return passkeyPolicy;
}

function validateWirePayload(payload: unknown, policy: typeof PasskeyPolicy): MacPasskeyBridgeRequest {
  if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
    throw new PasskeyBridgeError("invalid_request", desktopText("passkeyMissingPayload"));
  }
  const p = payload as Record<string, unknown>;
  if (p["version"] !== MAC_PASSKEY_BRIDGE_VERSION) {
    throw new PasskeyBridgeError("protocol_mismatch", desktopText("passkeyPayloadVersion"));
  }
  const operation = p["operation"];
  if (operation !== "assert" && operation !== "register") {
    throw new PasskeyBridgeError("invalid_request", desktopText("passkeyOperationUnknown"));
  }
  const req = p["request"];
  if (typeof req !== "object" || req === null || Array.isArray(req)) {
    throw new PasskeyBridgeError("invalid_request", desktopText("passkeyCeremonyMissing"));
  }
  const r = req as Record<string, unknown>;
  const rpId = policy.validatePasskeyRpId(r["rpId"]);
  const origin = policy.validatePasskeyOriginAndPolicy(r["origin"], rpId);
  const challengeB64url = r["challengeB64url"];
  const timeoutMs = r["timeoutMs"];
  if (!isValidUnpaddedBase64Url(challengeB64url, 16, 1024)) {
    throw new PasskeyBridgeError("invalid_request", desktopText("passkeyChallengeInvalid"));
  }
  if (
    typeof timeoutMs !== "number" ||
    !Number.isInteger(timeoutMs) ||
    timeoutMs < MIN_PASSKEY_TIMEOUT_MS ||
    timeoutMs > MAX_PASSKEY_TIMEOUT_MS
  ) {
    throw new PasskeyBridgeError("invalid_request", desktopText("passkeyTimeoutInvalid"));
  }

  if (operation === "assert") {
    const allow = r["allowCredentialIdsB64url"];
    if (allow !== undefined && (!Array.isArray(allow) || allow.length > 64 || !allow.every((id) => isValidUnpaddedBase64Url(id, 1, 1024)))) {
      throw new PasskeyBridgeError("invalid_request", desktopText("passkeyCredentialIdsInvalid"));
    }
    return {
      operation: "assert",
      version: MAC_PASSKEY_BRIDGE_VERSION,
      request: {
        rpId,
        origin,
        challengeB64url,
        ...(allow !== undefined ? { allowCredentialIdsB64url: allow } : {}),
        ...(typeof r["userVerification"] === "string"
          ? { userVerification: r["userVerification"] as "required" | "preferred" | "discouraged" }
          : {}),
        timeoutMs,
      },
    };
  }

  const rpName = r["rpName"];
  const userIdB64url = r["userIdB64url"];
  const userName = r["userName"];
  const userDisplayName = r["userDisplayName"];
  if (
    typeof rpName !== "string" ||
    rpName.trim().length === 0 ||
    rpName.length > 256 ||
    typeof userName !== "string" ||
    userName.trim().length === 0 ||
    userName.length > 256 ||
    typeof userDisplayName !== "string" ||
    userDisplayName.trim().length === 0 ||
    userDisplayName.length > 256 ||
    !isValidUnpaddedBase64Url(userIdB64url, 1, 64)
  ) {
    throw new PasskeyBridgeError("invalid_request", desktopText("passkeyRegistrationInvalid"));
  }
  return {
    operation: "register",
    version: MAC_PASSKEY_BRIDGE_VERSION,
    request: {
      rpId,
      rpName,
      origin,
      challengeB64url,
      userIdB64url,
      userName,
      userDisplayName,
      ...(typeof r["residentKey"] === "string"
        ? { residentKey: r["residentKey"] as "required" | "preferred" | "discouraged" }
        : {}),
      ...(typeof r["userVerification"] === "string"
        ? { userVerification: r["userVerification"] as "required" | "preferred" | "discouraged" }
        : {}),
      ...(typeof r["attestation"] === "string"
        ? { attestation: r["attestation"] as "none" | "indirect" | "direct" }
        : {}),
      timeoutMs,
    },
  };
}

/**
 * Local Unix domain socket server bridging `goat2-host`'s `UnixSocketMacPasskeyBridge` to
 * macOS `AuthenticationServices` while publishing value-free ceremony prompt states to Electron UI.
 */
export class PasskeyBridgeServer {
  readonly #executor: MacNativePasskeyExecutor;
  readonly #socketPath: string | null;
  readonly #authToken: string;
  readonly #maxMessageBytes: number;
  readonly #now: () => Date;
  readonly #log: ((line: string) => void) | undefined;

  #server: Server | null = null;
  #listening = false;
  #disposed = false;
  #disposal: Promise<void> | null = null;
  readonly #probes = new Map<AbortController, Promise<unknown>>();
  readonly #sockets = new Set<Socket>();
  readonly #listeners = new Set<(state: DesktopPasskeyStateSnapshot) => void>();
  #activeCeremony: ActiveCeremony | null = null;
  #promptState: PasskeyRuntimePromptState | null = null;

  constructor(options: PasskeyBridgeServerOptions) {
    this.#executor = options.executor;
    this.#socketPath = resolvePasskeySocketPath({
      ...(options.socketPath !== undefined ? { socketPath: options.socketPath } : {}),
      ...(options.runtimeDir !== undefined ? { runtimeDir: options.runtimeDir } : {}),
    });
    this.#authToken = options.authToken ?? randomBytes(32).toString("base64url");
    this.#maxMessageBytes = options.maxMessageBytes ?? MAX_PASSKEY_BRIDGE_MESSAGE_BYTES;
    this.#now = options.now ?? (() => new Date());
    this.#log = options.log;
  }

  getConnection(): PasskeyBridgeConnection | null {
    if (!this.#listening || this.#socketPath === null) return null;
    return { socketPath: this.#socketPath, authToken: this.#authToken };
  }

  getStatus(): PasskeyBackendStatus {
    const base = this.#executor.status();
    if (base.platform === "mac_os" && base.available && !this.#listening) {
      return {
        ...base,
        available: false,
        supportsAssertion: false,
        supportsRegistration: false,
        unavailableReason: "macOS passkey bridge socket is not running",
      };
    }
    return base;
  }

  getState(): DesktopPasskeyStateSnapshot {
    return {
      status: this.getStatus(),
      activePrompt: this.#promptState,
    };
  }

  subscribe(listener: (state: DesktopPasskeyStateSnapshot) => void): () => void {
    this.#listeners.add(listener);
    let unsubscribed = false;
    return () => {
      if (unsubscribed) return;
      unsubscribed = true;
      this.#listeners.delete(listener);
    };
  }

  async start(): Promise<PasskeyBridgeConnection | null> {
    if (this.#disposed || this.#socketPath === null) return null;
    if (this.#listening) return this.getConnection();
    const probeController = new AbortController();
    const probe = Promise.resolve().then(() => this.#executor.probe?.(probeController.signal));
    this.#probes.set(probeController, probe);
    try {
      await probe;
    } catch {
      this.#log?.("passkey helper probe failed");
      this.#emitState();
      return null;
    } finally {
      this.#probes.delete(probeController);
    }
    const execStatus = this.#executor.status();
    if (!execStatus.available) {
      this.#log?.(execStatus.unavailableReason ?? "passkey helper unavailable");
      this.#emitState();
      return null;
    }
    if (this.#disposed) return null;
    const socketPath = this.#socketPath;

    const dir = dirname(socketPath);
    verifyUnixSocketAncestorChain(dir, { checkLeaf: false });
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    verifyUnixSocketAncestorChain(dir, { checkLeaf: true });
    const dirStat = lstatSync(dir);
    if (!dirStat.isDirectory() || dirStat.isSymbolicLink()) {
      throw new Error("Passkey bridge socket directory must be a real directory");
    }
    if (typeof process.getuid === "function" && dirStat.uid !== process.getuid()) {
      throw new Error("Passkey bridge socket directory is not owned by the current user");
    }
    chmodSync(dir, 0o700);
    safeUnlink(socketPath);

    const server = createServer((socket) => {
      this.#handleSocket(socket);
    });
    this.#server = server;

    await new Promise<void>((resolve, reject) => {
      const onError = (error: Error) => {
        server.removeListener("listening", onListening);
        reject(error);
      };
      const onListening = () => {
        server.removeListener("error", onError);
        try {
          chmodSync(socketPath, 0o600);
          this.#listening = true;
          resolve();
        } catch (error) {
          reject(error);
        }
      };
      server.once("error", onError);
      server.once("listening", onListening);
      server.listen(socketPath);
    });

    this.#emitState();
    return this.getConnection();
  }

  cancel(requestId?: string): { readonly cancelled: boolean } {
    const active = this.#activeCeremony;
    if (active === null) return { cancelled: false };
    if (requestId !== undefined && active.requestId !== requestId) {
      return { cancelled: false };
    }
    active.controller.abort(new PasskeyBridgeError("user_cancelled", desktopText("passkeyCancelled")));
    return { cancelled: true };
  }

  dispose(): Promise<void> {
    if (this.#disposal !== null) return this.#disposal;
    this.#disposed = true;
    const ceremony = this.#activeCeremony;
    const probes = [...this.#probes];
    for (const [controller] of probes) controller.abort();
    this.cancel();
    for (const socket of this.#sockets) {
      socket.destroy();
    }
    this.#sockets.clear();
    const server = this.#server;
    this.#server = null;
    this.#listening = false;
    this.#disposal = (async () => {
      if (server !== null) {
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
      if (this.#socketPath !== null) safeUnlink(this.#socketPath);
      await ceremony?.finished;
      await Promise.allSettled(probes.map(([, probe]) => probe));
      this.#listeners.clear();
    })();
    return this.#disposal;
  }

  #emitState(): void {
    const snapshot = this.getState();
    for (const listener of this.#listeners) {
      try {
        listener(snapshot);
      } catch (error) {
        this.#log?.(`passkeys: state listener error: ${String(error)}`);
      }
    }
  }

  #handleSocket(socket: Socket): void {
    this.#sockets.add(socket);
    let responded = false;
    let activeRequestId: string | null = null;

    socket.once("close", () => {
      this.#sockets.delete(socket);
      if (
        !responded &&
        activeRequestId !== null &&
        this.#activeCeremony?.requestId === activeRequestId
      ) {
        this.#activeCeremony.controller.abort(
          new PasskeyBridgeError("user_cancelled", desktopText("passkeyDisconnected")),
        );
      }
    });
    socket.on("error", () => {
      socket.destroy();
    });

    const chunks: Buffer[] = [];
    let totalBytes = 0;
    let handled = false;

    const sendAndClose = (response: MacPasskeyBridgeWireResponse) => {
      responded = true;
      if (socket.destroyed) return;
      socket.end(`${JSON.stringify(response)}\n`);
    };

    const failRequest = (
      error: MacPasskeyBridgeWireError,
      requestId?: string,
    ) => {
      sendAndClose({
        status: "error",
        version: MAC_PASSKEY_BRIDGE_VERSION,
        ...(requestId !== undefined ? { requestId } : {}),
        error,
      });
    };

    const bindActiveCeremony = (requestId: string) => {
      activeRequestId = requestId;
    };

    socket.on("data", (chunk: Buffer) => {
      if (handled) return;
      totalBytes += chunk.length;
      if (totalBytes > this.#maxMessageBytes) {
        handled = true;
        failRequest({
          code: "invalid_request",
          detail: desktopText("passkeyOversize"),
        });
        return;
      }
      chunks.push(chunk);
      const newlineIndex = chunk.indexOf(0x0a);
      if (newlineIndex === -1) return;

      handled = true;
      const fullBuffer = Buffer.concat(chunks);
      const lineEnd = fullBuffer.indexOf(0x0a);
      const line = fullBuffer.subarray(0, lineEnd).toString("utf8");
      void this.#processRequestLine(socket, line, bindActiveCeremony, sendAndClose, failRequest);
    });

    socket.on("end", () => {
      if (handled) return;
      handled = true;
      // 0-byte clean EOF is used by Rust's UnixSocketMacPasskeyBridge::is_ready() liveness probe.
      if (totalBytes === 0) {
        responded = true;
        socket.end();
        return;
      }
      const line = Buffer.concat(chunks).toString("utf8").trim();
      if (line.length === 0) {
        responded = true;
        socket.end();
        return;
      }
      void this.#processRequestLine(socket, line, bindActiveCeremony, sendAndClose, failRequest);
    });
  }

  async #processRequestLine(
    socket: Socket,
    line: string,
    bindActiveCeremony: (requestId: string) => void,
    sendAndClose: (response: MacPasskeyBridgeWireResponse) => void,
    failRequest: (error: MacPasskeyBridgeWireError, requestId?: string) => void,
  ): Promise<void> {
    let raw: unknown;
    try {
      raw = JSON.parse(line);
    } catch {
      failRequest({ code: "invalid_request", detail: desktopText("passkeyMalformed") });
      return;
    }
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
      failRequest({ code: "invalid_request", detail: desktopText("passkeyObject") });
      return;
    }

    const envelope = raw as Partial<MacPasskeyBridgeWireRequest> & Record<string, unknown>;
    const requestId =
      typeof envelope["requestId"] === "string" && envelope["requestId"].trim().length > 0
        ? envelope["requestId"].trim()
        : undefined;

    if (envelope["version"] !== MAC_PASSKEY_BRIDGE_VERSION) {
      failRequest(
        { code: "protocol_mismatch", detail: desktopText("passkeyProtocol") },
        requestId,
      );
      return;
    }

    if (!verifyBearerToken(this.#authToken, envelope["authToken"])) {
      failRequest(
        { code: "unauthorized", detail: desktopText("passkeyUnauthorized") },
        requestId,
      );
      return;
    }

    if (requestId === undefined) {
      failRequest({ code: "invalid_request", detail: desktopText("passkeyRequestId") });
      return;
    }

    let policy: typeof PasskeyPolicy | undefined;
    let policyError: unknown;
    try {
      policy = await loadPasskeyPolicy();
    } catch (error) {
      policyError = error;
    }
    // The client or the bridge may have gone while the policy loaded: nothing to answer, no prompt state to publish.
    if (socket.destroyed || this.#disposed) return;

    let payload: MacPasskeyBridgeRequest;
    try {
      // A policy that failed to load fails closed below (invalid_request), like any other validation error.
      if (policy === undefined) throw policyError;
      payload = validateWirePayload(envelope["payload"], policy);
    } catch (error) {
      const bridgeErr =
        error instanceof PasskeyBridgeError
          ? error
          : new PasskeyBridgeError("invalid_request", desktopText("passkeyRequestInvalid"));
      if (bridgeErr.code === "blocked_origin") {
        const target = extractPromptTarget(envelope["payload"]);
        if (target !== null) {
          const timestamp = this.#now().toISOString();
          this.#promptState = {
            requestId,
            operation: target.operation,
            rpId: target.rpId,
            origin: target.origin,
            phase: "blocked_origin",
            requiresUserPresence: true,
            startedAt: timestamp,
            settledAt: timestamp,
            detail: bridgeErr.detail,
          };
          this.#emitState();
        }
      }
      failRequest({ code: bridgeErr.code, detail: bridgeErr.detail }, requestId);
      return;
    }

    const execStatus = this.#executor.status();
    if (!execStatus.available || (payload.operation === "assert" && !execStatus.supportsAssertion) ||
        (payload.operation === "register" && !execStatus.supportsRegistration)) {
      const timestamp = this.#now().toISOString();
      const detail = execStatus.unavailableReason ?? "macOS passkey helper does not support this operation";
      this.#promptState = { requestId, operation: payload.operation, rpId: payload.request.rpId,
        origin: payload.request.origin, phase: "unavailable", requiresUserPresence: true,
        startedAt: timestamp, settledAt: timestamp, detail };
      this.#emitState();
      failRequest({ code: "bridge_unavailable", detail }, requestId);
      return;
    }

    if (this.#activeCeremony !== null) {
      failRequest(
        {
          code: "human_presence_required",
          detail: desktopText("passkeyBusy"),
        },
        requestId,
      );
      return;
    }

    const startedAt = this.#now().toISOString();
    const controller = new AbortController();
    const timeoutMs = payload.request.timeoutMs;
    const timer = setTimeout(() => {
      controller.abort(new PasskeyBridgeError("timed_out", desktopText("passkeyTimedOut")));
    }, timeoutMs);

    let finish!: () => void;
    const finished = new Promise<void>((resolve) => { finish = resolve; });
    const ceremony: ActiveCeremony = {
      finished,
      finish,
      requestId,
      controller,
      timer,
      startedAt,
      operation: payload.operation,
      rpId: payload.request.rpId,
      origin: payload.request.origin,
    };
    this.#activeCeremony = ceremony;
    bindActiveCeremony(requestId);
    this.#promptState = {
      requestId,
      operation: payload.operation,
      rpId: payload.request.rpId,
      origin: payload.request.origin,
      phase: "pending_presence",
      requiresUserPresence: true,
      startedAt,
      settledAt: null,
      detail: null,
    };
    this.#emitState();

    if (socket.destroyed) {
      controller.abort(new PasskeyBridgeError("user_cancelled", desktopText("passkeyDisconnected")));
    }

    try {
      const responsePayload = await this.#executor.execute(payload, controller.signal);
      if (
        (payload.operation === "assert" &&
          (responsePayload.operation !== "assertion" || !isValidAssertionResponse(responsePayload.response))) ||
        (payload.operation === "register" &&
          (responsePayload.operation !== "registration" || !isValidRegistrationResponse(responsePayload.response)))
      ) {
        throw new PasskeyBridgeError("bridge_error", desktopText("passkeyResponseInvalid"));
      }

      this.#promptState = {
        requestId,
        operation: payload.operation,
        rpId: payload.request.rpId,
        origin: payload.request.origin,
        phase: "completed",
        requiresUserPresence: true,
        startedAt,
        settledAt: this.#now().toISOString(),
        detail: null,
      };
      sendAndClose({
        status: "ok",
        version: MAC_PASSKEY_BRIDGE_VERSION,
        requestId,
        payload: responsePayload,
      });
    } catch (error) {
      const bridgeErr =
        error instanceof PasskeyBridgeError
          ? error
          : new PasskeyBridgeError("bridge_error", desktopText("passkeyFailed"));
      this.#promptState = {
        requestId,
        operation: payload.operation,
        rpId: payload.request.rpId,
        origin: payload.request.origin,
        phase: mapErrorCodeToPromptPhase(bridgeErr.code),
        requiresUserPresence: true,
        startedAt,
        settledAt: this.#now().toISOString(),
        detail: bridgeErr.detail,
      };
      failRequest({ code: bridgeErr.code, detail: bridgeErr.detail }, requestId);
    } finally {
      clearTimeout(timer);
      if (this.#activeCeremony === ceremony) {
        this.#activeCeremony = null;
      }
      this.#emitState();
      ceremony.finish();
    }
  }
}
