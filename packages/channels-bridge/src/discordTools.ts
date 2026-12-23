import type { AuthRuntime } from "./auth.ts";
import {
  fetchToolResult,
  invalid,
  only,
  project,
  reaction,
  record,
  rows,
  text,
  upstreamFailure,
  type Fields,
} from "./toolProtocol.ts";
import { BridgeError } from "./types.ts";

export function discordId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    /^[1-9]\d{0,19}$/.test(value) &&
    BigInt(value) <= 0xffffffffffffffffn
  );
}

function id(value: unknown): string {
  if (!discordId(value)) invalid();
  return value;
}

function limit(value: unknown, fallback: number): number {
  if (value === undefined) return fallback;
  if (typeof value !== "number" || !Number.isInteger(value) || value < 1 || value > 100) invalid();
  return value;
}

function resultId(value: Fields): string {
  if (!discordId(value.id)) upstreamFailure();
  return value.id;
}

function user(value: unknown) {
  const u = record(value);
  return { id: resultId(u), ...project(u, "username", "global_name", "bot") };
}

function member(value: Fields) {
  return { user: user(value.user), ...project(value, "nick") };
}

function message(value: Fields, channel: string) {
  if (value.channel_id !== undefined && value.channel_id !== channel) upstreamFailure();
  const reference =
    value.message_reference == null ? undefined : record(value.message_reference).message_id;
  if (reference != null && !discordId(reference)) upstreamFailure();
  return {
    id: resultId(value),
    author: user(value.author),
    ...project(value, "content", "timestamp"),
    attachments: rows(value.attachments ?? []).map((file) => project(file, "filename")),
    ...(reference != null ? { message_reference: { message_id: reference } } : {}),
  };
}

// Discord's DM and group DM channel types are never managed guild targets.
function isDirect(value: Fields): boolean {
  return value.type === 1 || value.type === 3;
}

function channelSummary(value: Fields, guild: string) {
  if (isDirect(value)) upstreamFailure();
  if (value.guild_id !== undefined && value.guild_id !== guild) upstreamFailure();
  if (value.parent_id != null && !discordId(value.parent_id)) upstreamFailure();
  return { id: resultId(value), ...project(value, "name", "type", "parent_id") };
}

const ADMINISTRATOR = 1n << 3n;
const VIEW_CHANNEL = 1n << 10n;

function permissionBits(value: unknown): bigint | null {
  return typeof value === "string" && /^\d{1,20}$/.test(value) ? BigInt(value) : null;
}

/**
 * Whether the @everyone role (its id is the guild's) sees the channel: the role's own permissions, then
 * its overwrite on the channel. Anything missing reads as no. The host rule is the same
 * (goat2-host-channels discord/tool_watch.rs).
 */
function everyoneViews(guild: string, roles: unknown, channel: Fields): boolean {
  const everyone = (list: unknown): Fields | undefined =>
    Array.isArray(list) ? list.map(record).find((row) => row.id === guild) : undefined;
  const base = permissionBits(everyone(roles)?.permissions);
  if (base === null) return false;
  if ((base & ADMINISTRATOR) !== 0n) return true;
  if (!Array.isArray(channel.permission_overwrites)) return false;
  const overwrite = everyone(channel.permission_overwrites);
  if (!overwrite) return (base & VIEW_CHANNEL) !== 0n;
  const allow = permissionBits(overwrite.allow);
  const deny = permissionBits(overwrite.deny);
  if (allow === null || deny === null) return false;
  return (((base & ~deny) | allow) & VIEW_CHANNEL) !== 0n;
}

