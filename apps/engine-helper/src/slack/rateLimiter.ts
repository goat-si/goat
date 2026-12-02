/**
 * Slack Web API Tier-based rate limiter and HTTP 429 Retry-After queue.
 *
 * Uses per-method token buckets paired with a per-channel 1 req/sec bucket for
 * `chat.postMessage` / `chat.update`. On HTTP 429, pauses the affected bucket
 * (and global backoff when signaled), re-queues at the front of the FIFO lane
 * up to `maxRetries`, and supports deterministic clock/sleep injection for tests.
 */
import { defaultSlackClock, redactSlackTokens, type SlackClock } from "./types.ts";

export type SlackRateLimitTier = "tier1" | "tier2" | "tier3" | "tier4";

export interface SlackMethodRatePolicy {
  readonly method: string;
  readonly tier: SlackRateLimitTier;
  readonly requestsPerMinute: number;
  readonly burst: number;
  readonly perChannelMinIntervalMs?: number;
}

const TIER_RATES: Readonly<Record<SlackRateLimitTier, { readonly rpm: number; readonly burst: number }>> = {
  tier1: { rpm: 1, burst: 1 },
  tier2: { rpm: 20, burst: 20 },
  tier3: { rpm: 50, burst: 50 },
  tier4: { rpm: 100, burst: 100 },
};

const METHOD_POLICY_TABLE: Readonly<
  Record<string, { readonly tier: SlackRateLimitTier; readonly perChannelMinIntervalMs?: number }>
> = {
  "chat.postMessage": { tier: "tier3", perChannelMinIntervalMs: 1_000 },
  "chat.update": { tier: "tier3", perChannelMinIntervalMs: 1_000 },
  "chat.delete": { tier: "tier3", perChannelMinIntervalMs: 1_000 },
  "apps.connections.open": { tier: "tier1" },
  "auth.test": { tier: "tier2" },
  "conversations.info": { tier: "tier3" },
  "conversations.list": { tier: "tier2" },
  "conversations.history": { tier: "tier3" },
  "conversations.replies": { tier: "tier3" },
  "users.info": { tier: "tier4" },
  "users.list": { tier: "tier2" },
  "files.info": { tier: "tier4" },
};

export function resolveSlackMethodPolicy(method: string): SlackMethodRatePolicy {
  const entry = METHOD_POLICY_TABLE[method] ?? { tier: "tier2" as const };
  const tierRate = TIER_RATES[entry.tier];
  return {
    method,
    tier: entry.tier,
    requestsPerMinute: tierRate.rpm,
    burst: tierRate.burst,
    ...(entry.perChannelMinIntervalMs !== undefined
      ? { perChannelMinIntervalMs: entry.perChannelMinIntervalMs }
      : {}),
  };
}

export const DEFAULT_RETRY_AFTER_MS = 1_000;
export const MAX_RETRY_AFTER_MS = 300_000;
export const DEFAULT_MAX_429_RETRIES = 3;

/**
 * Parses an HTTP `Retry-After` header value (delta-seconds or HTTP-date) into milliseconds.
 */
export function parseRetryAfterMs(
  headerValue: string | null | undefined,
  nowMs: number,
  defaultMs = DEFAULT_RETRY_AFTER_MS,
): number {
  if (typeof headerValue !== "string") return defaultMs;
  const trimmed = headerValue.trim();
  if (trimmed.length === 0) return defaultMs;

  if (/^\d+(?:\.\d+)?$/.test(trimmed)) {
    const seconds = Number(trimmed);
    if (Number.isFinite(seconds) && seconds >= 0) {
      return Math.min(MAX_RETRY_AFTER_MS, Math.ceil(seconds * 1_000));
    }
  }

  const parsedDate = Date.parse(trimmed);
  if (Number.isFinite(parsedDate)) {
    const delta = Math.max(0, parsedDate - nowMs);
    return Math.min(MAX_RETRY_AFTER_MS, delta);
  }

  return defaultMs;
}

export class SlackSidecarShutdownError extends Error {
  readonly code = "SLACK_SIDECAR_SHUTDOWN";
  readonly reason: string;
  readonly inFlight: boolean;

