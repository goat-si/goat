// Native Messaging port manager: connectNative("com.goat.browser_bridge"),
// 768 KiB symmetric chunking, 4-step mutual HMAC handshake, 30s/90s heartbeat with
// 60s sleep-wake 15s grace, capped 1s..30s backoff, 4096-entry reqId LRU dedupe,
// and 1000ms deadline safety margin on budgetMs.

import {
  buildAuthResponse,
  buildHelloFrame,
  decodePairKeyBytes,
  describeAuthErrorCode,
  detectBrowserFamilyAndVersion,
  generateNonce,
  parseAuthChallengeFrame,
  parseAuthErrorFrame,
  parseAuthOkFrame,
  parseStrictPreAuthJson,
  verifyAuthOk,
  type PersistentIdentityStore,
} from "./auth.ts";
import {
  ChunkReassembler,
  encodeOutboundFrames,
  isChunkFrame,
  rejectDuplicateJsonObjectKeys,
} from "./framing.ts";
import { readNativeHostFailure } from "./nativeHostFailure.ts";
import {
  BridgeOperationError,
  CHALLENGE_TTL_MS,
  CHUNK_THRESHOLD_BYTES,
  DEADLINE_SAFETY_MARGIN_MS,
  HEARTBEAT_INTERVAL_MS,
  HEARTBEAT_TIMEOUT_MS,
  MAX_CLOCK_SKEW_MS,
  MAX_HOST_FRAME_BYTES,
  NATIVE_HOST_NAME,
  PROTOCOL_VERSION,
  RECONNECT_BASE_MS,
  RECONNECT_MAX_MS,
  REQ_ID_LRU_CAPACITY,
  SLEEP_WAKE_GRACE_MS,
  SLEEP_WAKE_JUMP_THRESHOLD_MS,
  isRecord,
  parseScriptCall,
  toErrorMessage,
  type BridgeConnectionStatus,
  type BridgeErrorPayload,
  type CdpCallFrame,
  type LifecycleOp,
  type LifecycleReqFrame,
  type OutboundBridgeFrame,
} from "./protocol.ts";

export interface ClockAdapter {
  wallNow(): number;
  monoNow(): number;
  setTimeout(fn: () => void, ms: number): ReturnType<typeof setTimeout>;
  clearTimeout(id: ReturnType<typeof setTimeout>): void;
  setInterval(fn: () => void, ms: number): ReturnType<typeof setInterval>;
  clearInterval(id: ReturnType<typeof setInterval>): void;
}

export const SYSTEM_CLOCK: ClockAdapter = {
  wallNow: () => Date.now(),
  monoNow: () => performance.now(),
  setTimeout: (fn, ms) => globalThis.setTimeout(fn, ms),
  clearTimeout: (id) => globalThis.clearTimeout(id),
  setInterval: (fn, ms) => globalThis.setInterval(fn, ms),
  clearInterval: (id) => globalThis.clearInterval(id),
};

/**
 * Deterministic wall-clock heartbeat liveness monitor with OS sleep/wake jump grace.
 */
export class HeartbeatMonitor {
  private lastPongWallMs: number;
  private lastTickWallMs: number;
  private graceUntilWallMs = 0;

  constructor(nowMs: number) {
    this.lastPongWallMs = nowMs;
    this.lastTickWallMs = nowMs;
  }

  recordActivity(nowMs: number): void {
    this.lastPongWallMs = nowMs;
    this.lastTickWallMs = nowMs;
    this.graceUntilWallMs = 0;
  }

  checkLiveness(nowMs: number): boolean {
    const wallDelta = Math.max(0, nowMs - this.lastTickWallMs);
    this.lastTickWallMs = nowMs;
    if (wallDelta > SLEEP_WAKE_JUMP_THRESHOLD_MS) {
      const candidateGrace = nowMs + SLEEP_WAKE_GRACE_MS;
      if (candidateGrace > this.graceUntilWallMs) {
        this.graceUntilWallMs = candidateGrace;
      }
      return true;
    }
    if (nowMs < this.graceUntilWallMs) {
      return true;
    }
    return nowMs - this.lastPongWallMs <= HEARTBEAT_TIMEOUT_MS;
  }