export async function discordTool(
  runtime: AuthRuntime,
  token: string,
  guild: string,
  operation: string,
  args: Fields,
) {
  function call(path: string, method: "GET" | "POST" | "PUT" | "DELETE" = "GET", payload?: Fields) {
    return fetchToolResult(runtime, `https://discord.com/api/v10/${path}`, {
      method,
      headers: {
        authorization: `Bot ${token}`,
        ...(payload ? { "content-type": "application/json" } : {}),
      },
      ...(payload ? { body: JSON.stringify(payload) } : {}),
    });
  }

  // Recheck at the provider on every channel-scoped operation, even for cached channels.
  async function verifyChannel(channel: string) {
    const info = record(await call(`channels/${channel}`));
    if (info.id !== channel || info.guild_id !== guild || isDirect(info)) {
      throw new BridgeError(
        403,
        "channel_guild_mismatch",
        "Channel does not belong to the bound guild",
      );
    }
    return info;
  }

  const base = `guilds/${guild}`;
  switch (operation) {
    case "guild_info": {
      only(args);
      const info = record(await call(`${base}?with_counts=true`));
      if (info.id !== guild) upstreamFailure();
      return project(info, "id", "name", "description", "approximate_member_count");
    }
    case "channels_list":
      only(args);
      return rows(await call(`${base}/channels`)).map((c) => ({
        ...channelSummary(c, guild),
        ...project(c, "topic"),
      }));
    // Ids only: permissions and roles never leave the bridge.
    case "public_channels": {
      only(args);
      const info = record(await call(base));
      if (info.id !== guild) upstreamFailure();
      const channels = rows(await call(`${base}/channels`));
      return {
        ids: channels.filter((c) => everyoneViews(guild, info.roles, c)).map((c) => resultId(c)),
      };
    }
    case "threads": {
      only(args);
      const active = record(await call(`${base}/threads/active`));
      return { threads: rows(active.threads).map((c) => channelSummary(c, guild)) };
    }
    case "channel_info": {
      only(args, "channelId");
      const info = await verifyChannel(id(args.channelId));
      return { ...channelSummary(info, guild), ...project(info, "guild_id", "topic") };
    }
    case "members_list": {
      only(args, "query", "limit", "after");
      const count = limit(args.limit, 25);
      if (args.query !== undefined && args.after !== undefined) invalid();
      const suffix =
        args.query !== undefined
          ? `/search?query=${encodeURIComponent(text(args.query, 100))}&limit=${count}`
          : `?limit=${count}${args.after === undefined ? "" : "&after=" + id(args.after)}`;
      return rows(await call(`${base}/members${suffix}`))
        .slice(0, count)
        .map(member);
    }
    case "user_lookup": {
      only(args, "userId");
      const target = id(args.userId);
      const found = member(record(await call(`${base}/members/${target}`)));
      if (found.user.id !== target) upstreamFailure();
      return found;
    }
    case "history": {
      only(args, "channelId", "limit", "before", "after");
      const channel = id(args.channelId);
      const count = limit(args.limit, 50);
      if (args.before !== undefined && args.after !== undefined) invalid();
      let path = `channels/${channel}/messages?limit=${count}`;
      if (args.before !== undefined) path += `&before=${id(args.before)}`;
      if (args.after !== undefined) path += `&after=${id(args.after)}`;
      await verifyChannel(channel);
      const messages = rows(await call(path))
        .slice(0, count)
        .map((row) => message(row, channel));
      return messages.sort((a, b) => Number(BigInt(b.id) - BigInt(a.id)));
    }
    case "send": {
      only(args, "channelId", "text", "replyToMessageId");
      const channel = id(args.channelId);
      const payload: Fields = {
        content: text(args.text, 2000),
        allowed_mentions: { parse: [], replied_user: false },
      };
      if (args.replyToMessageId !== undefined)
        payload.message_reference = { message_id: id(args.replyToMessageId) };
      await verifyChannel(channel);
      const sent = record(await call(`channels/${channel}/messages`, "POST", payload));
      return { id: resultId(sent) };
    }
    case "react": {
      only(args, "channelId", "messageId", "emoji", "remove");
      const channel = id(args.channelId);
      const target = id(args.messageId);
      const emoji = encodeURIComponent(reaction(args.emoji, true));
      if (args.remove !== undefined && typeof args.remove !== "boolean") invalid();
      await verifyChannel(channel);
      const result = await call(
        `channels/${channel}/messages/${target}/reactions/${emoji}/@me`,
        args.remove ? "DELETE" : "PUT",
      );
      if (result !== undefined) upstreamFailure();
      return true;
    }
    case "thread_create": {
      only(args, "channelId", "messageId", "name");
      const channel = id(args.channelId);
      const target = id(args.messageId);
      const name = text(args.name, 100);
      await verifyChannel(channel);
      const created = record(
        await call(`channels/${channel}/messages/${target}/threads`, "POST", { name }),
      );
      return { id: resultId(created) };
    }
    default:
      invalid();
  }
}
