/**
 * Slack Socket Mode WebSocket sidecar with handoff-gated ACK, bounded envelope dedup,
 * monotonic lease fencing with TTL self-expiry, credential verification, tier rate-limited
 * outbound delivery with partial-failure reporting, and clean shutdown.
 */
import { routeSlackInteraction } from "./agentRouting.ts";
import type { SlackAttachmentPolicy } from "./attachments.ts";
import { deliverSlackOutboundMessage, SlackAckHandoffGate } from "./handoff.ts";
import {
  MAX_RETRY_AFTER_MS,
  parseRetryAfterMs,
  SlackHttp429Error,
  SlackRateLimitQueue,
  SlackSidecarShutdownError,
  type SlackRateLimitQueueOptions,
} from "./rateLimiter.ts";
import {
  DEFAULT_SLACK_CHUNK_CHARS,
  MAX_SLACK_REPLY_CHUNKS,
  routeSlackEvent,
  type SlackRoutingConfig,
} from "./routing.ts";
import {
  createSlackLeaseFence,
  defaultSlackClock,
  redactSlackError,
  redactSlackTokens,
  SLACK_WS_CLOSED,
  SLACK_WS_CLOSING,
  SLACK_WS_OPEN,
  type SlackClock,
  type SlackHttpFetch,
  type SlackInboundEnvelope,
  type SlackLeaseFence,
  type SlackOutboundMessage,
  type SlackOutboundResult,
  type SlackSidecarEvent,
  type SlackSidecarState,
  type SlackSidecarStatus,
  type SlackWebSocketCloseEvent,
  type SlackWebSocketFactory,
  type SlackWebSocketLike,
  type SlackWebSocketMessageEvent,
} from "./types.ts";
import {
  asRecord,
  callSlackAuthTest,
  createTimedAbortScope,
  decodeWsMessageData,
  defaultFetchImpl,
  defaultWebSocketFactory,
  isValidSlackSocketUrl,
  requestSlackSocketUrl,
  SlackApiError,
  SlackAuthError,
  SlackLeaseFenceError,
  slackWebApiContextWithQueue,
  type SlackAuthInfo,
  type SlackWebApiContext,
} from "./webApi.ts";

export {
  isValidSlackSocketUrl,
  SlackApiError,
  SlackAuthError,
  SlackLeaseFenceError,
  type SlackAuthInfo,
};

const DEFAULT_SLACK_API_BASE_URL = "https://slack.com/api";
const DEFAULT_MAX_ENVELOPE_DEDUP = 1000;
export const DEFAULT_ACK_TIMEOUT_MS = 2_500;
const DEFAULT_RECONNECT_INITIAL_MS = 1_000;
const DEFAULT_RECONNECT_MAX_MS = 30_000;
const DEFAULT_RECONNECT_MULTIPLIER = 2;
const DEFAULT_RECONNECT_JITTER_RATIO = 0.2;
const NON_RETRYABLE_OPEN_ERRORS: ReadonlySet<string> = new Set([
  "invalid_auth",
  "token_revoked",
  "account_inactive",
  "not_allowed_token_type",
  "missing_scope",
]);

export type SlackRevocationSidecarEvent = Extract<
  SlackSidecarEvent,
  { readonly type: "revocation" }
>;

export interface SlackReconnectPolicy {
  readonly initialDelayMs?: number;
  readonly maxDelayMs?: number;
  readonly multiplier?: number;
  readonly jitterRatio?: number;
  readonly random?: () => number;
}

export interface SlackSocketSidecarOptions {
  readonly connectionId: string;
  readonly appToken: string;
  readonly botToken: string;
  readonly botUserId: string;
  readonly initialLeaseSeq: number;
  readonly initialLeaseExpiresAtMs?: number;
  readonly teamId?: string;
  readonly apiBaseUrl?: string;
  readonly channelScope?: "all" | "listed";
  readonly allowedChannelIds?: ReadonlySet<string>;
  readonly trackedThreadKeys?: ReadonlySet<string>;
  readonly isTrackedThread?: (channelId: string, threadTs: string) => boolean;
  readonly attachmentPolicy?: SlackAttachmentPolicy;
  readonly allowExternalUsers?: boolean;
  /**
   * Emit `agent_session_stopped`, `surface_opened` and `interaction` events. Off by default: until
   * the host handles them, these envelopes are ACKed and dropped exactly as before.
   */
  readonly emitAgentEvents?: boolean;
  readonly maxChunkChars?: number;
  readonly maxReplyChunks?: number;
  readonly maxEnvelopeDedupSize?: number;
  readonly ackTimeoutMs?: number;
  readonly reconnect?: SlackReconnectPolicy;
  readonly rateLimiter?: SlackRateLimitQueue;
  readonly rateLimitOptions?: SlackRateLimitQueueOptions;
  readonly fetchImpl?: SlackHttpFetch;
  readonly webSocketFactory?: SlackWebSocketFactory;
  readonly clock?: SlackClock;
  readonly onInbound?: (envelope: SlackInboundEnvelope) => void | Promise<void>;
  readonly onRevocation?: (event: SlackRevocationSidecarEvent) => void | Promise<void>;
  readonly onEvent?: (event: SlackSidecarEvent) => void | Promise<void>;
}

