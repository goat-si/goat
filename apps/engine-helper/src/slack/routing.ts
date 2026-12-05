/**
 * Slack event routing, bot-loop prevention, mention stripping, and mrkdwn chunking.
 *
 * Mirrors GOAT v1's Slack routing invariants (strict ID/ts validation, self-bot and
 * noisy-subtype filtering, rich_text fallback, fence-preserving chunking) while adding
 * `file_share` support, tracked-thread routing, and attachment policy integration.
 */
import {
  parseAgentSessionStopped,
  parseAssistantThreadStarted,
  parseMessagesTabOpened,
} from "./agentRouting.ts";
import { filterSlackAttachments, type SlackAttachmentPolicy } from "./attachments.ts";
import type {
  SlackAgentSessionStoppedNotice,
  SlackFileObject,
  SlackInboundDedupMetadata,
  SlackInboundSurface,
  SlackRejectedAttachment,
  SlackReplyAddress,
  SlackSanitizedAttachment,
  SlackSurfaceOpenedNotice,
} from "./types.ts";

/** Same limit as the host's outbox chunks (goat2-host-channels SLACK_CHUNK_UTF16_UNITS). */
export const DEFAULT_SLACK_CHUNK_CHARS = 3500;
export const MAX_SLACK_REPLY_CHUNKS = 10;
const MIN_FENCE_AWARE_LIMIT = 24;
const MAX_FENCE_LANG = 20;
const RICH_TEXT_MAX_NODES = 2000;
const RICH_TEXT_MAX_CHARS = 8000;
const TRUNCATION_SUFFIX_LONG = "\n\n… (truncated)";
const TRUNCATION_SUFFIX_SHORT = "…";

const SLACK_ID_PATTERN = /^[A-Z0-9]{2,32}$/;
const SLACK_EVENT_ID_PATTERN = /^Ev[A-Za-z0-9]{4,64}$/;
const SLACK_TS_PATTERN = /^\d{1,12}\.\d{1,9}$/;
const MARKDOWN_LINK_SCAN_PATTERN = /\[(?:[^\][\n]|\[[^\][\n]*\])+\]\(https?:\/\/[^)\s]+\)/g;

const ALLOWED_SUBTYPES: ReadonlySet<string> = new Set(["file_share"]);

export interface SlackRoutingConfig {
  readonly botUserId: string;
  readonly teamId: string;
  readonly channelScope?: "all" | "listed";
  readonly allowedChannelIds?: ReadonlySet<string>;
  readonly trackedThreadKeys?: ReadonlySet<string>;
  readonly isTrackedThread?: (channelId: string, threadTs: string) => boolean;
  readonly attachmentPolicy?: SlackAttachmentPolicy;
  readonly allowExternalUsers?: boolean;
}

export type SlackRoutingIgnoreReason =
  | "not_event_callback"
  | "malformed"
  | "missing_expected_team"
  | "missing_team_id"
  | "team_mismatch"
  | "unsupported_event"
  | "own_bot"
  | "bot_message"
  | "ignored_subtype"
  | "hidden"
  | "missing_user"
  | "external_user"
  | "channel_not_allowed"
  | "handled_by_app_mention"
  | "untracked_channel_message"
  | "empty";

export interface SlackRoutedMessage {
  readonly messageKey: string;
  readonly isDirectMessage: boolean;
  readonly surface: SlackInboundSurface;
  readonly text: string;
  readonly rawText: string;
  readonly replyAddress: SlackReplyAddress;
  readonly dedup: SlackInboundDedupMetadata;
  readonly attachments: ReadonlyArray<SlackSanitizedAttachment>;
  readonly rejectedAttachments: ReadonlyArray<SlackRejectedAttachment>;
}

export interface SlackRevocationNotice {
  readonly kind: "tokens_revoked" | "app_uninstalled";
  readonly eventTime?: number;
}