  constructor(reason: string, inFlight = false) {
    const safeReason = redactSlackTokens(reason);
    super(`Slack sidecar shut down: ${safeReason}`);
    this.name = "SlackSidecarShutdownError";
    this.reason = safeReason;
    this.inFlight = inFlight;
  }
}

export class SlackHttp429Error extends Error {
  readonly code = "SLACK_HTTP_429";
  readonly retryAfterHeader: string | null;
  readonly retryAfterMs?: number;
  readonly isGlobal: boolean;

  constructor(options: {
    readonly message?: string;
    readonly retryAfterHeader?: string | null;
    readonly retryAfterMs?: number;
    readonly isGlobal?: boolean;
  } = {}) {
    super(redactSlackTokens(options.message ?? "Slack Web API rate limited (HTTP 429)"));
    this.name = "SlackHttp429Error";
    this.retryAfterHeader = options.retryAfterHeader ?? null;
    if (options.retryAfterMs !== undefined) {
      this.retryAfterMs = options.retryAfterMs;
    }
    this.isGlobal = options.isGlobal ?? false;
  }
}

export class SlackRateLimitExceededError extends Error {
  readonly code = "SLACK_RATE_LIMIT_EXCEEDED";
  readonly method: string;
  readonly attempts: number;
  readonly retryAfterMs: number;

  constructor(method: string, attempts: number, retryAfterMs: number) {
    super(
      `Slack API rate limit retries exhausted for ${method} after ${attempts} attempts (last Retry-After ${retryAfterMs}ms)`,
    );
    this.name = "SlackRateLimitExceededError";
    this.method = method;
    this.attempts = attempts;
    this.retryAfterMs = retryAfterMs;
  }
}

export interface SlackRateLimitTaskOptions {
  readonly method: string;
  readonly channelId?: string;
  readonly maxRetries?: number;
}

export interface SlackRateLimitTaskContext {
  readonly attempt: number;
  readonly signal: AbortSignal;
}

export type SlackSleepFn = (ms: number, signal?: AbortSignal) => Promise<void>;

export interface SlackRateLimitQueueOptions {
  readonly clock?: SlackClock;
  readonly sleep?: SlackSleepFn;
  readonly maxRetries?: number;
  readonly defaultRetryAfterMs?: number;
  /**
   * Maximum duration (ms) the queue will sleep inline for a rate-limit window or HTTP 429
   * `Retry-After` before failing fast with {@link SlackHttp429Error} so an external durable
   * outbox can schedule the retry without racing an RPC timeout.
   */
  readonly maxInlineWaitMs?: number;
}

interface TokenBucketState {
  tokens: number;
  readonly capacity: number;
  readonly refillPerMs: number;
  lastRefillMs: number;
  blockedUntilMs: number;
}

interface QueuedTask<T> {
  readonly method: string;
  readonly channelId?: string;
  readonly maxRetries: number;
  readonly run: (context: SlackRateLimitTaskContext) => Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (error: unknown) => void;
  attempt: number;
  inFlight: boolean;
}

interface QueueLane {
  readonly items: Array<QueuedTask<unknown>>;
  draining: boolean;
}

export interface SlackRateLimitQueueStats {
  readonly pendingCount: number;
  readonly activeLanes: number;
  readonly totalRetries: number;
  readonly globalBlockedUntilMs: number;
  readonly shutdown: boolean;
}

export class SlackRateLimitQueue {
  private readonly clock: SlackClock;
  private readonly customSleep?: SlackSleepFn;
  private readonly defaultMaxRetries: number;
  private readonly defaultRetryAfterMs: number;
  private readonly maxInlineWaitMs?: number;
  private readonly methodBuckets = new Map<string, TokenBucketState>();
  private readonly channelBuckets = new Map<string, TokenBucketState>();
  private readonly lanes = new Map<string, QueueLane>();
  private readonly activeControllers = new Set<AbortController>();
  private globalBlockedUntilMs = 0;
  private totalRetries = 0;
  private shutdownReason: string | null = null;