export class SlackSocketSidecar {
  private readonly connectionId: string;
  private readonly appToken: string;
  private readonly botToken: string;
  private readonly apiBaseUrl: string;
  private routingConfig: SlackRoutingConfig;
  private readonly maxChunkChars: number;
  private readonly maxReplyChunks: number;
  private readonly reconnectPolicy: Required<SlackReconnectPolicy>;
  private readonly rateLimiter: SlackRateLimitQueue;
  private readonly fetchImpl: SlackHttpFetch;
  private readonly webSocketFactory: SlackWebSocketFactory;
  private readonly clock: SlackClock;
  private readonly handoffGate: SlackAckHandoffGate;
  private readonly onInbound?: (envelope: SlackInboundEnvelope) => void | Promise<void>;
  private readonly onRevocation?: (event: SlackRevocationSidecarEvent) => void | Promise<void>;
  private readonly onEvent?: (event: SlackSidecarEvent) => void | Promise<void>;

  private lease: SlackLeaseFence;
  private state: SlackSidecarState = "idle";
  private socket: SlackWebSocketLike | null = null;
  private readonly intentionalCloseSockets = new WeakSet<SlackWebSocketLike>();
  private reconnectTimer: unknown = null;
  private leaseExpiryTimer: unknown = null;
  private reconnectAttempt = 0;
  private approximateConnectionTime: number | undefined = undefined;
  private lastConnectedAt: string | undefined = undefined;
  private lastError: string | undefined = undefined;
  private disconnectedReason: string | undefined = undefined;
  private connectInFlight: Promise<void> | null = null;
  private readonly lifecycleAbort = new AbortController();
  private readonly emitAgentEvents: boolean;

  constructor(options: SlackSocketSidecarOptions) {
    if (!Number.isSafeInteger(options.initialLeaseSeq) || options.initialLeaseSeq < 1) {
      throw new Error("initialLeaseSeq must be a positive safe integer");
    }
    this.connectionId = options.connectionId;
    this.appToken = options.appToken;
    this.botToken = options.botToken;
    this.apiBaseUrl = (options.apiBaseUrl ?? DEFAULT_SLACK_API_BASE_URL).replace(/\/+$/, "");
    this.clock = options.clock ?? defaultSlackClock;
    this.lease = createSlackLeaseFence(
      options.connectionId,
      options.initialLeaseSeq,
      options.initialLeaseExpiresAtMs,
    );
    this.routingConfig = {
      botUserId: options.botUserId,
      teamId: options.teamId ?? "",
      ...(options.channelScope !== undefined ? { channelScope: options.channelScope } : {}),
      ...(options.allowedChannelIds !== undefined
        ? { allowedChannelIds: options.allowedChannelIds }
        : {}),
      ...(options.trackedThreadKeys !== undefined
        ? { trackedThreadKeys: options.trackedThreadKeys }
        : {}),
      ...(options.isTrackedThread !== undefined ? { isTrackedThread: options.isTrackedThread } : {}),
      ...(options.attachmentPolicy !== undefined
        ? { attachmentPolicy: options.attachmentPolicy }
        : {}),
      ...(options.allowExternalUsers !== undefined
        ? { allowExternalUsers: options.allowExternalUsers }
        : {}),
    };
    this.maxChunkChars = options.maxChunkChars ?? DEFAULT_SLACK_CHUNK_CHARS;
    this.maxReplyChunks = Math.max(1, options.maxReplyChunks ?? MAX_SLACK_REPLY_CHUNKS);
    this.handoffGate = new SlackAckHandoffGate(
      this.clock,
      Math.max(1, options.ackTimeoutMs ?? DEFAULT_ACK_TIMEOUT_MS),
      Math.max(1, options.maxEnvelopeDedupSize ?? DEFAULT_MAX_ENVELOPE_DEDUP),
    );
    this.emitAgentEvents = options.emitAgentEvents === true;
    this.reconnectPolicy = {
      initialDelayMs: options.reconnect?.initialDelayMs ?? DEFAULT_RECONNECT_INITIAL_MS,
      maxDelayMs: options.reconnect?.maxDelayMs ?? DEFAULT_RECONNECT_MAX_MS,
      multiplier: options.reconnect?.multiplier ?? DEFAULT_RECONNECT_MULTIPLIER,
      jitterRatio: options.reconnect?.jitterRatio ?? DEFAULT_RECONNECT_JITTER_RATIO,
      random: options.reconnect?.random ?? Math.random,
    };
    this.rateLimiter =
      options.rateLimiter ??
      new SlackRateLimitQueue({
        clock: this.clock,
        ...options.rateLimitOptions,
      });
    this.fetchImpl = options.fetchImpl ?? defaultFetchImpl;
    this.webSocketFactory = options.webSocketFactory ?? defaultWebSocketFactory;
    if (options.onInbound !== undefined) {
      this.onInbound = options.onInbound;
    }
    if (options.onRevocation !== undefined) {
      this.onRevocation = options.onRevocation;
    }
    if (options.onEvent !== undefined) {
      this.onEvent = options.onEvent;
    }
    this.armLeaseExpiryTimer();
  }

