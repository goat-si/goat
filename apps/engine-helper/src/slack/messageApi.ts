/**
 * Message surfaces of the Slack Web API: `chat.postMessage` with a Block Kit `markdown` block and
 * a classic mrkdwn fallback, `chat.update`, idempotent `reactions.add` / `reactions.remove`, and a
 * page-capped `conversations.list` for the channel picker.
 */
import { formatSlackMrkdwn } from "./routing.ts";
import type { SlackStreamHandle } from "./agentApi.ts";
import type { SlackMessageFormat } from "./types.ts";
import {
  asRecord,
  callSlackWebApi,
  isSlackApiErrorWith,
  optionalTs,
  requireSlackId,
  requireText,
  requireTs,
  SLACK_GENERIC_ID_PATTERN,
  SlackApiError,
  slackCustomizeFields,
  SlackRequestValidationError,
  type SlackCustomizeOptions,
  type SlackWebApiContext,
} from "./webApi.ts";

const SLACK_EMOJI_NAME_PATTERN = /^[a-z0-9_+'-]{1,100}$/;
/** Slack's cumulative budget for Block Kit `markdown` blocks in one message. */
export const SLACK_MARKDOWN_BLOCK_MAX_CHARS = 12_000;
/** Plain `text` fallback sent next to a markdown block (notifications, screen readers). */
const MARKDOWN_FALLBACK_TEXT_CHARS = 3_000;
export const SLACK_LIST_CHANNELS_PAGE_LIMIT = 200;
export const SLACK_LIST_CHANNELS_MAX_PAGES = 5;

/** Slack answers to a `markdown` block post after which classic mrkdwn text is posted instead. */
export const SLACK_MARKDOWN_FALLBACK_ERRORS: ReadonlySet<string> = new Set([
  "invalid_blocks",
  "invalid_blocks_format",
  "not_allowed",
  "msg_too_long",
]);

/** True when a markdown-block post was rejected in a way classic mrkdwn text can still deliver. */
export function isSlackMarkdownFallbackError(error: unknown): error is SlackApiError {
  return isSlackApiErrorWith(error, SLACK_MARKDOWN_FALLBACK_ERRORS);
}

// ---------------------------------------------------------------------------------------------
// chat.postMessage (markdown block with mrkdwn fallback), chat.update, reactions
// ---------------------------------------------------------------------------------------------

type SlackBlock = Readonly<Record<string, unknown>>;

/** Characters of all `markdown` blocks in `blocks` (Slack caps their sum at 12,000). */
export function countSlackMarkdownBlockChars(blocks: ReadonlyArray<SlackBlock> | undefined): number {
  if (blocks === undefined) return 0;
  let total = 0;
  for (const block of blocks) {
    if (block.type === "markdown" && typeof block.text === "string") total += block.text.length;
  }
  return total;
}

export interface SlackPostMessageParams extends SlackCustomizeOptions {
  readonly channel: string;
  /** Raw Markdown from the agent. */
  readonly text: string;
  readonly threadTs?: string;
  readonly blocks?: ReadonlyArray<SlackBlock>;
  readonly useMarkdownBlock?: boolean;
  /** Format `text` to Slack mrkdwn for classic posts (default true). */
  readonly formatMrkdwn?: boolean;
  readonly unfurlLinks?: boolean;
  readonly unfurlMedia?: boolean;
  readonly replyBroadcast?: boolean;
  /**
   * Post classic mrkdwn after a rejected or oversized markdown block (default true). `false`
   * rethrows so a caller that chunks long text can fall back itself.
   */
  readonly classicFallback?: boolean;
}

export interface SlackPostMessageResult {
  readonly channel: string;
  readonly ts: string;
  readonly format: SlackMessageFormat;
  readonly markdownFallback?: string;
}

function truncateFallbackText(text: string): string {
  if (text.length <= MARKDOWN_FALLBACK_TEXT_CHARS) return text;
  return `${text.slice(0, MARKDOWN_FALLBACK_TEXT_CHARS - 1)}…`;
}

/**
 * `chat.postMessage` for one message. With `useMarkdownBlock`, sends the raw Markdown as a
 * Block Kit `markdown` block (always with a plain mrkdwn `text` fallback); when the markdown
 * exceeds 12,000 characters or Slack rejects it (`invalid_blocks`, `invalid_blocks_format`,
 * `not_allowed`, `msg_too_long`), posts classic mrkdwn text instead and reports why.
 */
export async function callSlackPostMessage(
  ctx: SlackWebApiContext,
  params: SlackPostMessageParams,
): Promise<SlackPostMessageResult> {
  const channel = requireSlackId("channel", params.channel);
  const text = requireText("text", params.text);
  const threadTs = optionalTs("threadTs", params.threadTs);
  if (params.blocks !== undefined && !Array.isArray(params.blocks)) {
    throw new SlackRequestValidationError("blocks must be an array");
  }
  const formatted = params.formatMrkdwn === false ? text : formatSlackMrkdwn(text);
  const common = {
    channel,
    thread_ts: threadTs,
    reply_broadcast: params.replyBroadcast,
    unfurl_links: params.unfurlLinks ?? false,
    unfurl_media: params.unfurlMedia ?? false,
    ...slackCustomizeFields(params),
  };
  const extraBlocks = params.blocks ?? [];

  let markdownFallback: string | undefined;
  if (params.useMarkdownBlock === true) {
    const markdownChars = text.length + countSlackMarkdownBlockChars(extraBlocks);
    if (markdownChars <= SLACK_MARKDOWN_BLOCK_MAX_CHARS) {
      try {
        const record = await callSlackWebApi(
          ctx,
          "chat.postMessage",
          {
            ...common,
            text: truncateFallbackText(formatted),
            blocks: [{ type: "markdown", text }, ...extraBlocks],
          },
          { channelId: channel },
        );
        return {
          channel,
          ts: typeof record.ts === "string" ? record.ts : "",
          format: "markdown_block",
        };
      } catch (error: unknown) {
        if (!isSlackMarkdownFallbackError(error) || params.classicFallback === false) throw error;
        markdownFallback = error.slackError;
      }
    } else {
      if (params.classicFallback === false) {
        throw new SlackApiError(
          "chat.postMessage",
          "markdown_too_long",
          `markdown blocks hold ${markdownChars} characters (max ${SLACK_MARKDOWN_BLOCK_MAX_CHARS})`,
        );
      }
      markdownFallback = "markdown_too_long";
    }
  }

  // Caller blocks pass through as given; only a markdown-block fallback drops markdown blocks.
  const classicBlocks =
    markdownFallback === undefined
      ? extraBlocks
      : extraBlocks.filter((block) => block.type !== "markdown");
  const record = await callSlackWebApi(
    ctx,
    "chat.postMessage",
    {
      ...common,
      text: formatted,
      ...(classicBlocks.length > 0 ? { blocks: classicBlocks } : {}),
    },
    { channelId: channel },
  );
  return {
    channel,
    ts: typeof record.ts === "string" ? record.ts : "",
    format: "mrkdwn",
    ...(markdownFallback !== undefined ? { markdownFallback } : {}),
  };
}

export interface SlackUpdateMessageParams {
  readonly channel: string;
  readonly ts: string;
  readonly text: string;
  readonly blocks?: ReadonlyArray<SlackBlock>;
}

/** `chat.update`: replaces a message (e.g. approval buttons with the settled outcome). */
export async function callSlackUpdateMessage(
  ctx: SlackWebApiContext,
  params: SlackUpdateMessageParams,
): Promise<SlackStreamHandle> {
  const channel = requireSlackId("channel", params.channel);
  const ts = requireTs("ts", params.ts);
  const text = requireText("text", params.text);
  if (params.blocks !== undefined && !Array.isArray(params.blocks)) {
    throw new SlackRequestValidationError("blocks must be an array");
  }
  const record = await callSlackWebApi(
    ctx,
    "chat.update",
    { channel, ts, text, blocks: params.blocks },
    { channelId: channel },
  );
  return { channel, ts: typeof record.ts === "string" ? record.ts : ts };
}

export interface SlackReactionParams {
  readonly channel: string;
  readonly timestamp: string;
  /** Emoji name without colons, e.g. `eyes`. */
  readonly name: string;
}

function reactionBody(params: SlackReactionParams): Record<string, unknown> {
  const name = typeof params.name === "string" ? params.name.replace(/^:|:$/g, "") : "";
  if (!SLACK_EMOJI_NAME_PATTERN.test(name)) {
    throw new SlackRequestValidationError("name must be an emoji name");
  }
  return {
    channel: requireSlackId("channel", params.channel),
    timestamp: requireTs("timestamp", params.timestamp),
    name,
  };
}

/** `reactions.add`; an existing reaction counts as done (`changed: false`). */
export async function callSlackAddReaction(
  ctx: SlackWebApiContext,
  params: SlackReactionParams,
): Promise<{ readonly changed: boolean }> {
  const body = reactionBody(params);
  try {
    await callSlackWebApi(ctx, "reactions.add", body);
    return { changed: true };
  } catch (error: unknown) {
    if (error instanceof SlackApiError && error.slackError === "already_reacted") {
      return { changed: false };
    }
    throw error;
  }
}

/** `reactions.remove`; a missing reaction counts as done (`changed: false`). */
export async function callSlackRemoveReaction(
  ctx: SlackWebApiContext,
  params: SlackReactionParams,
): Promise<{ readonly changed: boolean }> {
  const body = reactionBody(params);
  try {
    await callSlackWebApi(ctx, "reactions.remove", body);
    return { changed: true };
  } catch (error: unknown) {
    if (error instanceof SlackApiError && error.slackError === "no_reaction") {
      return { changed: false };
    }
    throw error;
  }
}

// ---------------------------------------------------------------------------------------------
// conversations.list
// ---------------------------------------------------------------------------------------------

export interface SlackChannelSummary {
  readonly id: string;
  readonly name: string;
  readonly isPrivate: boolean;
  readonly isMember: boolean;
}

export interface SlackListChannelsResult {
  readonly channels: ReadonlyArray<SlackChannelSummary>;
  /** More channels exist past the page cap. */
  readonly truncated: boolean;
}

/**
 * `conversations.list` for public and private channels (archived excluded), 200 per page, at
 * most 5 pages (1,000 channels) so a huge workspace or a looping cursor cannot run away.
 */
export async function callSlackListChannels(
  ctx: SlackWebApiContext,
  options: { readonly maxPages?: number } = {},
): Promise<SlackListChannelsResult> {
  const maxPages = Math.max(
    1,
    Math.min(SLACK_LIST_CHANNELS_MAX_PAGES, Math.floor(options.maxPages ?? SLACK_LIST_CHANNELS_MAX_PAGES)),
  );
  const channels: SlackChannelSummary[] = [];
  const seenIds = new Set<string>();
  const seenCursors = new Set<string>();
  let cursor: string | undefined;
  for (let page = 0; page < maxPages; page += 1) {
    const record = await callSlackWebApi(
      ctx,
      "conversations.list",
      {
        types: "public_channel,private_channel",
        exclude_archived: "true",
        limit: String(SLACK_LIST_CHANNELS_PAGE_LIMIT),
        cursor,
      },
      { httpMethod: "GET" },
    );
    const list = Array.isArray(record.channels) ? record.channels : [];
    for (const raw of list) {
      const channel = asRecord(raw);
      if (channel === undefined) continue;
      const id = typeof channel.id === "string" ? channel.id : "";
      if (!SLACK_GENERIC_ID_PATTERN.test(id) || seenIds.has(id)) continue;
      seenIds.add(id);
      channels.push({
        id,
        name: typeof channel.name === "string" ? channel.name : id,
        isPrivate: channel.is_private === true,
        isMember: channel.is_member === true,
      });
    }
    const next = asRecord(record.response_metadata)?.next_cursor;
    if (typeof next !== "string" || next.length === 0) {
      return { channels, truncated: false };
    }
    if (seenCursors.has(next)) {
      return { channels, truncated: true };
    }
    seenCursors.add(next);
    cursor = next;
  }
  return { channels, truncated: true };
}