  constructor(options: SlackRateLimitQueueOptions = {}) {
    this.clock = options.clock ?? defaultSlackClock;
    if (options.sleep !== undefined) {
      this.customSleep = options.sleep;
    }
    this.defaultMaxRetries = options.maxRetries ?? DEFAULT_MAX_429_RETRIES;
    this.defaultRetryAfterMs = options.defaultRetryAfterMs ?? DEFAULT_RETRY_AFTER_MS;
    if (options.maxInlineWaitMs !== undefined) {
      this.maxInlineWaitMs = Math.max(0, options.maxInlineWaitMs);
    }
  }

  /** Pauses all lanes globally for `durationMs` (e.g., workspace-wide 429 backoff). */
  pauseGlobal(durationMs: number): void {
    const until = this.clock.now() + Math.max(0, durationMs);
    if (until > this.globalBlockedUntilMs) {
      this.globalBlockedUntilMs = until;
    }
  }

  getStats(): SlackRateLimitQueueStats {
    let pendingCount = 0;
    let activeLanes = 0;
    for (const lane of this.lanes.values()) {
      pendingCount += lane.items.length;
      if (lane.draining) activeLanes += 1;
    }
    return {
      pendingCount,
      activeLanes,
      totalRetries: this.totalRetries,
      globalBlockedUntilMs: this.globalBlockedUntilMs,
      shutdown: this.shutdownReason !== null,
    };
  }

  /**
   * Enqueues a Slack Web API call under the method's tier bucket and optional per-channel
   * bucket, preserving FIFO order within the lane and retrying HTTP 429 responses.
   */
  enqueue<T>(
    options: SlackRateLimitTaskOptions,
    run: (context: SlackRateLimitTaskContext) => Promise<T>,
  ): Promise<T> {
    if (this.shutdownReason !== null) {
      return Promise.reject(new SlackSidecarShutdownError(this.shutdownReason));
    }

    const policy = resolveSlackMethodPolicy(options.method);
    const laneKey =
      policy.perChannelMinIntervalMs !== undefined && options.channelId
        ? `channel:${options.channelId}`
        : `method:${options.method}`;

    return new Promise<T>((resolve, reject) => {
      let lane = this.lanes.get(laneKey);
      if (lane === undefined) {
        lane = { items: [], draining: false };
        this.lanes.set(laneKey, lane);
      }

      const task: QueuedTask<T> = {
        method: options.method,
        ...(options.channelId !== undefined ? { channelId: options.channelId } : {}),
        maxRetries: options.maxRetries ?? this.defaultMaxRetries,
        run,
        resolve,
        reject,
        attempt: 0,
        inFlight: false,
      };

      lane.items.push(task as QueuedTask<unknown>);
      if (!lane.draining) {
        lane.draining = true;
        void this.drainLane(laneKey, lane);
      }
    });
  }

  /**
   * Immediately rejects all queued and sleeping requests with {@link SlackSidecarShutdownError}
   * and aborts any active task signals. Idempotent.
   */
  abortAll(reason = "shutdown"): void {
    if (this.shutdownReason === null) {
      this.shutdownReason = reason;
    }
    const err = new SlackSidecarShutdownError(this.shutdownReason);

    for (const controller of this.activeControllers) {
      controller.abort(err);
    }
    this.activeControllers.clear();

    for (const lane of this.lanes.values()) {
      const pending = lane.items.splice(0, lane.items.length);
      for (const item of pending) {
        item.reject(
          item.inFlight ? new SlackSidecarShutdownError(this.shutdownReason, true) : err,
        );
      }
    }
    this.lanes.clear();
  }

  private getMethodBucket(policy: SlackMethodRatePolicy): TokenBucketState {
    let bucket = this.methodBuckets.get(policy.method);
    if (bucket === undefined) {
      bucket = {
        tokens: policy.burst,
        capacity: policy.burst,
        refillPerMs: policy.requestsPerMinute / 60_000,
        lastRefillMs: this.clock.now(),
        blockedUntilMs: 0,
      };
      this.methodBuckets.set(policy.method, bucket);
    }
    return bucket;
  }