  getLease(): SlackLeaseFence {
    return this.lease;
  }

  isLeaseActive(): boolean {
    return this.state !== "lease_lost" && this.state !== "stopped";
  }

  getStatus(): SlackSidecarStatus {
    return {
      connectionId: this.connectionId,
      leaseKey: this.lease.leaseKey,
      leaseSeq: this.lease.leaseSeq,
      state: this.state,
      reconnectAttempt: this.reconnectAttempt,
      ...(this.approximateConnectionTime !== undefined
        ? { approximateConnectionTime: this.approximateConnectionTime }
        : {}),
      ...(this.lastError !== undefined ? { lastError: this.lastError } : {}),
      ...(this.lastConnectedAt !== undefined ? { lastConnectedAt: this.lastConnectedAt } : {}),
      ...(this.disconnectedReason !== undefined
        ? { disconnectedReason: this.disconnectedReason }
        : {}),
    };
  }

  /**
   * Advances or renews the sidecar's active lease fence. Accepts strictly greater `leaseSeq`
   * values (or equal `leaseSeq` when strictly extending `expiresAtMs`) for the same
   * `connectionId` and `leaseKey`. Re-arms the TTL self-expiry watchdog.
   */
  updateLease(nextLease: SlackLeaseFence): boolean {
    if (this.checkLeaseExpiry() || !this.isLeaseActive()) return false;
    if (
      nextLease.connectionId !== this.lease.connectionId ||
      nextLease.leaseKey !== this.lease.leaseKey
    ) {
      return false;
    }
    if (!Number.isSafeInteger(nextLease.leaseSeq) || nextLease.leaseSeq < this.lease.leaseSeq) {
      return false;
    }
    if (
      nextLease.expiresAtMs !== undefined &&
      (!Number.isFinite(nextLease.expiresAtMs) || nextLease.expiresAtMs <= this.clock.now())
    ) {
      return false;
    }
    const isSeqAdvance = nextLease.leaseSeq > this.lease.leaseSeq;
    const isTtlRenewal =
      nextLease.leaseSeq === this.lease.leaseSeq &&
      nextLease.expiresAtMs !== undefined &&
      (this.lease.expiresAtMs === undefined || nextLease.expiresAtMs > this.lease.expiresAtMs);
    if (!isSeqAdvance && !isTtlRenewal) {
      return false;
    }

    const previousSeq = this.lease.leaseSeq;
    this.lease = nextLease;
    this.armLeaseExpiryTimer();
    this.emit({ type: "lease_updated", previousSeq, lease: this.lease });
    this.emitStatus();
    return true;
  }

  /**
   * Revokes the active lease, immediately halting reconnects, cancelling TTL/ACK timers,
   * aborting queued outbound calls, and cleanly closing the Socket Mode WebSocket (code 1000).
   */
  revokeLease(reason: string, expectedSeq?: number): boolean {
    if (this.state === "lease_lost") return false;
    if (expectedSeq !== undefined && expectedSeq < this.lease.leaseSeq) {
      return false;
    }
    const safeReason = redactSlackTokens(reason);
    this.clearReconnectTimer();
    this.clearLeaseExpiryTimer();
    this.handoffGate.cancelAll();
    this.state = "lease_lost";
    this.disconnectedReason = safeReason;
    this.lifecycleAbort.abort("lease_lost");
    this.rateLimiter.abortAll(`lease_lost:${safeReason}`);
    this.closeActiveSocket(1000, "lease_lost");
    this.emit({
      type: "lease_lost",
      connectionId: this.connectionId,
      leaseKey: this.lease.leaseKey,
      leaseSeq: this.lease.leaseSeq,
      reason: safeReason,
    });
    this.emitStatus();
    return true;
  }