  getGraceUntilWallMs(): number {
    return this.graceUntilWallMs;
  }
}

interface ReqDedupeEntry {
  readonly state: "in_flight" | "done";
  readonly response?: OutboundBridgeFrame;
}

/**
 * Bounded O(1) insertion-order LRU cache for `reqId` deduplication (4,096 entries).
 */
export class BoundedReqIdLru {
  private readonly capacity: number;
  private readonly entries = new Map<string, ReqDedupeEntry>();

  constructor(capacity: number = REQ_ID_LRU_CAPACITY) {
    this.capacity = capacity;
  }

  size(): number {
    return this.entries.size;
  }

  get(reqId: string): ReqDedupeEntry | undefined {
    const existing = this.entries.get(reqId);
    if (existing !== undefined) {
      this.entries.delete(reqId);
      this.entries.set(reqId, existing);
    }
    return existing;
  }

  markInFlight(reqId: string): boolean {
    if (this.entries.has(reqId)) {
      this.get(reqId);
      return false;
    }
    this.set(reqId, { state: "in_flight" });
    return true;
  }

  markDone(reqId: string, response: OutboundBridgeFrame): void {
    this.set(reqId, { state: "done", response });
  }

  private set(reqId: string, entry: ReqDedupeEntry): void {
    if (this.entries.has(reqId)) {
      this.entries.delete(reqId);
    } else if (this.entries.size >= this.capacity) {
      const oldestKey = this.entries.keys().next().value;
      if (oldestKey !== undefined) {
        this.entries.delete(oldestKey);
      }
    }
    this.entries.set(reqId, entry);
  }
}

export function computeEffectiveBudgetMs(budgetMs: number): number {
  if (!Number.isFinite(budgetMs)) return 0;
  return Math.max(0, Math.floor(budgetMs - DEADLINE_SAFETY_MARGIN_MS));
}

export interface NativePortHandlers {
  readonly onLifecycleReq: (req: LifecycleReqFrame, effectiveBudgetMs: number) => Promise<unknown>;
  readonly onCdpCall: (req: CdpCallFrame, effectiveBudgetMs: number) => Promise<unknown>;
  readonly getAttachedTabIds: () => readonly number[];
  readonly onStatusChange?: (status: BridgeConnectionStatus) => void;
  readonly onAuthenticated?: (meta: {
    readonly epoch: string;
    readonly profileKey: string;
    readonly hostVersion: string;
  }) => void;
  readonly onDisconnected?: (reason: string) => void;
}

export interface NativePortDeps {
  readonly connectNative: (hostName: string) => chrome.runtime.Port;
  readonly getExtensionId: () => string;
  readonly getExtensionVersion: () => string;
  readonly getUserAgent: () => string;
  readonly getCapabilities?: () => readonly string[];
  readonly getFileSchemeAccess?: () => boolean | undefined;
  readonly identityStore: PersistentIdentityStore;
  readonly clock?: ClockAdapter;
  readonly hostName?: string;
}

interface HandshakeState {
  readonly instanceId: string;
  readonly clientNonce: string;
  serverNonce: string | null;
  expectedSessionId: string | null;
  pairKeyBytes: Uint8Array | null;
  pendingBootstrapPairKey: string | null;
  hostVersion: string | null;
  epoch: string | null;
}

const MIN_HOST_FRAME_BYTES = 4_096;
const MIN_CHUNK_THRESHOLD_BYTES = 1_024;

export class NativePortManager {
  private readonly deps: NativePortDeps;
  private readonly handlers: NativePortHandlers;
  private readonly clock: ClockAdapter;
  private readonly hostName: string;

