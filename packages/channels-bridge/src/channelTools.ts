import { authenticateHostRequest, validAccountId, type AuthRuntime } from "./auth.ts";
import { isRecord, jsonResponse, parseJsonBody } from "./crypto.ts";
import { discordId, discordTool } from "./discordTools.ts";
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
import { BridgeError, type Env } from "./types.ts";
import { lookupActiveBinding } from "./webhookDelivery.ts";

type ToolPlatform = "discord" | "telegram";

export async function handleChannelTool(
  request: Request,
  env: Env,
  runtime: AuthRuntime,
  platform: ToolPlatform,
): Promise<Response> {
  const identity = await authenticateHostRequest(request, env, runtime);
  const contentType = request.headers.get("content-type")?.split(";")[0]?.trim().toLowerCase();
  if (contentType !== "application/json") {
    throw new BridgeError(415, "invalid_content_type", "Channel tools require JSON");
  }
  const body = await parseJsonBody<unknown>(request, 64 * 1024);
  if (!isRecord(body)) invalid();
  only(body, "operation", "args", "connectionId", "externalScopeId");
  const { operation, args, connectionId, externalScopeId: scope } = body;
  if (
    typeof operation !== "string" ||
    !isRecord(args) ||
    typeof connectionId !== "string" ||
    !validAccountId(connectionId) ||
    typeof scope !== "string"
  )
    invalid();
  // Telegram webhook bindings use String(chat.id), including the minus sign for groups.
  // Neither managed_bot:<id> nor Discord user:<id> is a tool scope.
  if (
    platform === "discord"
      ? !discordId(scope)
      : !/^-?[1-9]\d{0,15}$/.test(scope) || !Number.isSafeInteger(Number(scope))
  )
    invalid();

  const binding = await lookupActiveBinding(env.DB, platform, scope);
  // Match choose_oauth_conn_id on the host. A one-click placeholder is never a wildcard.
  const sentinel = platform === "discord" ? "discord-oauth" : "telegram-managed";
  const expected =
    binding?.connection_id === sentinel ? `${platform}-${scope}` : binding?.connection_id;
  if (
    !binding ||
    binding.account_id !== identity.accountId ||
    binding.host_node_id !== identity.nodeId ||
    expected !== connectionId
  ) {
    throw new BridgeError(403, "scope_not_owned", "No matching active channel binding");
  }
  if (operation === "verify") {
    only(args);
    return jsonResponse({ result: true });
  }

  const token = (platform === "discord" ? env.DISCORD_BOT_TOKEN : env.TELEGRAM_BOT_TOKEN)?.trim();
  if (!token) throw new BridgeError(503, "channel_unconfigured", "Channel provider is unavailable");
  const result =
    platform === "discord"
      ? await discordTool(runtime, token, scope, operation, args)
      : await telegramTool(runtime, token, scope, operation, args);
  const output = JSON.stringify(result);
  if (output.includes(token) || output.includes(encodeURIComponent(token))) upstreamFailure();
  return jsonResponse({ result });
}

function messageId(value: unknown): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value <= 0) invalid();
  return value;
}

async function telegramTool(
  runtime: AuthRuntime,
  token: string,
  chat: string,
  operation: string,
  args: Fields,
) {
  async function call(
    method:
      | "getChat"
      | "getChatAdministrators"
      | "getChatMemberCount"
      | "sendMessage"
      | "setMessageReaction",
    params: Fields = {},
  ): Promise<unknown> {
    const response = record(
      await fetchToolResult(
        runtime,
        `https://api.telegram.org/bot${encodeURIComponent(token)}/${method}`,
        {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ ...params, chat_id: chat }),
        },
      ),
    );
    if (response.ok !== true) upstreamFailure();
    return response.result;
  }

  switch (operation) {
    case "chat_info": {
      only(args);
      const info = record(await call("getChat"));
      if (info.id !== Number(chat)) upstreamFailure();
      return project(info, "id", "type", "title", "username", "first_name", "last_name");
    }
    case "administrators":
      only(args);
      return rows(await call("getChatAdministrators")).map((admin) => ({
        ...project(admin, "status"),
        user: project(record(admin.user), "id", "username", "first_name", "last_name", "is_bot"),
      }));
    case "members_count": {
      only(args);
      const count = await call("getChatMemberCount");
      if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 0) upstreamFailure();
      return count;
    }
    case "send": {
      only(args, "text", "messageThreadId", "replyToMessageId");
      const params: Fields = { text: text(args.text, 4096) };
      if (args.messageThreadId !== undefined)
        params.message_thread_id = messageId(args.messageThreadId);
      if (args.replyToMessageId !== undefined)
        params.reply_parameters = { message_id: messageId(args.replyToMessageId) };
      const sent = record(await call("sendMessage", params));
      if (
        typeof sent.message_id !== "number" ||
        !Number.isSafeInteger(sent.message_id) ||
        sent.message_id <= 0
      )
        upstreamFailure();
      return { message_id: sent.message_id };
    }
    case "react": {
      only(args, "messageId", "emoji", "remove");
      if (args.remove !== undefined && typeof args.remove !== "boolean") invalid();
      const emoji = reaction(args.emoji, false);
      const result = await call("setMessageReaction", {
        message_id: messageId(args.messageId),
        reaction: args.remove ? [] : [{ type: "emoji", emoji }],
      });
      if (result !== true) upstreamFailure();
      return true;
    }
    default:
      invalid();
  }
}