  /**
   * Verifies the bot token via Slack `auth.test` through the rate limiter, checking that
   * `team_id` and `user_id` match configured values (or learning them if previously unset).
   * Throws a redacted {@link SlackAuthError} on `ok: false` or workspace/bot mismatch.
   */
  async verifyCredentials(): Promise<SlackAuthInfo> {
    if (this.checkLeaseExpiry() || this.state === "lease_lost") {
      throw new SlackLeaseFenceError(
        `Slack lease ${this.lease.leaseKey} lost; refusing auth.test`,
        this.lease.leaseSeq,
        this.lease.leaseSeq,
      );
    }
    if (this.state === "stopped") {
      throw new SlackSidecarShutdownError("Slack sidecar is stopped");
    }

    const info = await this.rateLimiter.enqueue({ method: "auth.test" }, async ({ signal }) =>
      callSlackAuthTest(
        this.fetchImpl,
        this.apiBaseUrl,
        this.botToken,
        signal,
        () => this.state === "lease_lost" || this.state === "stopped",
        () => this.disconnectedReason,
      ),
    );

    const expectedTeamId = this.routingConfig.teamId.trim();
    if (expectedTeamId.length > 0 && info.teamId !== expectedTeamId) {
      throw new SlackAuthError(
        "team_mismatch",
        `Slack auth.test team_id ${info.teamId} does not match expected teamId ${expectedTeamId}`,
      );
    }

    const expectedBotUserId = this.routingConfig.botUserId.trim();
    if (expectedBotUserId.length > 0 && info.botUserId !== expectedBotUserId) {
      throw new SlackAuthError(
        "bot_user_mismatch",
        `Slack auth.test user_id ${info.botUserId} does not match expected botUserId ${expectedBotUserId}`,
      );
    }

    if (expectedTeamId.length === 0 || expectedBotUserId.length === 0) {
      this.routingConfig = {
        ...this.routingConfig,
        teamId: expectedTeamId.length > 0 ? expectedTeamId : info.teamId,
        botUserId: expectedBotUserId.length > 0 ? expectedBotUserId : info.botUserId,
      };
    }

    return info;
  }

  /**
   * Opens a Socket Mode WebSocket via `apps.connections.open` and begins receiving envelopes.
   */
  async start(): Promise<void> {
    this.checkLeaseExpiry();
    if (this.state === "lease_lost") {
      throw new SlackLeaseFenceError(
        "Cannot start Slack sidecar after lease loss",
        this.lease.leaseSeq,
        this.lease.leaseSeq,
      );
    }
    if (this.state === "stopped") {
      throw new SlackSidecarShutdownError("Sidecar is stopped");
    }
    if (this.connectInFlight !== null) {
      return this.connectInFlight;
    }
    this.clearReconnectTimer();
    const attempt = this.openConnection();
    this.connectInFlight = attempt;
    try {
      await attempt;
    } finally {
      if (this.connectInFlight === attempt) {
        this.connectInFlight = null;
      }
    }
  }

  /**
   * Posts an outbound reply via `chat.postMessage` after verifying the monotonic lease fence,
   * chunking raw text BEFORE escaping/formatting mrkdwn (enabled by default, capped at 10
   * chunks), disabling unfurls by default, and reporting non-retryable `partial_unknown` when
   * chunk `k > 0` fails after earlier chunks were already delivered.
   */
  async postMessage(request: SlackOutboundMessage): Promise<SlackOutboundResult> {
    return deliverSlackOutboundMessage({
      request,
      maxChunkChars: this.maxChunkChars,
      maxReplyChunks: this.maxReplyChunks,
      rateLimiter: this.rateLimiter,
      fetchImpl: this.fetchImpl,
      apiBaseUrl: this.apiBaseUrl,
      botToken: this.botToken,
      assertActiveLease: (seq) => this.assertActiveLease(seq),
      isShutdown: () => this.state === "lease_lost" || this.state === "stopped",
      shutdownReason: () => this.disconnectedReason,
    });
  }

  /**
   * Runs Web API calls for the host under the active lease: every HTTP attempt goes through the
   * tier rate limiter (HTTP 429 Retry-After pauses and retries) and re-checks the lease fence,
   * so a stale or lost lease never reaches Slack.
   */
  async callWebApi<T>(leaseSeq: number, run: (ctx: SlackWebApiContext) => Promise<T>): Promise<T> {
    this.assertActiveLease(leaseSeq);
    const ctx = slackWebApiContextWithQueue(
      {
        fetchImpl: this.fetchImpl,
        apiBaseUrl: this.apiBaseUrl,
        botToken: this.botToken,
        isShutdown: () => this.state === "lease_lost" || this.state === "stopped",
        shutdownReason: () => this.disconnectedReason,
      },
      this.rateLimiter,
      () => this.assertActiveLease(leaseSeq),
    );
    return run(ctx);
  }