  private getChannelBucket(channelId: string, minIntervalMs: number): TokenBucketState {
    let bucket = this.channelBuckets.get(channelId);
    if (bucket === undefined) {
      bucket = {
        tokens: 1,
        capacity: 1,
        refillPerMs: 1 / minIntervalMs,
        lastRefillMs: this.clock.now(),
        blockedUntilMs: 0,
      };
      this.channelBuckets.set(channelId, bucket);
    }
    return bucket;
  }

  private refillBucket(bucket: TokenBucketState, nowMs: number): void {
    if (nowMs <= bucket.lastRefillMs) return;
    const elapsed = nowMs - bucket.lastRefillMs;
    bucket.tokens = Math.min(bucket.capacity, bucket.tokens + elapsed * bucket.refillPerMs);
    bucket.lastRefillMs = nowMs;
  }

  private computeWaitMs(
    methodBucket: TokenBucketState,
    channelBucket: TokenBucketState | undefined,
    nowMs: number,
  ): number {
    this.refillBucket(methodBucket, nowMs);
    let waitMs = Math.max(0, this.globalBlockedUntilMs - nowMs, methodBucket.blockedUntilMs - nowMs);
    if (methodBucket.tokens < 1) {
      const tokenWait = Math.ceil((1 - methodBucket.tokens) / methodBucket.refillPerMs);
      waitMs = Math.max(waitMs, tokenWait);
    }
    if (channelBucket !== undefined) {
      this.refillBucket(channelBucket, nowMs);
      waitMs = Math.max(waitMs, channelBucket.blockedUntilMs - nowMs);
      if (channelBucket.tokens < 1) {
        const channelWait = Math.ceil((1 - channelBucket.tokens) / channelBucket.refillPerMs);
        waitMs = Math.max(waitMs, channelWait);
      }
    }
    return waitMs;
  }

  private async waitForSlot(
    policy: SlackMethodRatePolicy,
    channelId: string | undefined,
    signal: AbortSignal,
  ): Promise<void> {
    const methodBucket = this.getMethodBucket(policy);
    const channelBucket =
      policy.perChannelMinIntervalMs !== undefined && channelId !== undefined
        ? this.getChannelBucket(channelId, policy.perChannelMinIntervalMs)
        : undefined;

    for (;;) {
      if (this.shutdownReason !== null) {
        throw new SlackSidecarShutdownError(this.shutdownReason);
      }
      const nowMs = this.clock.now();
      const waitMs = this.computeWaitMs(methodBucket, channelBucket, nowMs);
      if (waitMs <= 0) {
        methodBucket.tokens = Math.max(0, methodBucket.tokens - 1);
        if (channelBucket !== undefined) {
          channelBucket.tokens = Math.max(0, channelBucket.tokens - 1);
        }
        return;
      }
      if (this.maxInlineWaitMs !== undefined && waitMs > this.maxInlineWaitMs) {
        throw new SlackHttp429Error({
          message: `Slack rate limit window (${waitMs}ms) exceeds inline wait limit`,
          retryAfterMs: waitMs,
        });
      }
      await this.sleepWithAbort(waitMs, signal);
    }
  }

  private sleepWithAbort(ms: number, signal: AbortSignal): Promise<void> {
    if (signal.aborted) {
      return Promise.reject(
        new SlackSidecarShutdownError(this.shutdownReason ?? "aborted"),
      );
    }

    if (this.customSleep !== undefined) {
      const custom = this.customSleep;
      return new Promise<void>((resolve, reject) => {
        const onAbort = () => {
          reject(new SlackSidecarShutdownError(this.shutdownReason ?? "aborted"));
        };
        signal.addEventListener("abort", onAbort, { once: true });
        void custom(ms, signal).then(
          () => {
            signal.removeEventListener("abort", onAbort);
            if (this.shutdownReason !== null) {
              reject(new SlackSidecarShutdownError(this.shutdownReason));
            } else {
              resolve();
            }
          },
          (err: unknown) => {
            signal.removeEventListener("abort", onAbort);
            reject(err);
          },
        );
      });
    }

    return new Promise<void>((resolve, reject) => {
      const onAbort = () => {
        this.clock.clearTimeout(timer);
        reject(new SlackSidecarShutdownError(this.shutdownReason ?? "aborted"));
      };
      const timer = this.clock.setTimeout(() => {
        signal.removeEventListener("abort", onAbort);
        resolve();
      }, ms);
      signal.addEventListener("abort", onAbort, { once: true });
    });
  }

