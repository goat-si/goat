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
  type SlackMessageFormat,
  type SlackOutboundMessage,
  type SlackOutboundResult,
} from "./types.ts";
import {
  callSlackPostMessage,
  countSlackMarkdownBlockChars,
  isSlackMarkdownFallbackError,
  SLACK_MARKDOWN_BLOCK_MAX_CHARS,
} from "./messageApi.ts";
import { callSlackChatPostMessage, type SlackWebApiContext } from "./webApi.ts";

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
  /** `event_id`s of ACK-first events (agent/surface) already emitted: Slack retries reuse them. */
  private readonly seenEventIds = new Set<string>();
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
    return this.recordBounded(this.seenEnvelopeIds, envelopeId);
  }

  /** Records an `event_id`; true when it was already seen. */
  recordEventId(eventId: string): boolean {
    return this.recordBounded(this.seenEventIds, eventId);
  }

  private recordBounded(seen: Set<string>, id: string): boolean {
    if (seen.has(id)) {
      return true;
    }
    seen.add(id);
    while (seen.size > this.maxEnvelopeDedupSize) {
      const oldest = seen.values().next().value;
      if (oldest === undefined) break;
      seen.delete(oldest);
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
  const customize: Record<string, unknown> = {
    ...(request.username !== undefined ? { username: request.username } : {}),
    ...(request.iconUrl !== undefined ? { icon_url: request.iconUrl } : {}),
    ...(request.iconEmoji !== undefined ? { icon_emoji: request.iconEmoji } : {}),
  };

  let markdownFallback: string | undefined;
  if (request.useMarkdownBlock === true && mentionPrefix.length > 0) {
    // A `<@U…>` mention needs mrkdwn: classic chunks carry it.
    markdownFallback = "mention_prefix";
  } else if (request.useMarkdownBlock === true) {
    const markdownText = request.text;
    const markdownChars = markdownText.length + countSlackMarkdownBlockChars(request.blocks);
    if (markdownChars > SLACK_MARKDOWN_BLOCK_MAX_CHARS) {
      markdownFallback = "markdown_too_long";
    } else {
      const apiCtx: SlackWebApiContext = {
        fetchImpl: ctx.fetchImpl,
        apiBaseUrl: ctx.apiBaseUrl,
        botToken: ctx.botToken,
        isShutdown: ctx.isShutdown,
        shutdownReason: ctx.shutdownReason,
        schedule: (task, run) =>
          ctx.rateLimiter.enqueue(
            { method: task.method, channelId: request.replyAddress.channelId },
            ({ signal }) => {
              ctx.assertActiveLease(request.leaseSeq);
              return run(signal);
            },
          ),
      };
      try {
        const posted = await callSlackPostMessage(apiCtx, {
          channel: request.replyAddress.channelId,
          text: markdownText,
          ...(request.replyAddress.threadTs !== undefined
            ? { threadTs: request.replyAddress.threadTs }
            : {}),
          ...(request.replyAddress.replyBroadcast !== undefined
            ? { replyBroadcast: request.replyAddress.replyBroadcast }
            : {}),
          ...(request.blocks !== undefined ? { blocks: request.blocks } : {}),
          useMarkdownBlock: true,
          formatMrkdwn,
          unfurlLinks: request.unfurlLinks ?? false,
          unfurlMedia: request.unfurlMedia ?? false,
          ...(request.username !== undefined ? { username: request.username } : {}),
          ...(request.iconUrl !== undefined ? { iconUrl: request.iconUrl } : {}),
          ...(request.iconEmoji !== undefined ? { iconEmoji: request.iconEmoji } : {}),
          classicFallback: false,
        });
        return delivered(request, [posted.ts], "markdown_block");
      } catch (error: unknown) {
        // A rejected markdown block was not posted: classic chunks below deliver the reply once.
        if (!isSlackMarkdownFallbackError(error)) throw error;
        markdownFallback = error.slackError;
      }
    }
  }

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
      ...customize,
    };
    if (request.replyAddress.threadTs !== undefined) {
      bodyPayload.thread_ts = request.replyAddress.threadTs;
    }
    if (request.replyAddress.replyBroadcast !== undefined) {
      bodyPayload.reply_broadcast = request.replyAddress.replyBroadcast;
    }
    // Caller blocks pass through as before; only a markdown-block fallback drops markdown blocks.
    const lastBlocks =
      markdownFallback === undefined
        ? (request.blocks ?? [])
        : (request.blocks ?? []).filter((block) => block.type !== "markdown");
    if (isLastChunk && lastBlocks.length > 0) {
      bodyPayload.blocks = lastBlocks;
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

  return delivered(request, deliveredTimestamps, "mrkdwn", markdownFallback);
}

function delivered(
  request: SlackOutboundMessage,
  timestamps: ReadonlyArray<string>,
  format: SlackMessageFormat,
  markdownFallback?: string,
): SlackOutboundResult {
  return {
    ok: true,
    deliveryOutcome: "delivered",
    retryable: false,
    channelId: request.replyAddress.channelId,
    ...(request.replyAddress.threadTs !== undefined
      ? { threadTs: request.replyAddress.threadTs }
      : {}),
    timestamps,
    messageTsList: timestamps,
    firstTs: timestamps[0] ?? "",
    chunksSent: timestamps.length,
    format,
    ...(markdownFallback !== undefined ? { markdownFallback } : {}),
  };
}