  /**
   * Throws unless `leaseSeq` is the active, unexpired lease (for work that ends outside a Web API
   * call, e.g. publishing a downloaded file).
   */
  assertLease(leaseSeq: number): void {
    this.assertActiveLease(leaseSeq);
  }

  /**
   * Gracefully shuts down the sidecar, closing the WebSocket, cancelling timers,
   * and aborting any queued outbound requests. Idempotent.
   */
  shutdown(reason = "shutdown"): void {
    const safeReason = redactSlackTokens(reason);
    this.clearReconnectTimer();
    this.clearLeaseExpiryTimer();
    this.handoffGate.cancelAll();
    this.lifecycleAbort.abort(safeReason);
    this.rateLimiter.abortAll(safeReason);
    this.closeActiveSocket(1000, safeReason);
    if (this.state !== "lease_lost" && this.state !== "stopped") {
      this.state = "stopped";
      this.disconnectedReason = safeReason;
      this.emitStatus();
    }
  }

  private checkLeaseExpiry(): boolean {
    if (
      this.isLeaseActive() &&
      this.lease.expiresAtMs !== undefined &&
      this.clock.now() >= this.lease.expiresAtMs
    ) {
      this.revokeLease("lease_expired");
      return true;
    }
    return false;
  }

  private armLeaseExpiryTimer(): void {
    this.clearLeaseExpiryTimer();
    if (!this.isLeaseActive() || this.lease.expiresAtMs === undefined) {
      return;
    }
    const delayMs = this.lease.expiresAtMs - this.clock.now();
    if (delayMs <= 0) {
      this.revokeLease("lease_expired");
      return;
    }
    this.leaseExpiryTimer = this.clock.setTimeout(() => {
      this.leaseExpiryTimer = null;
      this.checkLeaseExpiry();
    }, delayMs);
  }

  private clearLeaseExpiryTimer(): void {
    if (this.leaseExpiryTimer !== null) {
      this.clock.clearTimeout(this.leaseExpiryTimer);
      this.leaseExpiryTimer = null;
    }
  }

  private assertActiveLease(requestLeaseSeq: number): void {
    this.checkLeaseExpiry();
    if (this.state === "lease_lost") {
      throw new SlackLeaseFenceError(
        `Slack lease ${this.lease.leaseKey} lost; refusing outbound call`,
        this.lease.leaseSeq,
        requestLeaseSeq,
      );
    }
    if (this.state === "stopped") {
      throw new SlackSidecarShutdownError("Slack sidecar is stopped");
    }
    if (requestLeaseSeq !== this.lease.leaseSeq) {
      throw new SlackLeaseFenceError(
        `Stale Slack lease sequence ${requestLeaseSeq} (active=${this.lease.leaseSeq})`,
        this.lease.leaseSeq,
        requestLeaseSeq,
      );
    }
  }

  private canContinueConnecting(): boolean {
    return !this.checkLeaseExpiry() && this.isLeaseActive() && this.state !== "error";
  }

  private async openConnection(): Promise<void> {
    if (!this.canContinueConnecting()) return;
    if (this.state !== "reconnecting") {
      this.state = "connecting";
      this.emitStatus();
    }

    const openScope = createTimedAbortScope(this.lifecycleAbort.signal, this.clock);
    let wssUrl: string;
    try { wssUrl = await requestSlackSocketUrl(this.fetchImpl, this.apiBaseUrl, this.appToken, openScope.signal); }
    finally { openScope.dispose(); }
    if (!this.canContinueConnecting()) return;

    const socket = await this.webSocketFactory(wssUrl);
    if (!this.canContinueConnecting()) {
      this.intentionalCloseSockets.add(socket);
      try {
        socket.close(1000, "stopped");
      } catch {
        // Ignore close errors on aborted startup sockets.
      }
      return;
    }

    this.closeActiveSocket(1000, "replaced");
    this.socket = socket;

    socket.addEventListener("message", (event: SlackWebSocketMessageEvent) => {
      if (this.socket !== socket) return;
      this.handleSocketMessage(socket, event);
    });
    socket.addEventListener("close", (event: SlackWebSocketCloseEvent) => {
      this.handleSocketClose(socket, event);
    });
    socket.addEventListener("error", (event: unknown) => {
      if (this.socket !== socket || !this.isLeaseActive()) return;
      const message = redactSlackError(event);
      this.lastError = message;
      this.emit({
        type: "error",
        connectionId: this.connectionId,
        code: "websocket_error",
        message,
        retryable: true,
      });
    });
  }