export type SlackRoutingDecision =
  | { readonly kind: "route"; readonly routed: SlackRoutedMessage }
  | { readonly kind: "revocation"; readonly revocation: SlackRevocationNotice }
  | { readonly kind: "agent_session_stopped"; readonly notice: SlackAgentSessionStoppedNotice }
  | { readonly kind: "surface_opened"; readonly notice: SlackSurfaceOpenedNotice }
  | { readonly kind: "ignore"; readonly reason: SlackRoutingIgnoreReason };

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function readString(record: Record<string, unknown>, key: string): string | undefined {
  const value = record[key];
  return typeof value === "string" ? value : undefined;
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Returns true if `text` contains a Slack mention targeting `botUserId`. */
export function containsBotMention(text: string, botUserId: string): boolean {
  if (!botUserId) return false;
  const pattern = new RegExp(`<@${escapeRegExp(botUserId)}(?:\\|[^>]*)?>`);
  return pattern.test(text);
}

/** Removes `<@BOT>` and `<@BOT|name>` tokens for `botUserId` only and normalizes spaces. */
export function stripBotMention(text: string, botUserId: string): string {
  if (!botUserId) return text.trim();
  const mention = new RegExp(`<@${escapeRegExp(botUserId)}(?:\\|[^>]*)?>`, "g");
  return text
    .replace(mention, " ")
    .replace(/[ \t]+/g, " ")
    .replace(/ *\n */g, "\n")
    .trim();
}

function elementsOf(value: unknown): ReadonlyArray<unknown> {
  const elements = asRecord(value)?.elements;
  return Array.isArray(elements) ? elements : [];
}

/** Extracts plain text from Slack `rich_text` blocks when `event.text` is empty. */
function extractRichText(blocks: unknown): string {
  if (!Array.isArray(blocks)) return "";
  const lines: string[] = [];
  let nodes = 0;

  const leaf = (value: unknown): string => {
    const element = asRecord(value);
    if (element === undefined) return "";
    const field = (key: string): string => (typeof element[key] === "string" ? element[key] : "");
    switch (element.type) {
      case "text":
        return field("text");
      case "link":
        return field("text") || field("url");
      case "user": {
        const uid = field("user_id");
        return SLACK_ID_PATTERN.test(uid) ? `<@${uid}>` : "";
      }
      case "channel": {
        const cid = field("channel_id");
        return SLACK_ID_PATTERN.test(cid) ? `<#${cid}>` : "";
      }
      case "emoji": {
        const name = field("name");
        return /^[a-z0-9_+'-]{1,100}$/.test(name) ? `:${name}:` : "";
      }
      default:
        return "";
    }
  };

  const walkContainer = (value: unknown, depth: number): void => {
    if (depth > 4) return;
    const element = asRecord(value);
    if (element?.type === "rich_text_list") {
      for (const item of elementsOf(element)) {
        walkContainer(item, depth + 1);
      }
      return;
    }
    let line = "";
    for (const child of elementsOf(element)) {
      if (++nodes > RICH_TEXT_MAX_NODES) break;
      line += leaf(child);
    }
    lines.push(line);
  };

  for (const block of blocks) {
    const record = asRecord(block);
    if (record?.type !== "rich_text") continue;
    for (const element of elementsOf(record)) {
      walkContainer(element, 0);
    }
    if (nodes > RICH_TEXT_MAX_NODES) break;
  }

  return lines.join("\n").slice(0, RICH_TEXT_MAX_CHARS);
}

function parseSlackFiles(rawFiles: unknown): ReadonlyArray<SlackFileObject> {
  if (!Array.isArray(rawFiles)) return [];
  const out: SlackFileObject[] = [];
  for (const entry of rawFiles) {
    const rec = asRecord(entry);
    if (rec === undefined) continue;
    const id = readString(rec, "id");
    if (id === undefined || id.length === 0) continue;
    const name = readString(rec, "name");
    const title = readString(rec, "title");
    const mimetype = readString(rec, "mimetype");
    const filetype = readString(rec, "filetype");
    const urlPrivate = readString(rec, "url_private");
    const urlPrivateDownload = readString(rec, "url_private_download");
    const permalink = readString(rec, "permalink");
    const mode = readString(rec, "mode");
    const size = typeof rec.size === "number" ? rec.size : undefined;
    out.push({
      id,
      ...(name !== undefined ? { name } : {}),
      ...(title !== undefined ? { title } : {}),
      ...(mimetype !== undefined ? { mimetype } : {}),
      ...(filetype !== undefined ? { filetype } : {}),
      ...(size !== undefined ? { size } : {}),
      ...(urlPrivate !== undefined ? { url_private: urlPrivate } : {}),
      ...(urlPrivateDownload !== undefined ? { url_private_download: urlPrivateDownload } : {}),
      ...(permalink !== undefined ? { permalink } : {}),
      ...(mode !== undefined ? { mode } : {}),
    });
  }
  return out;
}

function isThreadTracked(
  config: SlackRoutingConfig,
  teamId: string,
  channelId: string,
  threadTs: string,
): boolean {
  if (config.isTrackedThread?.(channelId, threadTs) === true) return true;
  if (config.trackedThreadKeys === undefined) return false;
  return (
    config.trackedThreadKeys.has(`${channelId}:${threadTs}`) ||
    config.trackedThreadKeys.has(`${teamId}:${channelId}:${threadTs}`)
  );
}

/**
 * Classifies and routes an Events API `event_callback` payload into either a routed message,
 * a workspace revocation notice, or an ignored reason.
 */
export function routeSlackEvent(
  payload: unknown,
  config: SlackRoutingConfig,
): SlackRoutingDecision {
  const ignore = (reason: SlackRoutingIgnoreReason): SlackRoutingDecision => ({
    kind: "ignore",
    reason,
  });

  const expectedTeamId = typeof config.teamId === "string" ? config.teamId.trim() : "";
  if (expectedTeamId.length === 0 || !SLACK_ID_PATTERN.test(expectedTeamId)) {
    return ignore("missing_expected_team");
  }

  const callback = asRecord(payload);
  if (callback === undefined || callback.type !== "event_callback") {
    return ignore("not_event_callback");
  }

  const teamId = readString(callback, "team_id");
  if (teamId === undefined || teamId.trim().length === 0) {
    return ignore("missing_team_id");
  }

  const eventId = readString(callback, "event_id");
  const rawEvent = asRecord(callback.event);
  if (
    !SLACK_ID_PATTERN.test(teamId) ||
    eventId === undefined ||
    !SLACK_EVENT_ID_PATTERN.test(eventId) ||
    rawEvent === undefined
  ) {
    return ignore("malformed");
  }

  if (teamId !== expectedTeamId) {
    return ignore("team_mismatch");
  }

  const eventType = readString(rawEvent, "type");
  const eventTime =
    typeof callback.event_time === "number" &&
    Number.isFinite(callback.event_time) &&
    callback.event_time >= 0
      ? callback.event_time
      : undefined;

  if (eventType === "app_uninstalled") {
    return {
      kind: "revocation",
      revocation: {
        kind: "app_uninstalled",
        ...(eventTime !== undefined ? { eventTime } : {}),
      },
    };
  }

  if (eventType === "tokens_revoked") {
    const tokens = asRecord(rawEvent.tokens);
    const botTokens = Array.isArray(tokens?.bot) ? tokens.bot : [];
    if (!botTokens.includes(config.botUserId)) {
      return ignore("unsupported_event");
    }
    return {
      kind: "revocation",
      revocation: {
        kind: "tokens_revoked",
        ...(eventTime !== undefined ? { eventTime } : {}),
      },
    };
  }

  if (eventType === "agent_session_stopped") {
    const notice = parseAgentSessionStopped(rawEvent, teamId, eventId);
    return notice !== undefined ? { kind: "agent_session_stopped", notice } : ignore("malformed");
  }
  if (eventType === "app_home_opened") {
    // Only the Messages tab is the agent's surface; the Home tab carries no conversation.
    if (readString(rawEvent, "tab") !== "messages") return ignore("unsupported_event");
    const notice = parseMessagesTabOpened(rawEvent, teamId, eventId);
    return notice !== undefined ? { kind: "surface_opened", notice } : ignore("malformed");
  }
  if (eventType === "assistant_thread_started") {
    const notice = parseAssistantThreadStarted(rawEvent, teamId, eventId);
    return notice !== undefined ? { kind: "surface_opened", notice } : ignore("malformed");
  }

  if (eventType !== "message" && eventType !== "app_mention") {
    return ignore("unsupported_event");
  }

  const subtype = readString(rawEvent, "subtype");
  const userId = readString(rawEvent, "user");

  if (userId === config.botUserId) {
    return ignore("own_bot");
  }
  if (
    rawEvent.bot_id !== undefined ||
    rawEvent.bot_profile !== undefined ||
    // An app's post (this bot's own replies included) is never input: no reply loops.
    rawEvent.app_id !== undefined ||
    subtype === "bot_message"
  ) {
    return ignore("bot_message");
  }
  if (subtype !== undefined && !ALLOWED_SUBTYPES.has(subtype)) {
    return ignore("ignored_subtype");
  }
  if (rawEvent.hidden === true) {
    return ignore("hidden");
  }
  if (userId === undefined) {
    return ignore("missing_user");
  }

  if (!config.allowExternalUsers) {
    const externalTeams = [
      readString(rawEvent, "user_team"),
      readString(rawEvent, "team"),
      readString(rawEvent, "source_team"),
    ];
    if (externalTeams.some((team) => team !== undefined && team !== teamId)) {
      return ignore("external_user");
    }
  }

  const channelId = readString(rawEvent, "channel");
  const ts = readString(rawEvent, "ts");
  const threadTs = readString(rawEvent, "thread_ts");
  const clientMsgId = readString(rawEvent, "client_msg_id");
  const channelType = readString(rawEvent, "channel_type");

  if (
    !SLACK_ID_PATTERN.test(userId) ||
    channelId === undefined ||
    !SLACK_ID_PATTERN.test(channelId) ||
    ts === undefined ||
    !SLACK_TS_PATTERN.test(ts) ||
    (threadTs !== undefined && !SLACK_TS_PATTERN.test(threadTs))
  ) {
    return ignore("malformed");
  }

  const rawTextCandidate = readString(rawEvent, "text") ?? "";
  const rawText =
    rawTextCandidate.trim().length > 0 ? rawTextCandidate : extractRichText(rawEvent.blocks);

  // Only 1:1 DMs (`channel_type === "im"`) route without a mention; group DMs (`mpim`)
  // require an explicit mention / `app_mention` like channels.
  const isDirectMessage = channelType === "im";
  const textContainsBotMention = containsBotMention(rawText, config.botUserId);
  const hasThreadTs = threadTs !== undefined;
  const trackedThread = hasThreadTs && isThreadTracked(config, teamId, channelId, threadTs);

  if (
    !isDirectMessage &&
    config.channelScope === "listed" &&
    !(config.allowedChannelIds?.has(channelId) ?? false)
  ) {
    return ignore("channel_not_allowed");
  }

  // Slack delivers non-DM bot mentions as BOTH `message` and `app_mention` with distinct
  // `event_id`s and no `client_msg_id` on `app_mention`. Drop the raw `message` copy here
  // so only `app_mention` ingests the turn.
  if (!isDirectMessage && eventType === "message" && textContainsBotMention) {
    return ignore("handled_by_app_mention");
  }

  let surface: SlackInboundSurface;
  let replyThreadTs: string | undefined;

  if (isDirectMessage) {
    surface = "dm";
    replyThreadTs = threadTs;
  } else if (eventType === "app_mention") {
    surface = "mention";
    replyThreadTs = threadTs ?? ts;
  } else if (hasThreadTs && trackedThread) {
    surface = "thread";
    replyThreadTs = threadTs;
  } else {
    return ignore("untracked_channel_message");
  }

  const text = stripBotMention(rawText, config.botUserId);
  const attachmentResult = filterSlackAttachments(
    parseSlackFiles(rawEvent.files),
    config.attachmentPolicy,
  );

  if (text.length === 0 && attachmentResult.accepted.length === 0) {
    return ignore("empty");
  }

  const rootTs = threadTs ?? ts;
  const messageKey = `${teamId}:${channelId}:${ts}`;
  const replyAddress: SlackReplyAddress = {
    channelId,
    teamId,
    ...(replyThreadTs !== undefined ? { threadTs: replyThreadTs } : {}),
  };

  const dedup: SlackInboundDedupMetadata = {
    eventId,
    ...(clientMsgId !== undefined && clientMsgId.length > 0 ? { clientMsgId } : {}),
    messageTs: ts,
    ...(threadTs !== undefined ? { threadTs } : {}),
    channelId,
    userId,
    teamId,
    messageKey,
    dedupeKey: `${teamId}:${eventId}`,
    conversationKey: `${teamId}:${channelId}:${rootTs}`,
  };

  return {
    kind: "route",
    routed: {
      messageKey,
      isDirectMessage,
      surface,
      text,
      rawText,
      replyAddress,
      dedup,
      attachments: attachmentResult.accepted,
      rejectedAttachments: attachmentResult.rejected,
    },
  };
}


interface OpenFence {
  readonly marker: string;
  readonly lang: string;
}

const FENCE_LINE = /^ {0,3}(`{3,}|~{3,})[ \t]*([^\n`]*)$/;
const FENCE_ANYWHERE = /^ {0,3}(?:`{3,}|~{3,})/m;

function fenceReserve(lang: string, marker = "```"): number {
  return (marker + lang + "\n").length + ("\n" + marker).length;
}

function fenceLangOf(info: string): string {
  return /^[A-Za-z0-9_+#.-]*$/.test(info) ? info.slice(0, MAX_FENCE_LANG) : "";
}

function scanOpenFence(
  text: string,
  initial: OpenFence | null,
  atLineStart: boolean,
): OpenFence | null {
  let open = initial;
  const lines = text.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    if (index === 0 && !atLineStart) continue;
    const line = lines[index] ?? "";
    const match = FENCE_LINE.exec(line);
    if (match === null) continue;
    const marker = match[1] ?? "";
    const info = (match[2] ?? "").trim();
    if (open !== null) {
      if (marker[0] === open.marker[0] && marker.length >= open.marker.length && info === "") {
        open = null;
      }
      continue;
    }
    open = { marker, lang: fenceLangOf(info) };
  }
  return open;
}

function widestFenceOpener(text: string): OpenFence {
  let widest: OpenFence = { marker: "```", lang: "" };
  let open: OpenFence | null = null;
  for (const line of text.split("\n")) {
    const match = FENCE_LINE.exec(line);
    if (match === null) continue;
    const marker = match[1] ?? "";
    const info = (match[2] ?? "").trim();
    if (open !== null) {
      if (marker[0] === open.marker[0] && marker.length >= open.marker.length && info === "") {
        open = null;
      }
      continue;
    }
    open = { marker, lang: fenceLangOf(info) };
    if (fenceReserve(open.lang, marker) > fenceReserve(widest.lang, widest.marker)) {
      widest = open;
    }
  }
  return widest;
}

function safeCut(text: string, index: number): number {
  if (index >= text.length) return text.length;
  const code = text.charCodeAt(index);
  if (code < 0xdc00 || code > 0xdfff) return index;
  return index > 1 ? index - 1 : index + 1;
}

/** Splits text on paragraph, line, or word boundaries without breaking surrogate pairs. */
function splitByBoundary(text: string, limit: number): string[] {
  const out: string[] = [];
  let rest = text;
  while (rest.length > limit) {
    const minPreferred = Math.floor(limit * 0.4);
    const paragraph = rest.lastIndexOf("\n\n", limit - 2);
    const newline = rest.lastIndexOf("\n", limit - 1);
    const space = rest.lastIndexOf(" ", limit - 1);

    let cut: number;
    if (paragraph >= minPreferred) {
      cut = paragraph + 2;
    } else if (newline > 0) {
      cut = newline + 1;
    } else if (space >= minPreferred) {
      cut = space + 1;
    } else {
      cut = safeCut(rest, limit);
    }
    if (cut <= 0) cut = safeCut(rest, Math.max(1, Math.min(limit, rest.length)));
    if (cut <= 0) cut = Math.min(2, rest.length);

    out.push(rest.slice(0, cut));
    rest = rest.slice(cut);
  }
  if (rest.length > 0) {
    out.push(rest);
  }
  return out;
}

/**
 * Splits long outgoing text into Slack-safe chunks (default <= 3900 chars) on paragraph,
 * line, or word boundaries while closing and reopening fenced code blocks across seams.
 */
export function chunkSlackMessage(
  text: string,
  maxChars = DEFAULT_SLACK_CHUNK_CHARS,
): ReadonlyArray<string> {
  const cap = Math.max(1, Math.floor(maxChars));
  if (text.length <= cap) return [text];

  if (!FENCE_ANYWHERE.test(text) || cap < MIN_FENCE_AWARE_LIMIT) {
    return splitByBoundary(text, cap);
  }

  const widest = widestFenceOpener(text);
  const reserve = fenceReserve(widest.lang, widest.marker);
  const usableReserve = reserve < cap ? reserve : fenceReserve("");
  const keepLang = reserve < cap;
  const budget = Math.max(1, cap - usableReserve);

  const pieces = splitByBoundary(text, budget);
  const repairable = (fence: OpenFence | null): fence is OpenFence =>
    fence !== null && fenceReserve(fence.lang, fence.marker) <= usableReserve;

  const out: string[] = [];
  let open: OpenFence | null = null;
  let atLineStart = true;

  for (const piece of pieces) {
    const inherited = open;
    const after = scanOpenFence(piece, inherited, inherited !== null ? true : atLineStart);
    let chunk = piece;
    if (repairable(inherited)) {
      chunk = `${inherited.marker}${keepLang ? inherited.lang : ""}\n${chunk}`;
    }
    if (repairable(after)) {
      chunk = chunk.endsWith("\n") ? `${chunk}${after.marker}` : `${chunk}\n${after.marker}`;
    }
    out.push(chunk);
    open = repairable(after) ? after : null;
    atLineStart = piece.endsWith("\n");
  }

  return out.length > 0 ? out : [text];
}

export interface SlackChunkAndFormatOptions {
  readonly maxChars?: number;
  readonly formatMrkdwn?: boolean;
  readonly maxChunks?: number;
  readonly firstChunkPrefix?: string;
}

function chooseRawBoundary(rest: string, maxCut: number): number {
  const clampedMax = Math.max(1, Math.min(rest.length, maxCut));
  if (clampedMax >= rest.length) return rest.length;

  const minPreferred = Math.floor(clampedMax * 0.4);
  const paragraph = rest.lastIndexOf("\n\n", clampedMax - 2);
  const newline = rest.lastIndexOf("\n", clampedMax - 1);
  const space = rest.lastIndexOf(" ", clampedMax - 1);

  let cut: number;
  if (paragraph >= minPreferred) {
    cut = paragraph + 2;
  } else if (newline > 0) {
    cut = newline + 1;
  } else if (space >= minPreferred) {
    cut = space + 1;
  } else {
    cut = safeCut(rest, clampedMax);
  }

  // Avoid cutting inside a Markdown link `[label](https://...)` when a boundary precedes it.
  const scanWindow = rest.slice(0, Math.min(rest.length, clampedMax + 512));
  MARKDOWN_LINK_SCAN_PATTERN.lastIndex = 0;
  for (let match = MARKDOWN_LINK_SCAN_PATTERN.exec(scanWindow); match !== null; match = MARKDOWN_LINK_SCAN_PATTERN.exec(scanWindow)) {
    const start = match.index;
    const end = start + match[0].length;
    if (start < cut && cut < end) {
      if (start > 0) {
        cut = start;
      }
      break;
    }
    if (start >= cut) break;
  }

  cut = safeCut(rest, cut);
  if (cut <= 0) {
    cut = safeCut(rest, Math.max(1, clampedMax));
  }
  if (cut <= 0) {
    cut = Math.min(2, rest.length);
  }
  return cut;
}

/**
 * Chunks raw outgoing text BEFORE escaping/formatting to Slack mrkdwn so HTML entities
 * (`&amp;`, `&lt;`, `&gt;`) and converted `<url|label>` links are never split across chunk
 * seams. If escaping expands a chunk beyond `maxChars`, re-splits the raw slice smaller and
 * re-formats so every emitted chunk stays strictly `<= maxChars`. Caps output at `maxChunks`
 * (default 10) with a clean truncation suffix on the final chunk.
 */
export function chunkAndFormatSlackMessage(
  rawText: string,
  options: SlackChunkAndFormatOptions = {},
): ReadonlyArray<string> {
  const cap = Math.max(1, Math.floor(options.maxChars ?? DEFAULT_SLACK_CHUNK_CHARS));
  const shouldFormat = options.formatMrkdwn ?? true;
  const maxChunks = Math.max(1, Math.floor(options.maxChunks ?? MAX_SLACK_REPLY_CHUNKS));
  const firstChunkPrefix = options.firstChunkPrefix ?? "";

  const formatPiece = (text: string): string => (shouldFormat ? formatSlackMrkdwn(text) : text);

  const wholeFormatted = formatPiece(rawText);
  if (firstChunkPrefix.length + wholeFormatted.length <= cap) {
    return [`${firstChunkPrefix}${wholeFormatted}`];
  }

  const fenceAware = FENCE_ANYWHERE.test(rawText) && cap >= MIN_FENCE_AWARE_LIMIT;
  const widest = fenceAware ? widestFenceOpener(rawText) : { marker: "```", lang: "" };
  const reserve = fenceAware ? fenceReserve(widest.lang, widest.marker) : 0;
  const usableReserve = fenceAware ? (reserve < cap ? reserve : fenceReserve("")) : 0;
  const keepLang = fenceAware && reserve < cap;
  const repairable = (fence: OpenFence | null): fence is OpenFence =>
    fenceAware && fence !== null && fenceReserve(fence.lang, fence.marker) <= usableReserve;

  const renderSlice = (
    rawSlice: string,
    inherited: OpenFence | null,
    atLineStart: boolean,
  ): { readonly formatted: string; readonly after: OpenFence | null } => {
    const after = fenceAware
      ? scanOpenFence(rawSlice, inherited, inherited !== null ? true : atLineStart)
      : null;
    let wrapped = rawSlice;
    if (repairable(inherited)) {
      wrapped = `${inherited.marker}${keepLang ? inherited.lang : ""}\n${wrapped}`;
    }
    if (repairable(after)) {
      wrapped = wrapped.endsWith("\n") ? `${wrapped}${after.marker}` : `${wrapped}\n${after.marker}`;
    }
    return {
      formatted: formatPiece(wrapped),
      after: repairable(after) ? after : null,
    };
  };

  const findMaxRawCut = (
    rest: string,
    budget: number,
    inherited: OpenFence | null,
    atLineStart: boolean,
  ): number => {
    if (budget <= 0) return 0;
    const initialHi = Math.min(rest.length, Math.max(1, budget));
    const safeInitialHi = safeCut(rest, initialHi);
    if (
      safeInitialHi > 0 &&
      renderSlice(rest.slice(0, safeInitialHi), inherited, atLineStart).formatted.length <= budget
    ) {
      return safeInitialHi;
    }
    let lo = 0;
    let hi = initialHi;
    while (lo < hi) {
      const mid = Math.ceil((lo + hi) / 2);
      if (renderSlice(rest.slice(0, mid), inherited, atLineStart).formatted.length <= budget) {
        lo = mid;
      } else {
        hi = mid - 1;
      }
    }
    let cut = safeCut(rest, lo);
    while (cut > 0 && renderSlice(rest.slice(0, cut), inherited, atLineStart).formatted.length > budget) {
      cut = safeCut(rest, cut - 1);
    }
    return cut;
  };

  const out: string[] = [];
  let rest = rawText;
  let open: OpenFence | null = null;
  let atLineStart = true;

  while (rest.length > 0 && out.length < maxChunks) {
    const prefix = out.length === 0 ? firstChunkPrefix : "";
    const targetLimit = cap - prefix.length;
    if (targetLimit <= 0) {
      out.push(prefix.slice(0, cap));
      break;
    }

    const wholeRest = renderSlice(rest, open, atLineStart);
    if (wholeRest.formatted.length <= targetLimit) {
      out.push(`${prefix}${wholeRest.formatted}`);
      rest = "";
      break;
    }

    const isFinalAllowedChunk = out.length === maxChunks - 1;
    if (isFinalAllowedChunk) {
      const suffix =
        targetLimit >= TRUNCATION_SUFFIX_LONG.length + 4
          ? TRUNCATION_SUFFIX_LONG
          : TRUNCATION_SUFFIX_SHORT;
      const contentBudget = targetLimit - suffix.length;
      if (contentBudget <= 0) {
        out.push(`${prefix}${suffix.slice(0, targetLimit)}`);
        break;
      }
      const maxRaw = findMaxRawCut(rest, contentBudget, open, atLineStart);
      if (maxRaw <= 0) {
        out.push(`${prefix}${suffix.slice(0, targetLimit)}`);
        break;
      }
      let cut = chooseRawBoundary(rest, maxRaw);
      let rendered = renderSlice(rest.slice(0, cut), open, atLineStart);
      if (rendered.formatted.length > contentBudget) {
        cut = maxRaw;
        rendered = renderSlice(rest.slice(0, cut), open, atLineStart);
      }
      const trimmed = rendered.formatted.trimEnd();
      out.push(`${prefix}${trimmed}${suffix}`);
      break;
    }

    const maxRaw = findMaxRawCut(rest, targetLimit, open, atLineStart);
    if (maxRaw <= 0) {
      // Degenerate tiny limit (e.g. maxChars < 5 with '&'): force progress without exceeding cap.
      const singleCut = safeCut(rest, 1) || Math.min(2, rest.length);
      const rendered = renderSlice(rest.slice(0, singleCut), open, atLineStart);
      out.push(`${prefix}${rendered.formatted.slice(0, targetLimit)}`);
      open = rendered.after;
      atLineStart = rest.slice(0, singleCut).endsWith("\n");
      rest = rest.slice(singleCut);
      continue;
    }

    let cut = chooseRawBoundary(rest, maxRaw);
    let rendered = renderSlice(rest.slice(0, cut), open, atLineStart);
    if (rendered.formatted.length > targetLimit) {
      cut = maxRaw;
      rendered = renderSlice(rest.slice(0, cut), open, atLineStart);
    }

    out.push(`${prefix}${rendered.formatted}`);
    open = rendered.after;
    atLineStart = rest.slice(0, cut).endsWith("\n");
    rest = rest.slice(cut);
  }

  return out.length > 0 ? out : [`${firstChunkPrefix}${wholeFormatted}`.slice(0, cap)];
}

const CODE_SPAN_PATTERN = /```[\s\S]*?```|`[^`\n]+`/g;
const STASH_MARKER = "\uE000";

/** Escapes Slack control chars and converts common Markdown constructs into Slack mrkdwn. */
export function formatSlackMrkdwn(text: string): string {
  const escaped = text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  const stash: string[] = [];
  const hidden = escaped.replaceAll(STASH_MARKER, "").replace(CODE_SPAN_PATTERN, (span) => {
    stash.push(span);
    return `${STASH_MARKER}${stash.length - 1}${STASH_MARKER}`;
  });
  const converted = hidden
    .replace(
      /\[((?:[^\][\n]|\[[^\][\n]*\])+)\]\((https?:\/\/[^)\s]+)\)/g,
      (_match, label: string, url: string) => `<${url.replaceAll("|", "%7C")}|${label}>`,
    )
    .replace(/\*\*\*([^*\n]+)\*\*\*/g, "*_$1_*")
    .replace(/\*\*([^*\n]+)\*\*/g, "*$1*")
    .replace(/__([^_\n]+)__/g, "*$1*")
    .replace(/~~([^~\n]+)~~/g, "~$1~")
    .replace(/^#{1,6}[ \t]+(.+?)[ \t#]*$/gm, (_match, title: string) =>
      title.startsWith("*") && title.endsWith("*") ? title : `*${title}*`,
    );
  return converted
    .replace(/\uE000(\d+)\uE000/g, (_match, index: string) => stash[Number(index)] ?? "")
    .replace(/^```[A-Za-z0-9_+#.-]+\n/gm, "```\n");
}
