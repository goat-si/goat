/**
 * Bounded host-handoff ACK gate, envelope dedup cache, and multi-chunk outbound delivery
 * with partial-failure reporting for the Slack Socket Mode sidecar.
 */
import { SlackRateLimitQueue, SlackSidecarShutdownError } from "./rateLimiter.ts";
import { chunkAndFormatSlackMessage } from "./routing.ts";
import {
  redactSlackError,
  type SlackClock,
  type SlackHttpFetch,
  type SlackOutboundMessage,
  type SlackOutboundResult,
} from "./types.ts";
import { callSlackChatPostMessage } from "./webApi.ts";

const SLACK_USER_ID_PATTERN = /^[UW][A-Z0-9]{2,31}$/;

interface PendingHandoff {
  readonly cancel: () => void;
}

/**
 * Coordinates bounded-timeout host handoffs and bounded `envelope_id` deduplication so
 * Socket Mode ACKs are only sent after host persistence succeeds.
 */
export class SlackAckHandoffGate {
  private readonly clock: SlackClock;
  private readonly ackTimeoutMs: number;
  private readonly maxEnvelopeDedupSize: number;
  private readonly seenEnvelopeIds = new Set<string>();
  private readonly inFlightEnvelopeIds = new Set<string>();
  private readonly pendingHandoffs = new Set<PendingHandoff>();

  constructor(clock: SlackClock, ackTimeoutMs: number, maxEnvelopeDedupSize: number) {
    this.clock = clock;
    this.ackTimeoutMs = ackTimeoutMs;
    this.maxEnvelopeDedupSize = maxEnvelopeDedupSize;
  }

  hasSeen(envelopeId: string): boolean {
    return this.seenEnvelopeIds.has(envelopeId);
  }

  isInFlight(envelopeId: string): boolean {
    return this.inFlightEnvelopeIds.has(envelopeId);
  }

  markInFlight(envelopeId: string): void {
    this.inFlightEnvelopeIds.add(envelopeId);
  }

  clearInFlight(envelopeId: string): void {
    this.inFlightEnvelopeIds.delete(envelopeId);
  }

  recordEnvelopeId(envelopeId: string): boolean {
    if (this.seenEnvelopeIds.has(envelopeId)) {
      return true;
    }
    this.seenEnvelopeIds.add(envelopeId);
    while (this.seenEnvelopeIds.size > this.maxEnvelopeDedupSize) {
      const oldest = this.seenEnvelopeIds.values().next().value;
      if (oldest === undefined) break;
      this.seenEnvelopeIds.delete(oldest);
    }
    return false;
  }

  runWithTimeout(
    work: () => void | Promise<void>,
    getCancelReason: () => string,
  ): Promise<void> {
    return new Promise<void>((resolve, reject) => {
      let settled = false;
      const entry: PendingHandoff = {
        cancel: () => {
          if (settled) return;
          settled = true;
          this.clock.clearTimeout(timer);
          this.pendingHandoffs.delete(entry);
          reject(new SlackSidecarShutdownError(getCancelReason()));
        },
      };

      const timer = this.clock.setTimeout(() => {
        if (settled) return;
        settled = true;
        this.pendingHandoffs.delete(entry);
        reject(new Error(`Slack inbound handoff timed out after ${this.ackTimeoutMs}ms`));
      }, this.ackTimeoutMs);

      this.pendingHandoffs.add(entry);

      const finish = (fn: () => void) => {
        if (settled) return;
        settled = true;
        this.clock.clearTimeout(timer);
        this.pendingHandoffs.delete(entry);
        fn();
      };

      let result: void | Promise<void>;
      try {
        result = work();
      } catch (error: unknown) {
        finish(() => reject(error));
        return;
      }

      Promise.resolve(result).then(
        () => finish(() => resolve()),
        (error: unknown) => finish(() => reject(error)),
      );
    });
  }

  cancelAll(): void {
    const entries = [...this.pendingHandoffs];
    this.pendingHandoffs.clear();
    for (const entry of entries) {
      entry.cancel();
    }
  }
}