  private handleSocketMessage(
    socket: SlackWebSocketLike,
    event: SlackWebSocketMessageEvent,
  ): void {
    if (this.checkLeaseExpiry() || !this.isLeaseActive()) return;
    const raw = decodeWsMessageData(event.data);
    if (raw === null) return;

    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      this.emit({
        type: "error",
        connectionId: this.connectionId,
        code: "invalid_envelope_json",
        message: "Received non-JSON Socket Mode frame",
        retryable: true,
      });
      return;
    }

    const envelope = asRecord(parsed);
    if (envelope === undefined || typeof envelope.type !== "string") return;

    const envelopeId =
      typeof envelope.envelope_id === "string" && envelope.envelope_id.length > 0
        ? envelope.envelope_id
        : undefined;

    switch (envelope.type) {
      case "hello":
        this.handleHello(envelope);
        return;
      case "disconnect":
        this.handleDisconnect(envelope);
        return;
      case "events_api":
        void this.handleEventsApiEnvelope(socket, envelope, envelopeId);
        return;
      case "interactive":
        this.handleInteractiveEnvelope(socket, envelope, envelopeId);
        return;
      default:
        if (envelopeId !== undefined) {
          const duplicate = this.handoffGate.recordEnvelopeId(envelopeId);
          this.sendAck(socket, envelopeId);
          this.emit({ type: "ack", envelopeId, duplicate });
        }
        return;
    }
  }

  private async handleEventsApiEnvelope(
    socket: SlackWebSocketLike,
    envelope: Record<string, unknown>,
    envelopeId: string | undefined,
  ): Promise<void> {
    if (this.checkLeaseExpiry() || !this.isLeaseActive()) return;

    if (envelopeId !== undefined) {
      if (this.handoffGate.hasSeen(envelopeId)) {
        this.sendAck(socket, envelopeId);
        this.emit({ type: "ack", envelopeId, duplicate: true });
        return;
      }
      if (this.handoffGate.isInFlight(envelopeId)) return;
    }

    const decision = routeSlackEvent(envelope.payload, this.routingConfig);
    if (decision.kind === "ignore") {
      if (envelopeId !== undefined && !this.checkLeaseExpiry() && this.isLeaseActive()) {
        const duplicate = this.handoffGate.recordEnvelopeId(envelopeId);
        this.sendAck(socket, envelopeId);
        this.emit({ type: "ack", envelopeId, duplicate });
      }
      return;
    }

    if (decision.kind === "agent_session_stopped" || decision.kind === "surface_opened") {
      // ACK first: these are signals, not messages; the host acts on them and Slack must not
      // redeliver them while it does. Slack retries carry the same event_id.
      if (envelopeId !== undefined) {
        const duplicate = this.handoffGate.recordEnvelopeId(envelopeId);
        this.sendAck(socket, envelopeId);
        this.emit({ type: "ack", envelopeId, duplicate });
      }
      if (this.handoffGate.recordEventId(decision.notice.eventId)) return;
      if (!this.emitAgentEvents) return;
      const scope = { connectionId: this.connectionId, leaseSeq: this.lease.leaseSeq };
      if (decision.kind === "agent_session_stopped") {
        this.emit({ type: "agent_session_stopped", ...scope, ...decision.notice });
      } else {
        this.emit({ type: "surface_opened", ...scope, ...decision.notice });
      }
      return;
    }

    if (envelopeId !== undefined) {
      this.handoffGate.markInFlight(envelopeId);
    }

    try {
      if (decision.kind === "revocation") {
        const revocationEvent: SlackRevocationSidecarEvent = {
          type: "revocation",
          connectionId: this.connectionId,
          kind: decision.revocation.kind,
          ...(decision.revocation.eventTime !== undefined
            ? { eventTime: decision.revocation.eventTime }
            : {}),
        };
        await this.handoffRevocation(revocationEvent);
      } else {
        const inbound: SlackInboundEnvelope = {
          connectionId: this.connectionId,
          leaseSeq: this.lease.leaseSeq,
          envelopeId: envelopeId ?? "",
          messageKey: decision.routed.messageKey,
          isDirectMessage: decision.routed.isDirectMessage,
          surface: decision.routed.surface,
          text: decision.routed.text,
          rawText: decision.routed.rawText,
          replyAddress: decision.routed.replyAddress,
          dedup: decision.routed.dedup,
          attachments: decision.routed.attachments,
          rejectedAttachments: decision.routed.rejectedAttachments,
          receivedAt: new Date(this.clock.now()).toISOString(),
        };
        await this.handoffInbound(inbound);
      }
    } catch (error: unknown) {
      // Do NOT send ACK and do NOT cache envelope_id so Slack redelivers on failure/timeout.
      if (this.isLeaseActive()) {
        this.emit({
          type: "error",
          connectionId: this.connectionId,
          code: "inbound_handoff_failed",
          message: redactSlackError(error),
          retryable: true,
        });
      }
      return;
    } finally {
      if (envelopeId !== undefined) {
        this.handoffGate.clearInFlight(envelopeId);
      }
    }

    if (
      envelopeId === undefined ||
      this.checkLeaseExpiry() ||
      !this.isLeaseActive() ||
      this.socket !== socket ||
      socket.readyState !== SLACK_WS_OPEN
    ) {
      return;
    }

    const duplicate = this.handoffGate.recordEnvelopeId(envelopeId);
    this.sendAck(socket, envelopeId);
    this.emit({ type: "ack", envelopeId, duplicate });
  }

  /**
   * Interactive envelopes are ACKed at once (Slack wants an answer within 3 s), deduped by
   * `envelope_id`, and a valid `block_actions` click is emitted as an `interaction` event; the
   * host decides server-side whether the click may act.
   */
  private handleInteractiveEnvelope(
    socket: SlackWebSocketLike,
    envelope: Record<string, unknown>,
    envelopeId: string | undefined,
  ): void {
    if (envelopeId === undefined) return;
    const duplicate = this.handoffGate.recordEnvelopeId(envelopeId);
    this.sendAck(socket, envelopeId);
    this.emit({ type: "ack", envelopeId, duplicate });
    if (duplicate || !this.emitAgentEvents) return;
    const decision = routeSlackInteraction(envelope.payload, this.routingConfig);
    if (decision.kind !== "interaction") return;
    this.emit({
      type: "interaction",
      connectionId: this.connectionId,
      leaseSeq: this.lease.leaseSeq,
      envelopeId,
      ...decision.interaction,
    });
  }

  private async handoffInbound(inbound: SlackInboundEnvelope): Promise<void> {
    const cancelReason = () => this.disconnectedReason ?? "lease_lost";
    if (this.onInbound !== undefined) {
      const handler = this.onInbound;
      await this.handoffGate.runWithTimeout(() => handler(inbound), cancelReason);
      if (!this.checkLeaseExpiry() && this.isLeaseActive()) {
        this.emit({ type: "inbound", envelope: inbound });
      }
      return;
    }
    if (this.onEvent !== undefined) {
      const handler = this.onEvent;
      await this.handoffGate.runWithTimeout(
        () => handler({ type: "inbound", envelope: inbound }),
        cancelReason,
      );
    }
  }

  private async handoffRevocation(event: SlackRevocationSidecarEvent): Promise<void> {
    const cancelReason = () => this.disconnectedReason ?? "lease_lost";
    if (this.onRevocation !== undefined) {
      const handler = this.onRevocation;
      await this.handoffGate.runWithTimeout(() => handler(event), cancelReason);
      if (!this.checkLeaseExpiry() && this.isLeaseActive()) {
        this.emit(event);
      }
      return;
    }
    if (this.onEvent !== undefined) {
      const handler = this.onEvent;
      await this.handoffGate.runWithTimeout(() => handler(event), cancelReason);
    }
  }

  private sendAck(socket: SlackWebSocketLike, envelopeId: string): void {
    if (this.checkLeaseExpiry() || !this.isLeaseActive()) return;
    if (socket.readyState !== SLACK_WS_OPEN) return;
    try {
      socket.send(JSON.stringify({ envelope_id: envelopeId }));
    } catch (error: unknown) {
      this.emit({
        type: "error",
        connectionId: this.connectionId,
        code: "ack_send_failed",
        message: redactSlackError(error),
        retryable: true,
      });
    }
  }

  private handleHello(envelope: Record<string, unknown>): void {
    if (this.checkLeaseExpiry() || !this.isLeaseActive()) return;
    const connectionInfo = asRecord(envelope.connection_info);
    const approx = connectionInfo?.approximate_connection_time;
    if (typeof approx === "number" && Number.isFinite(approx) && approx >= 0) {
      this.approximateConnectionTime = approx;
    }
    this.state = "connected";
    this.reconnectAttempt = 0;
    this.lastError = undefined;
    this.disconnectedReason = undefined;
    this.lastConnectedAt = new Date(this.clock.now()).toISOString();
    this.emitStatus();
  }

  private handleDisconnect(envelope: Record<string, unknown>): void {
    if (this.checkLeaseExpiry() || !this.isLeaseActive()) return;
    const reason = typeof envelope.reason === "string" ? envelope.reason : "unknown";
    const safeReason = redactSlackTokens(reason);

    if (reason === "link_disabled") {
      this.emit({
        type: "disconnect_notice",
        connectionId: this.connectionId,
        reason: safeReason,
        reconnecting: false,
      });
      this.clearReconnectTimer();
      this.state = "error";
      this.lastError = "link_disabled";
      this.disconnectedReason = safeReason;
      this.closeActiveSocket(1000, "link_disabled");
      this.emit({
        type: "error",
        connectionId: this.connectionId,
        code: "link_disabled",
        message: "Slack Socket Mode link was disabled; halting reconnect",
        retryable: false,
      });
      this.emitStatus();
      return;
    }

    this.emit({
      type: "disconnect_notice",
      connectionId: this.connectionId,
      reason: safeReason,
      reconnecting: true,
    });
    this.state = "reconnecting";
    this.disconnectedReason = safeReason;
    this.reconnectAttempt = 0;
    this.closeActiveSocket(1000, safeReason);
    this.emitStatus();
    void this.reconnectNow();
  }

  private handleSocketClose(socket: SlackWebSocketLike, event: SlackWebSocketCloseEvent): void {
    const intentional = this.intentionalCloseSockets.has(socket);
    if (this.socket === socket) {
      this.socket = null;
    }
    if (intentional || this.checkLeaseExpiry() || !this.isLeaseActive() || this.state === "error") {
      return;
    }
    const reason =
      event.reason && event.reason.length > 0 ? redactSlackTokens(event.reason) : `code_${event.code}`;
    this.disconnectedReason = reason;
    this.scheduleReconnect();
  }

  private computeBackoffDelayMs(attemptNumber: number): number {
    const exponent = Math.max(0, attemptNumber - 1);
    const base = Math.min(
      this.reconnectPolicy.maxDelayMs,
      this.reconnectPolicy.initialDelayMs * this.reconnectPolicy.multiplier ** exponent,
    );
    if (this.reconnectPolicy.jitterRatio <= 0) {
      return Math.round(base);
    }
    const factor = this.reconnectPolicy.random() * 2 - 1;
    const jitter = base * this.reconnectPolicy.jitterRatio * factor;
    return Math.max(0, Math.round(base + jitter));
  }

  private scheduleReconnect(minDelayMs?: number): void {
    if (this.checkLeaseExpiry() || !this.isLeaseActive() || this.state === "error") return;
    this.clearReconnectTimer();
    this.reconnectAttempt += 1;
    this.state = "reconnecting";
    this.emitStatus();

    const backoffMs = this.computeBackoffDelayMs(this.reconnectAttempt);
    const delayMs = minDelayMs !== undefined ? Math.max(backoffMs, minDelayMs) : backoffMs;
    this.reconnectTimer = this.clock.setTimeout(() => {
      this.reconnectTimer = null;
      void this.reconnectNow();
    }, delayMs);
  }

  private async reconnectNow(): Promise<void> {
    if (this.checkLeaseExpiry() || !this.isLeaseActive() || this.state === "error") return;
    try {
      await this.start();
    } catch (error: unknown) {
      if (this.checkLeaseExpiry() || !this.isLeaseActive()) return;
      const safeMessage = redactSlackError(error);
      this.lastError = safeMessage;
      const nonRetryable =
        error instanceof SlackApiError && NON_RETRYABLE_OPEN_ERRORS.has(error.slackError);
      this.emit({
        type: "error",
        connectionId: this.connectionId,
        code:
          error instanceof SlackApiError
            ? error.slackError
            : error instanceof SlackHttp429Error
              ? "ratelimited"
              : "reconnect_failed",
        message: safeMessage,
        retryable: !nonRetryable,
      });
      if (nonRetryable) {
        this.state = "error";
        this.emitStatus();
        return;
      }
      let retryAfterMs: number | undefined;
      if (error instanceof SlackHttp429Error) {
        retryAfterMs =
          error.retryAfterMs !== undefined
            ? Math.min(MAX_RETRY_AFTER_MS, Math.max(0, error.retryAfterMs))
            : parseRetryAfterMs(error.retryAfterHeader, this.clock.now());
      }
      this.scheduleReconnect(retryAfterMs);
    }
  }

  private closeActiveSocket(code: number, reason: string): void {
    const active = this.socket;
    if (active === null) return;
    this.socket = null;
    this.intentionalCloseSockets.add(active);
    if (active.readyState === SLACK_WS_CLOSED || active.readyState === SLACK_WS_CLOSING) {
      return;
    }
    try {
      active.close(code, reason);
    } catch {
      // Socket may already be closing or torn down.
    }
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      this.clock.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private emitStatus(): void {
    this.emit({ type: "status", status: this.getStatus() });
  }

  private emit(event: SlackSidecarEvent): void {
    void this.onEvent?.(event);
  }
}