  private port: chrome.runtime.Port | null = null;
  private reassembler = new ChunkReassembler();
  /** Of one host: another one starts its request ids over. */
  private reqDedupe = new BoundedReqIdLru(REQ_ID_LRU_CAPACITY);
  private heartbeat: HeartbeatMonitor | null = null;
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectDelayMs = RECONNECT_BASE_MS;

  private status: BridgeConnectionStatus = "off";
  private authenticated = false;
  private handshake: HandshakeState | null = null;
  /** A hello waits for its challenge. The shim replays one it could not deliver, so a second would mix two handshakes. */
  private helloSent = false;
  /** Runs from the host's running status until it is authenticated: a hello lost with an old host has no other end. */
  private handshakeTimer: ReturnType<typeof setTimeout> | null = null;
  private epoch: string | null = null;
  private profileKey: string | null = null;
  private hostVersion: string | null = null;
  private lastErrorCode: string | null = null;
  private lastErrorMessage: string | null = null;
  private maxOutboundFrameBytes = MAX_HOST_FRAME_BYTES;
  private chunkThresholdBytes = CHUNK_THRESHOLD_BYTES;
  private inFlightRpcCount = 0;
  private suppressAutoReconnect = false;

  constructor(deps: NativePortDeps, handlers: NativePortHandlers) {
    this.deps = deps;
    this.handlers = handlers;
    this.clock = deps.clock ?? SYSTEM_CLOCK;
    this.hostName = deps.hostName ?? NATIVE_HOST_NAME;
  }

  getStatus(): BridgeConnectionStatus {
    return this.status;
  }

  isAuthenticated(): boolean {
    return this.authenticated;
  }

  getEpoch(): string | null {
    return this.epoch;
  }

  getProfileKey(): string | null {
    return this.profileKey;
  }

  getHostVersion(): string | null {
    return this.hostVersion;
  }

  getLastError(): { readonly code: string | null; readonly message: string | null } {
    return { code: this.lastErrorCode, message: this.lastErrorMessage };
  }

  getInFlightRpcCount(): number {
    return this.inFlightRpcCount;
  }

  getReconnectDelayMs(): number {
    return this.reconnectDelayMs;
  }

  private setStatus(next: BridgeConnectionStatus): void {
    if (this.status === next) return;
    this.status = next;
    this.handlers.onStatusChange?.(next);
  }

  private setError(code: string, message: string): void {
    this.lastErrorCode = code;
    this.lastErrorMessage = message;
    this.setStatus("error");
  }

  async connect(): Promise<void> {
    this.clearReconnectTimer();
    this.suppressAutoReconnect = false;
    if (this.port !== null) {
      return;
    }

    this.lastErrorCode = null;
    this.lastErrorMessage = null;
    this.setStatus("connecting");

    let port: chrome.runtime.Port;
    try {
      port = this.deps.connectNative(this.hostName);
    } catch (err) {
      this.setError("not_installed", toErrorMessage(err));
      this.scheduleReconnect();
      return;
    }

    this.port = port;
    this.authenticated = false;
    this.reassembler.clear();

    // The host's first request can arrive while auth.ok is still being verified: until then one message at a time.
    let handled = Promise.resolve();
    port.onMessage.addListener((message: unknown) => {
      if (this.port !== port) return;
      handled = handled.then(() => {
        const handshaking = !this.authenticated;
        const done = this.handlePortMessage(port, message);
        return handshaking ? done : undefined;
      });
    });
    port.onDisconnect.addListener(() => {
      const failure = readNativeHostFailure();
      if (this.port !== port) return;
      if (failure !== null) this.setError(failure.code, failure.message);
      this.handlePortDisconnect("port_disconnected");
    });

    await this.beginHelloHandshake(port);
  }