export interface SlackOutboundDeliveryContext {
  readonly request: SlackOutboundMessage;
  readonly maxChunkChars: number;
  readonly maxReplyChunks: number;
  readonly rateLimiter: SlackRateLimitQueue;
  readonly fetchImpl: SlackHttpFetch;
  readonly apiBaseUrl: string;
  readonly botToken: string;
  readonly assertActiveLease: (leaseSeq: number) => void;
  readonly isShutdown: () => boolean;
  readonly shutdownReason: () => string | undefined;
}

/**
 * Chunks raw text before mrkdwn escaping (default enabled, capped at `maxReplyChunks`),
 * posts sequentially through the rate limiter with unfurls disabled by default, and returns
 * a non-retryable `partial_unknown` result if chunk `k > 0` fails after earlier chunks landed.
 */
export async function deliverSlackOutboundMessage(
  ctx: SlackOutboundDeliveryContext,
): Promise<SlackOutboundResult> {
  const { request } = ctx;
  ctx.assertActiveLease(request.leaseSeq);

  const mentionPrefix =
    request.mentionUserId !== undefined && SLACK_USER_ID_PATTERN.test(request.mentionUserId)
      ? `<@${request.mentionUserId}> `
      : "";
  const formatMrkdwn = request.formatMrkdwn ?? true;
  const chunks = chunkAndFormatSlackMessage(request.text, {
    maxChars: ctx.maxChunkChars,
    formatMrkdwn,
    maxChunks: ctx.maxReplyChunks,
    firstChunkPrefix: mentionPrefix,
  });
  const deliveredTimestamps: string[] = [];

  for (let index = 0; index < chunks.length; index += 1) {
    const chunkText = chunks[index];
    if (chunkText === undefined) continue;

    const isLastChunk = index === chunks.length - 1;
    const bodyPayload: Record<string, unknown> = {
      channel: request.replyAddress.channelId,
      text: chunkText,
      unfurl_links: request.unfurlLinks ?? false,
      unfurl_media: request.unfurlMedia ?? false,
    };
    if (request.replyAddress.threadTs !== undefined) {
      bodyPayload.thread_ts = request.replyAddress.threadTs;
    }
    if (request.replyAddress.replyBroadcast !== undefined) {
      bodyPayload.reply_broadcast = request.replyAddress.replyBroadcast;
    }
    if (isLastChunk && request.blocks !== undefined && request.blocks.length > 0) {
      bodyPayload.blocks = request.blocks;
    }

    try {
      ctx.assertActiveLease(request.leaseSeq);
      const ts = await ctx.rateLimiter.enqueue(
        {
          method: "chat.postMessage",
          channelId: request.replyAddress.channelId,
        },
        async ({ signal }) => {
          ctx.assertActiveLease(request.leaseSeq);
          return callSlackChatPostMessage(
            ctx.fetchImpl,
            ctx.apiBaseUrl,
            ctx.botToken,
            bodyPayload,
            signal,
            ctx.isShutdown,
            ctx.shutdownReason,
          );
        },
      );
      deliveredTimestamps.push(ts);
    } catch (error: unknown) {
      if (deliveredTimestamps.length === 0) {
        throw error;
      }
      return {
        ok: false,
        deliveryOutcome: "partial_unknown",
        retryable: false,
        channelId: request.replyAddress.channelId,
        ...(request.replyAddress.threadTs !== undefined
          ? { threadTs: request.replyAddress.threadTs }
          : {}),
        timestamps: deliveredTimestamps,
        messageTsList: deliveredTimestamps,
        firstTs: deliveredTimestamps[0] ?? "",
        chunksSent: deliveredTimestamps.length,
        failedChunkIndex: index,
        error: redactSlackError(error),
      };
    }
  }

  return {
    ok: true,
    deliveryOutcome: "delivered",
    retryable: false,
    channelId: request.replyAddress.channelId,
    ...(request.replyAddress.threadTs !== undefined
      ? { threadTs: request.replyAddress.threadTs }
      : {}),
    timestamps: deliveredTimestamps,
    messageTsList: deliveredTimestamps,
    firstTs: deliveredTimestamps[0] ?? "",
    chunksSent: deliveredTimestamps.length,
  };
}
