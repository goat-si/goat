// The Slack calls behind the host's slack.* agent tools and its live progress message: post and
// delete a message, read a thread or an allowlisted channel, list and look up members, search with
// the owner's user token, and upload a file. The host checks tiers, opt-ins and allowlists before
// it asks; this side checks shapes and talks to Slack. A user token arrives only in the params of
// one slack/search request and is never kept.

import { open } from "node:fs/promises";
import { basename, isAbsolute } from "node:path";

import {
  SlackApiError,
  SlackRequestValidationError,
  asRecord,
  callSlackWebApi,
  requireSlackId,
  requireText,
  requireTs,
  slackCustomizeFields,
  type SlackWebApiContext,
} from "./webApi.ts";

export const SLACK_TOOL_METHODS: ReadonlySet<string> = new Set([
  "slack/tool_post",
  "slack/delete_message",
  "slack/thread_read",
  "slack/channel_history",
  "slack/members",
  "slack/user_lookup",
  "slack/search",
  "slack/upload",
]);

/** Runs a call with the connection's lease-fenced bot-token context. */
export type SlackToolLease = <T>(
  params: Record<string, unknown>,
  run: (ctx: SlackWebApiContext) => Promise<T>,
) => Promise<T>;

const MAX_READ = 200;
const USER_PAGES = 5;
const LOOKUP_MATCHES = 20;
const UPLOAD_MAX_BYTES = 50 * 1024 * 1024;

function text(params: Record<string, unknown>, key: string, maxChars: number): string {
  const value = params[key];
  if (typeof value !== "string") throw new SlackRequestValidationError(`${key} must be a string`);
  return requireText(key, value.trim(), maxChars);
}

function optText(params: Record<string, unknown>, key: string, maxChars: number): string | undefined {
  return params[key] === undefined ? undefined : text(params, key, maxChars);
}

function limit(params: Record<string, unknown>, key: string, fallback: number, max: number): number {
  const value = params[key] ?? fallback;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 1 || value > max) {
    throw new SlackRequestValidationError(`${key} must be 1 to ${max}`);
  }
  return value;
}

function optTs(params: Record<string, unknown>, key: string): string | undefined {
  return params[key] === undefined ? undefined : requireTs(key, params[key]);
}

function records(value: unknown): Record<string, unknown>[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item): Record<string, unknown>[] => {
    const record = asRecord(item);
    return record === undefined ? [] : [record];
  });
}