  private async beginHelloHandshake(activePort: chrome.runtime.Port): Promise<void> {
    this.helloSent = true;
    try {
      const identity = await this.deps.identityStore.loadOrCreate();
      if (this.port !== activePort) {
        return;
      }
      const clientNonce = generateNonce();
      const { browserFamily, chromeVersion } = detectBrowserFamilyAndVersion(
        this.deps.getUserAgent(),
      );
      this.handshake = {
        instanceId: identity.instanceId,
        clientNonce,
        serverNonce: null,
        expectedSessionId: null,
        pairKeyBytes: identity.pairKey ? decodePairKeyBytes(identity.pairKey) : null,
        pendingBootstrapPairKey: null,
        hostVersion: null,
        epoch: null,
      };
      const hello = buildHelloFrame({
        extensionId: this.deps.getExtensionId(),
        extensionVersion: this.deps.getExtensionVersion(),
        browserFamily,
        chromeVersion,
        instanceId: identity.instanceId,
        profileLabel: identity.profileLabel,
        clientNonce,
        ...(this.deps.getCapabilities ? { capabilities: this.deps.getCapabilities() } : {}),
        fileSchemeAccess: this.deps.getFileSchemeAccess?.(),
      });
      this.postRawFrame(hello);
    } catch (err) {
      if (this.port !== activePort) return;
      this.lastErrorCode = "handshake_init_failed";
      this.lastErrorMessage = toErrorMessage(err);
      this.disconnectInternal("handshake_init_failed", true);
    }
  }

  async reconnectNow(): Promise<void> {
    this.disconnectInternal("manual_reconnect", false);
    this.reconnectDelayMs = RECONNECT_BASE_MS;
    await this.connect();
  }

  ensureConnected(): void {
    if (this.port === null && !this.suppressAutoReconnect) {
      void this.connect();
    }
  }

  disconnect(reason: string = "manual_disconnect"): void {
    this.suppressAutoReconnect = true;
    this.disconnectInternal(reason, false);
    this.setStatus("off");
  }