  private async drainLane(laneKey: string, lane: QueueLane): Promise<void> {
    try {
      while (lane.items.length > 0 && this.shutdownReason === null) {
        const item = lane.items[0];
        if (item === undefined) break;

        const policy = resolveSlackMethodPolicy(item.method);
        const controller = new AbortController();
        this.activeControllers.add(controller);

        try {
          item.inFlight = false;
          await this.waitForSlot(policy, item.channelId, controller.signal);
          item.attempt += 1;
          item.inFlight = true;
          const result = await item.run({ attempt: item.attempt, signal: controller.signal });
          item.inFlight = false;
          // Remove from head only once completed (or permanently failed) so retries preserve FIFO.
          if (lane.items[0] === item) {
            lane.items.shift();
          }
          item.resolve(result);
        } catch (error: unknown) {
          const wasInFlight =
            item.inFlight || (error instanceof SlackSidecarShutdownError && error.inFlight);
          item.inFlight = false;
          if (this.shutdownReason !== null) {
            if (lane.items[0] === item) {
              lane.items.shift();
            }
            const shutdownErr =
              error instanceof SlackSidecarShutdownError && error.inFlight === wasInFlight
                ? error
                : new SlackSidecarShutdownError(this.shutdownReason, wasInFlight);
            item.reject(shutdownErr);
            break;
          }

          if (error instanceof SlackHttp429Error) {
            const nowMs = this.clock.now();
            const retryAfterMs =
              error.retryAfterMs !== undefined
                ? Math.min(MAX_RETRY_AFTER_MS, Math.max(0, error.retryAfterMs))
                : parseRetryAfterMs(error.retryAfterHeader, nowMs, this.defaultRetryAfterMs);

            const blockedUntil = nowMs + retryAfterMs;
            const methodBucket = this.getMethodBucket(policy);
            methodBucket.blockedUntilMs = Math.max(methodBucket.blockedUntilMs, blockedUntil);

            if (policy.perChannelMinIntervalMs !== undefined && item.channelId !== undefined) {
              const channelBucket = this.getChannelBucket(
                item.channelId,
                policy.perChannelMinIntervalMs,
              );
              channelBucket.blockedUntilMs = Math.max(channelBucket.blockedUntilMs, blockedUntil);
            }

            if (error.isGlobal) {
              this.globalBlockedUntilMs = Math.max(this.globalBlockedUntilMs, blockedUntil);
            }

            if (
              item.attempt <= item.maxRetries &&
              (this.maxInlineWaitMs === undefined || retryAfterMs <= this.maxInlineWaitMs)
            ) {
              this.totalRetries += 1;
              // Leave item at head of lane to preserve FIFO order across retries.
              continue;
            }

            if (lane.items[0] === item) {
              lane.items.shift();
            }
            if (item.maxRetries === 0 || (this.maxInlineWaitMs !== undefined && retryAfterMs > this.maxInlineWaitMs)) {
              item.reject(
                new SlackHttp429Error({
                  message: error.message,
                  retryAfterHeader: error.retryAfterHeader,
                  retryAfterMs,
                  isGlobal: error.isGlobal,
                }),
              );
            } else {
              item.reject(new SlackRateLimitExceededError(item.method, item.attempt, retryAfterMs));
            }
            continue;
          }

          if (lane.items[0] === item) {
            lane.items.shift();
          }
          item.reject(error);
        } finally {
          this.activeControllers.delete(controller);
        }
      }
    } finally {
      lane.draining = false;
      if (lane.items.length === 0) {
        this.lanes.delete(laneKey);
      }
    }
  }
}