function textField(record: Record<string, unknown> | undefined, key: string): string | undefined {
  const value = record?.[key];
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** A Slack message as the agent reads it: who, when, text, and file names (never file URLs). */
export function toolMessage(raw: Record<string, unknown>): Record<string, unknown> {
  const files = records(raw["files"]).flatMap((file) => textField(file, "name") ?? []);
  return {
    ts: textField(raw, "ts"),
    ...(textField(raw, "thread_ts") !== undefined ? { threadTs: textField(raw, "thread_ts") } : {}),
    ...(textField(raw, "user") !== undefined ? { userId: textField(raw, "user") } : {}),
    ...(textField(raw, "bot_id") !== undefined ? { botId: textField(raw, "bot_id") } : {}),
    ...(textField(raw, "username") !== undefined ? { username: textField(raw, "username") } : {}),
    text: textField(raw, "text") ?? "",
    ...(typeof raw["reply_count"] === "number" ? { replyCount: raw["reply_count"] } : {}),
    ...(files.length > 0 ? { files } : {}),
  };
}

/** A Slack user as the agent needs it to tag them. */
export function toolUser(raw: Record<string, unknown>): Record<string, unknown> {
  const profile = asRecord(raw["profile"]);
  const id = textField(raw, "id") ?? "";
  return {
    id,
    name: textField(raw, "name") ?? "",
    ...(textField(raw, "real_name") ?? textField(profile, "real_name")
      ? { realName: textField(raw, "real_name") ?? textField(profile, "real_name") }
      : {}),
    ...(textField(profile, "display_name") !== undefined ? { displayName: textField(profile, "display_name") } : {}),
    isBot: raw["is_bot"] === true,
    deleted: raw["deleted"] === true,
    mention: `<@${id}>`,
  };
}

function nextCursor(record: Record<string, unknown>): string | undefined {
  return textField(asRecord(record["response_metadata"]), "next_cursor");
}

async function post(ctx: SlackWebApiContext, params: Record<string, unknown>): Promise<Record<string, unknown>> {
  const channel = requireSlackId("channelId", params["channelId"]);
  const threadTs = optTs(params, "threadTs");
  const body = {
    channel,
    text: text(params, "text", 12_000),
    ...(threadTs !== undefined ? { thread_ts: threadTs } : {}),
    ...slackCustomizeFields({
      ...(typeof params["username"] === "string" ? { username: params["username"] } : {}),
      ...(typeof params["iconUrl"] === "string" ? { iconUrl: params["iconUrl"] } : {}),
    }),
  };
  const answer = await callSlackWebApi(ctx, "chat.postMessage", body, { channelId: channel });
  return { channelId: channel, ts: textField(answer, "ts") };
}

async function deleteMessage(ctx: SlackWebApiContext, params: Record<string, unknown>): Promise<Record<string, unknown>> {
  const channel = requireSlackId("channelId", params["channelId"]);
  const ts = requireTs("ts", params["ts"]);
  try {
    await callSlackWebApi(ctx, "chat.delete", { channel, ts }, { channelId: channel });
    return { deleted: true };
  } catch (error: unknown) {
    if (error instanceof SlackApiError && error.slackError === "message_not_found") return { deleted: false };
    throw error;
  }
}

async function readMessages(
  ctx: SlackWebApiContext,
  params: Record<string, unknown>,
  history: boolean,
): Promise<Record<string, unknown>> {
  const channel = requireSlackId("channelId", params["channelId"]);
  const count = limit(params, "limit", 50, MAX_READ);
  const threadTs = history ? undefined : optTs(params, "threadTs");
  const oldest = history ? optTs(params, "oldest") : undefined;
  const latest = history ? optTs(params, "latest") : undefined;
  const method = threadTs !== undefined ? "conversations.replies" : "conversations.history";
  const answer = await callSlackWebApi(
    ctx,
    method,
    {
      channel,
      limit: count,
      ...(threadTs !== undefined ? { ts: threadTs } : {}),
      ...(oldest !== undefined ? { oldest } : {}),
      ...(latest !== undefined ? { latest } : {}),
    },
    { httpMethod: "GET", channelId: channel },
  );
  const messages = records(answer["messages"]).map(toolMessage);
  // conversations.history is newest first; the agent reads oldest first, like the thread.
  if (method === "conversations.history") messages.reverse();
  return { channelId: channel, messages, hasMore: answer["has_more"] === true };
}

async function userInfo(ctx: SlackWebApiContext, user: string): Promise<Record<string, unknown> | undefined> {
  try {
    const answer = await callSlackWebApi(ctx, "users.info", { user }, { httpMethod: "GET" });
    const record = asRecord(answer["user"]);
    return record === undefined ? undefined : toolUser(record);
  } catch (error: unknown) {
    if (error instanceof SlackApiError && error.slackError === "user_not_found") return undefined;
    throw error;
  }
}

async function members(ctx: SlackWebApiContext, params: Record<string, unknown>): Promise<Record<string, unknown>> {
  const channel = requireSlackId("channelId", params["channelId"]);
  const cursor = optText(params, "cursor", 512);
  const answer = await callSlackWebApi(
    ctx,
    "conversations.members",
    { channel, limit: limit(params, "limit", 100, MAX_READ), ...(cursor !== undefined ? { cursor } : {}) },
    { httpMethod: "GET", channelId: channel },
  );
  const ids = Array.isArray(answer["members"]) ? answer["members"].filter((id) => typeof id === "string") : [];
  const users = await Promise.all(ids.map(async (id) => (await userInfo(ctx, id)) ?? { id, mention: `<@${id}>` }));
  const next = nextCursor(answer);
  return { channelId: channel, members: users, ...(next !== undefined ? { nextCursor: next } : {}) };
}

async function userLookup(ctx: SlackWebApiContext, params: Record<string, unknown>): Promise<Record<string, unknown>> {
  const userId = params["userId"] === undefined ? undefined : requireSlackId("userId", params["userId"]);
  const email = optText(params, "email", 254);
  const query = optText(params, "query", 100);
  if ([userId, email, query].filter((v) => v !== undefined).length !== 1) {
    throw new SlackRequestValidationError("pass exactly one of userId, email or query");
  }
  if (userId !== undefined) {
    const user = await userInfo(ctx, userId);
    return { users: user === undefined ? [] : [user] };
  }
  if (email !== undefined) {
    try {
      const answer = await callSlackWebApi(ctx, "users.lookupByEmail", { email }, { httpMethod: "GET" });
      const record = asRecord(answer["user"]);
      return { users: record === undefined ? [] : [toolUser(record)] };
    } catch (error: unknown) {
      if (error instanceof SlackApiError && error.slackError === "users_not_found") return { users: [] };
      throw error;
    }
  }
  const needle = (query ?? "").toLowerCase();
  const found: Record<string, unknown>[] = [];
  let cursor: string | undefined;
  let truncated = false;
  for (let page = 0; page < USER_PAGES && found.length < LOOKUP_MATCHES; page += 1) {
    const answer = await callSlackWebApi(
      ctx,
      "users.list",
      { limit: 200, ...(cursor !== undefined ? { cursor } : {}) },
      { httpMethod: "GET" },
    );
    for (const raw of records(answer["members"])) {
      const user = toolUser(raw);
      if (user["deleted"] === true) continue;
      const names = [user["name"], user["realName"], user["displayName"]];
      if (names.some((name) => typeof name === "string" && name.toLowerCase().includes(needle))) {
        found.push(user);
        if (found.length >= LOOKUP_MATCHES) break;
      }
    }
    cursor = nextCursor(answer);
    if (cursor === undefined) break;
    truncated = page === USER_PAGES - 1;
  }
  return { users: found, ...(truncated ? { truncated: true } : {}) };
}

async function search(ctx: SlackWebApiContext, params: Record<string, unknown>): Promise<Record<string, unknown>> {
  const userToken = params["userToken"];
  if (typeof userToken !== "string" || !userToken.startsWith("xoxp-")) {
    throw new SlackRequestValidationError("search needs a user token");
  }
  const answer = await callSlackWebApi(
    { ...ctx, botToken: userToken },
    "search.messages",
    { query: text(params, "query", 500), count: limit(params, "count", 20, 50), sort: "score" },
    { httpMethod: "GET" },
  );
  const messages = asRecord(answer["messages"]);
  const matches = records(messages?.["matches"]).map((match) => {
    const channel = asRecord(match["channel"]);
    return {
      ...toolMessage(match),
      ...(textField(channel, "id") !== undefined ? { channelId: textField(channel, "id") } : {}),
      ...(textField(channel, "name") !== undefined ? { channelName: textField(channel, "name") } : {}),
      ...(textField(match, "permalink") !== undefined ? { permalink: textField(match, "permalink") } : {}),
    };
  });
  return { matches, total: typeof messages?.["total"] === "number" ? messages["total"] : matches.length };
}

function isSlackUploadUrl(raw: string): boolean {
  try {
    const url = new URL(raw);
    return url.protocol === "https:" && url.username === "" && (url.hostname === "slack.com" || url.hostname.endsWith(".slack.com"));
  } catch {
    return false;
  }
}

/** One open file, its size checked on that handle, read in full and never past the cap. */
async function readBounded(path: string): Promise<Uint8Array<ArrayBuffer>> {
  const tooBig = () => new SlackRequestValidationError(`the file must exist and hold 1 to ${UPLOAD_MAX_BYTES} bytes`);
  const handle = await open(path, "r").catch(() => {
    throw tooBig();
  });
  try {
    const info = await handle.stat();
    if (!info.isFile() || info.size === 0 || info.size > UPLOAD_MAX_BYTES) throw tooBig();
    const bytes = new Uint8Array(new ArrayBuffer(info.size));
    const { bytesRead } = await handle.read(bytes, 0, info.size, 0);
    const extra = await handle.read(new Uint8Array(1), 0, 1, info.size);
    if (bytesRead !== info.size || extra.bytesRead !== 0) {
      throw new SlackRequestValidationError("the file changed while it was read");
    }
    return bytes;
  } finally {
    await handle.close();
  }
}

async function upload(ctx: SlackWebApiContext, params: Record<string, unknown>): Promise<Record<string, unknown>> {
  const channel = requireSlackId("channelId", params["channelId"]);
  const threadTs = optTs(params, "threadTs");
  const path = text(params, "path", 4096);
  if (!isAbsolute(path)) throw new SlackRequestValidationError("path must be absolute");
  const bytes = await readBounded(path);
  const filename = basename(path);
  const title = optText(params, "title", 250) ?? filename;
  const comment = optText(params, "comment", 4000);
  const ticket = await callSlackWebApi(
    ctx,
    "files.getUploadURLExternal",
    { filename, length: bytes.byteLength },
    // Slack documents this method as form-encoded only.
    { httpMethod: "FORM" },
  );
  const uploadUrl = textField(ticket, "upload_url");
  const fileId = textField(ticket, "file_id");
  if (uploadUrl === undefined || fileId === undefined || !isSlackUploadUrl(uploadUrl)) {
    throw new SlackApiError("files.getUploadURLExternal", "invalid_upload_ticket", "Slack returned no usable upload URL");
  }
  const sent = await ctx.fetchImpl(uploadUrl, {
    method: "POST",
    headers: { "Content-Type": "application/octet-stream" },
    bodyBytes: bytes,
    redirect: "error",
    ...(ctx.signal !== undefined ? { signal: ctx.signal } : {}),
  });
  if (!sent.ok) {
    throw new SlackApiError("files.upload", `http_${sent.status}`, `the upload answered HTTP ${sent.status}`, sent.status);
  }
  await callSlackWebApi(
    ctx,
    "files.completeUploadExternal",
    {
      files: [{ id: fileId, title }],
      channel_id: channel,
      ...(threadTs !== undefined ? { thread_ts: threadTs } : {}),
      ...(comment !== undefined ? { initial_comment: comment } : {}),
    },
    { channelId: channel },
  );
  return { fileId, bytes: bytes.byteLength };
}

/** Runs one tool method on the connection's lease-fenced context. */
export function dispatchSlackTool(
  method: string,
  params: Record<string, unknown>,
  withLease: SlackToolLease,
): Promise<Record<string, unknown>> {
  return withLease(params, (ctx) => {
    switch (method) {
      case "slack/tool_post":
        return post(ctx, params);
      case "slack/delete_message":
        return deleteMessage(ctx, params);
      case "slack/thread_read":
        return readMessages(ctx, params, false);
      case "slack/channel_history":
        return readMessages(ctx, params, true);
      case "slack/members":
        return members(ctx, params);
      case "slack/user_lookup":
        return userLookup(ctx, params);
      case "slack/search":
        return search(ctx, params);
      case "slack/upload":
        return upload(ctx, params);
      default:
        throw new SlackRequestValidationError(`unknown Slack tool method ${method}`);
    }
  });
}