  sendFrame(frame: OutboundBridgeFrame): boolean {
    if (!this.port || !this.authenticated) {
      return false;
    }
    try {
      this.postChunkedFrame(frame);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * Handle a raw UTF-8 JSON message string (e.g., from chunk reassembly or tests) with strict
   * pre-auth 16 KiB + duplicate-key scanning before JSON.parse.
   */
  async handleRawJsonString(raw: string): Promise<void> {
    const activePort = this.port;
    if (!this.authenticated) {
      const parsed = parseStrictPreAuthJson(raw);
      await this.handleDecodedObject(activePort, parsed);
      return;
    }
    rejectDuplicateJsonObjectKeys(raw);
    const parsed: unknown = JSON.parse(raw);
    if (isRecord(parsed)) {
      await this.handleDecodedObject(activePort, parsed);
    }
  }

  /**
   * Exposed for deterministic heartbeat testing and watchdog ticks.
   */
  runHeartbeatTick(): void {
    if (!this.port || !this.authenticated || !this.heartbeat) {
      return;
    }
    const now = this.clock.wallNow();
    if (!this.heartbeat.checkLiveness(now)) {
      this.lastErrorCode = "heartbeat_timeout";
      this.lastErrorMessage = "Local GOAT host did not respond to heartbeat.";
      this.disconnectInternal("heartbeat_timeout", true);
      return;
    }
    this.postRawFrame({
      v: PROTOCOL_VERSION,
      t: "ping",
      ts: now,
      epoch: this.epoch ?? "",
      attachedTabs: this.handlers.getAttachedTabIds(),
    });
  }

  private async handlePortMessage(
    activePort: chrome.runtime.Port,
    message: unknown,
  ): Promise<void> {
    if (this.port !== activePort) return;
    try {
      if (typeof message === "string") {
        await this.handleRawJsonString(message);
        return;
      }
      if (!isRecord(message)) {
        return;
      }
      if (isChunkFrame(message)) {
        // Pre-auth control frames are strictly <= 16 KiB single frames; never buffer 8 MiB chunks pre-auth.
        if (!this.authenticated) {
          this.lastErrorCode = "invalid_frame";
          this.lastErrorMessage = "Chunked frames are rejected before authentication.";
          this.disconnectInternal("invalid_frame", true);
          return;
        }
        const reassembled = this.reassembler.feed(message, this.clock.wallNow());
        if (reassembled !== null) {
          await this.handleRawJsonString(reassembled);
        }
        return;
      }
      await this.handleDecodedObject(activePort, message);
    } catch (err) {
      if (this.port !== activePort) return;
      this.lastErrorCode = "invalid_frame";
      this.lastErrorMessage = toErrorMessage(err);
      this.disconnectInternal("invalid_frame", true);
    }
  }

  private async handleDecodedObject(
    activePort: chrome.runtime.Port | null,
    msg: Record<string, unknown>,
  ): Promise<void> {
    if (activePort !== null && this.port !== activePort) return;
    const t = msg["t"];
    if (typeof t !== "string") return;

    if (t === "host_status" && typeof msg["running"] === "boolean") {
      this.limitHandshake(msg["running"]);
      // A host that runs again after a quick restart is a new one, and nothing said that the old one had gone.
      if (!msg["running"] || this.authenticated) {
        this.stopHeartbeat();
        // The port stays open, but nobody waits for an answer any more.
        if (this.authenticated) this.handlers.onDisconnected?.("host_stopped");
        this.authenticated = false;
        if (!this.helloSent) this.handshake = null;
        this.reassembler.clear();
        this.setStatus("connecting");
      }
      if (msg["running"] && this.port !== null && !this.helloSent) await this.beginHelloHandshake(this.port);
      return;
    }

    const authErr = parseAuthErrorFrame(msg);
    if (authErr !== null) {
      this.lastErrorCode = authErr.code;
      this.lastErrorMessage = describeAuthErrorCode(authErr.code, authErr.message);
      const shouldStopReconnect =
        authErr.code === "replaced_by_newer_connection" ||
        authErr.code === "extension_update_required" ||
        authErr.code === "host_update_required";
      if (shouldStopReconnect) {
        this.suppressAutoReconnect = true;
      }
      this.setStatus(authErr.code === "replaced_by_newer_connection" ? "off" : "error");
      this.disconnectInternal(authErr.code, !shouldStopReconnect);
      return;
    }

    if (!this.authenticated) {
      if (activePort !== null) {
        await this.handleHandshakeMessage(activePort, msg);
      }
      return;
    }

    this.heartbeat?.recordActivity(this.clock.wallNow());

    if (t === "ping") {
      const ts = typeof msg["ts"] === "number" ? msg["ts"] : this.clock.wallNow();
      this.postRawFrame({
        v: PROTOCOL_VERSION,
        t: "pong",
        ts,
        epoch: this.epoch ?? "",
        attachedTabs: this.handlers.getAttachedTabIds(),
      });
      return;
    }

    if (t === "pong") {
      return;
    }

    if (t === "lifecycle.req") {
      await this.dispatchLifecycleReq(msg);
      return;
    }

    if (t === "cdp.call" || t === "cdp.send") {
      await this.dispatchCdpCall(msg);
    }
  }

  private async handleHandshakeMessage(
    activePort: chrome.runtime.Port,
    msg: Record<string, unknown>,
  ): Promise<void> {
    const hs = this.handshake;
    if (!hs || this.port !== activePort) return;

    const challenge = parseAuthChallengeFrame(msg);
    if (challenge !== null) {
      this.helloSent = false;
      const nowMs = this.clock.wallNow();
      if (Math.abs(nowMs - challenge.issuedAtMs) > MAX_CLOCK_SKEW_MS) {
        this.setError(
          "clock_skew_exceeded",
          describeAuthErrorCode("clock_skew_exceeded", "Clock skew exceeded 30 seconds on auth.challenge."),
        );
        this.disconnectInternal("clock_skew_exceeded", true);
        return;
      }
      const effectiveTtlMs = Math.min(challenge.expiresInMs, CHALLENGE_TTL_MS);
      if (effectiveTtlMs <= 0 || nowMs - challenge.issuedAtMs > effectiveTtlMs) {
        this.setError("challenge_expired", describeAuthErrorCode("challenge_expired", "Authentication challenge already expired."));
        this.disconnectInternal("challenge_expired", true);
        return;
      }

      // Hold bootstrapPairKey in memory ONLY when unpaired; never persist until auth.ok verifies serverProof!
      if (challenge.bootstrapPairKey !== undefined && hs.pairKeyBytes === null) {
        hs.pairKeyBytes = decodePairKeyBytes(challenge.bootstrapPairKey);
        hs.pendingBootstrapPairKey = challenge.bootstrapPairKey;
      }
      if (!hs.pairKeyBytes) {
        this.lastErrorCode = "invalid_proof";
        this.lastErrorMessage = "Missing local pairing key for bridge authentication.";
        await this.deps.identityStore.replaceUnpairedInstance();
        if (this.port !== activePort) return;
        this.setStatus("error");
        this.disconnectInternal("missing_pair_key", true);
        return;
      }
      hs.serverNonce = challenge.serverNonce;
      hs.hostVersion = challenge.hostVersion;
      hs.epoch = challenge.epoch;

      const response = await buildAuthResponse({
        pairKeyBytes: hs.pairKeyBytes,
        extensionId: this.deps.getExtensionId(),
        instanceId: hs.instanceId,
        clientNonce: hs.clientNonce,
        challenge,
        respondedAtMs: this.clock.wallNow(),
      });
      // Guard across async boundary: abort if port disconnected or handshake was replaced.
      if (this.port !== activePort || this.handshake !== hs) {
        return;
      }
      hs.expectedSessionId = response.sessionId;
      this.postRawFrame(response);
      this.limitHandshake(true);
      return;
    }

    const okFrame = parseAuthOkFrame(msg);
    if (okFrame !== null) {
      if (!hs.pairKeyBytes || !hs.serverNonce || !hs.expectedSessionId || !hs.epoch) {
        this.setError("invalid_proof", "Received auth.ok before auth.challenge.");
        this.disconnectInternal("unexpected_auth_ok", true);
        return;
      }
      const verified = await verifyAuthOk({
        pairKeyBytes: hs.pairKeyBytes,
        extensionId: this.deps.getExtensionId(),
        instanceId: hs.instanceId,
        clientNonce: hs.clientNonce,
        serverNonce: hs.serverNonce,
        expectedEpoch: hs.epoch,
        expectedSessionId: hs.expectedSessionId,
        okFrame,
      });
      // Guard across async boundary: abort if port disconnected or handshake was replaced.
      if (this.port !== activePort || this.handshake !== hs) {
        return;
      }
      if (!verified) {
        hs.pendingBootstrapPairKey = null;
        this.setError("invalid_proof", "Host serverProof or epoch verification failed.");
        this.disconnectInternal("invalid_server_proof", true);
        return;
      }

      // Persist bootstrap pair key ONLY after mutual serverProof verification succeeds!
      if (hs.pendingBootstrapPairKey !== null) {
        await this.deps.identityStore.persistBootstrapPairKeyOnce(hs.pendingBootstrapPairKey, hs.instanceId);
        if (this.port !== activePort || this.handshake !== hs) {
          return;
        }
      }

      this.authenticated = true;
      this.limitHandshake(false);
      if (okFrame.epoch !== this.epoch) this.reqDedupe = new BoundedReqIdLru(REQ_ID_LRU_CAPACITY);
      this.epoch = okFrame.epoch;
      this.profileKey = okFrame.profileKey;
      this.hostVersion = hs.hostVersion;
      this.maxOutboundFrameBytes = Math.max(
        MIN_HOST_FRAME_BYTES,
        Math.min(okFrame.maxHostFrameBytes, MAX_HOST_FRAME_BYTES),
      );
      this.chunkThresholdBytes = Math.max(
        MIN_CHUNK_THRESHOLD_BYTES,
        Math.min(okFrame.chunkThresholdBytes, CHUNK_THRESHOLD_BYTES, this.maxOutboundFrameBytes),
      );
      this.reconnectDelayMs = RECONNECT_BASE_MS;
      this.lastErrorCode = null;
      this.lastErrorMessage = null;
      this.handshake = null;

      this.startHeartbeat();
      this.setStatus("on");
      this.handlers.onAuthenticated?.({
        epoch: okFrame.epoch,
        profileKey: okFrame.profileKey,
        hostVersion: this.hostVersion ?? "unknown",
      });
    }
  }

  private async dispatchLifecycleReq(msg: Record<string, unknown>): Promise<void> {
    const op = msg["op"];
    if (typeof op !== "string") return;
    await this.dispatchRequest(msg, "Lifecycle request", async (request, effectiveBudgetMs) => {
      const frame: LifecycleReqFrame = {
        ...request,
        t: "lifecycle.req",
        op: op as LifecycleOp,
        ...(isRecord(msg["payload"]) ? { payload: msg["payload"] } : {}),
      };
      const value = await this.handlers.onLifecycleReq(frame, effectiveBudgetMs);
      return { v: PROTOCOL_VERSION, t: "lifecycle.res", reqId: request.reqId, ok: true, value };
    });
  }

  private async dispatchCdpCall(msg: Record<string, unknown>): Promise<void> {
    const { tabId, method, sessionId } = msg;
    if (typeof tabId !== "number" || typeof method !== "string") return;
    await this.dispatchRequest(msg, "CDP call", async (request, effectiveBudgetMs) => {
      const frame: CdpCallFrame = {
        ...request,
        t: msg["t"] === "cdp.send" ? "cdp.send" : "cdp.call",
        tabId,
        method,
        ...parseScriptCall(method, msg),
        ...(typeof sessionId === "string" ? { sessionId } : {}),
        ...(isRecord(msg["params"]) ? { params: msg["params"] } : {}),
      };
      const result = await this.handlers.onCdpCall(frame, effectiveBudgetMs);
      return { v: PROTOCOL_VERSION, t: "cdp.res", reqId: request.reqId, ok: true, result };
    });
  }

  /** Runs one host request at most once per id, within its budget, and answers it. */
  private async dispatchRequest(
    msg: Record<string, unknown>,
    label: string,
    run: (request: RequestEnvelope, effectiveBudgetMs: number) => Promise<OutboundBridgeFrame>,
  ): Promise<void> {
    const { reqId, deadlineMs, budgetMs } = msg;
    if (typeof reqId !== "string" || typeof deadlineMs !== "number" || typeof budgetMs !== "number") return;

    const { reqDedupe } = this;
    const existing = reqDedupe.get(reqId);
    if (existing !== undefined) {
      if (existing.state === "done" && existing.response) this.sendFrame(existing.response);
      return;
    }

    const t = msg["t"] === "lifecycle.req" ? "lifecycle.res" : "cdp.res";
    const effectiveBudgetMs = computeEffectiveBudgetMs(budgetMs);
    let response: OutboundBridgeFrame;
    reqDedupe.markInFlight(reqId);
    this.inFlightRpcCount += 1;
    try {
      if (effectiveBudgetMs <= 0) {
        throw new BridgeOperationError({
          code: "timeout",
          message: `${label} budget exhausted within 1000ms safety margin.`,
          nothingSent: true,
        });
      }
      response = await this.raceWithBudget(
        run({ v: PROTOCOL_VERSION, reqId, deadlineMs, budgetMs }, effectiveBudgetMs),
        effectiveBudgetMs,
        `${label} exceeded budget.`,
      );
    } catch (err) {
      response = { v: PROTOCOL_VERSION, t, reqId, ok: false, error: normalizeErrorPayload(err) };
    } finally {
      this.inFlightRpcCount = Math.max(0, this.inFlightRpcCount - 1);
    }

    // A new host would take an answer meant for the old one as its own.
    if (reqDedupe !== this.reqDedupe) return;
    reqDedupe.markDone(reqId, response);
    this.sendFrame(response);
  }

  private async raceWithBudget<T>(
    work: Promise<T>,
    effectiveBudgetMs: number,
    timeoutMessage: string,
  ): Promise<T> {
    let timer: ReturnType<typeof setTimeout> | null = null;
    try {
      const timeoutPromise = new Promise<never>((_, reject) => {
        timer = this.clock.setTimeout(() => {
          reject(
            new BridgeOperationError({
              code: "timeout",
              message: timeoutMessage,
              nothingSent: false,
            }),
          );
        }, effectiveBudgetMs);
      });
      return await Promise.race([work, timeoutPromise]);
    } finally {
      if (timer !== null) {
        this.clock.clearTimeout(timer);
      }
    }
  }

  private postRawFrame(frame: OutboundBridgeFrame): void {
    if (!this.port) return;
    this.port.postMessage(frame);
  }

  private postChunkedFrame(frame: OutboundBridgeFrame): void {
    if (!this.port) return;
    const serialized = JSON.stringify(frame);
    const wireFrames = encodeOutboundFrames(
      serialized,
      this.chunkThresholdBytes,
      this.maxOutboundFrameBytes,
    );
    if (wireFrames.length === 1) {
      this.port.postMessage(frame);
      return;
    }
    for (const chunkJson of wireFrames) {
      const parsed: unknown = JSON.parse(chunkJson);
      this.port.postMessage(parsed);
    }
  }

  private startHeartbeat(): void {
    this.stopHeartbeat();
    this.heartbeat = new HeartbeatMonitor(this.clock.wallNow());
    this.heartbeatTimer = this.clock.setInterval(() => {
      this.runHeartbeatTick();
    }, HEARTBEAT_INTERVAL_MS);
  }

  private stopHeartbeat(): void {
    if (this.heartbeatTimer !== null) {
      this.clock.clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
    this.heartbeat = null;
  }

  private handlePortDisconnect(reason: string): void {
    if (this.port === null) return;
    this.disconnectInternal(reason, !this.suppressAutoReconnect);
  }

  private disconnectInternal(reason: string, shouldScheduleReconnect: boolean): void {
    this.stopHeartbeat();
    this.limitHandshake(false);
    const port = this.port;
    this.port = null;
    this.authenticated = false;
    this.handshake = null;
    this.helloSent = false;
    this.reassembler.clear();

    if (port !== null) {
      try {
        port.disconnect();
      } catch {
        // Ignore already-closed port.
      }
    }

    if (this.status !== "error" && !this.suppressAutoReconnect) {
      this.setStatus(shouldScheduleReconnect ? "connecting" : "off");
    }

    this.handlers.onDisconnected?.(reason);

    if (shouldScheduleReconnect && !this.suppressAutoReconnect) {
      this.scheduleReconnect();
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer !== null || this.suppressAutoReconnect) return;
    const delay = this.reconnectDelayMs;
    this.reconnectDelayMs = Math.min(RECONNECT_MAX_MS, this.reconnectDelayMs * 2);
    this.reconnectTimer = this.clock.setTimeout(() => {
      this.reconnectTimer = null;
      void this.connect();
    }, delay);
  }

  /** While on, the host has to answer in this time, or the connection is made again. */
  private limitHandshake(on: boolean): void {
    if (this.handshakeTimer !== null) this.clock.clearTimeout(this.handshakeTimer);
    this.handshakeTimer = on ? this.clock.setTimeout(() => this.disconnectInternal("handshake_timeout", true), CHALLENGE_TTL_MS) : null;
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      this.clock.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }
}

type RequestEnvelope = Pick<CdpCallFrame, "v" | "reqId" | "deadlineMs" | "budgetMs">;

function normalizeErrorPayload(err: unknown): BridgeErrorPayload {
  if (err instanceof BridgeOperationError) {
    return err.toPayload();
  }
  return {
    code: "internal_error",
    message: toErrorMessage(err),
    nothingSent: false,
  };
}
