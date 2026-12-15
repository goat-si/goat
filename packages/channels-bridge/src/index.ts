import {
  authenticateHostRequest,
  handleRevocationPush,
  handleRevocationSyncRequest,
  JwksKeyCache,
  retryPendingTerminations,
  syncRevocationFeed,
  type AuthRuntime,
} from "./auth.ts";
import { handleChannelTool } from "./channelTools.ts";
import { errorResponse, jsonResponse } from "./crypto.ts";
import { HostHub } from "./hostHub.ts";
import {
  handleBindingUnbind,
  handleDiscordOAuthCallback,
  handleDiscordOAuthInit,
  handleOAuthAck,
  handleOAuthRedeem,
  handleSlackOAuthCallback,
  handleSlackOAuthInit,
  handleTelegramDeepLinkStart,
} from "./oauth.ts";
import {
  handleDiscordOutboundSend,
  handleTelegramOutboundSend,
} from "./outbound.ts";
import {
  type Env,
  type ExecutionContextLike,
} from "./types.ts";
import { handleDiscordInteractionsWebhook } from "./discordWebhooks.ts";
import { handleSlackCommandsWebhook } from "./slackCommands.ts";
import {
  handleSlackEventsWebhook,
  handleSlackInteractionsWebhook,
  handleTelegramWebhook,
} from "./webhooks.ts";

export { HostHub };

const DEFAULT_JWKS_CACHE = new JwksKeyCache();

function defaultRuntime(): AuthRuntime {
  return {
    nowSec: () => Math.floor(Date.now() / 1000),
    fetch: (input, init) => fetch(input, init),
    jwksCache: DEFAULT_JWKS_CACHE,
  };
}

export async function handleFetch(
  request: Request,
  env: Env,
  runtimeOverride?: AuthRuntime,
  ctx?: ExecutionContextLike,
): Promise<Response> {
  const runtime = runtimeOverride ?? defaultRuntime();
  const url = new URL(request.url);
  const path = url.pathname;
  const method = request.method.toUpperCase();

  try {
    if (path === "/healthz" && method === "GET") {
      return jsonResponse({ ok: true, service: "channels-bridge" });
    }

    // Internal revocation control plane
    if (path === "/v1/internal/revocations/push" && method === "POST") {
      return await handleRevocationPush(request, env, runtime);
    }
    if (path === "/v1/internal/revocations/sync" && method === "POST") {
      return await handleRevocationSyncRequest(request, env, runtime);
    }

    // Host WebSocket bridge uplink
    if (path === "/v1/host/connect" && method === "GET") {
      const identity = await authenticateHostRequest(request, env, runtime);
      const id = env.HOST_HUB.idFromName(identity.nodeId);
      const stub = env.HOST_HUB.get(id);
      const doUrl = new URL("https://host-hub/connect");
      const headers = new Headers(request.headers);
      return await stub.fetch(
        new Request(doUrl.toString(), {
          method: "GET",
          headers,
        }),
      );
    }

    // 1-Click OAuth & Deep-Link routes
    if (path === "/v1/channels/slack/oauth/init" && method === "POST") {
      return await handleSlackOAuthInit(request, env, runtime);
    }
    if (path === "/v1/channels/slack/oauth/callback" && method === "GET") {
      return await handleSlackOAuthCallback(request, env, runtime);
    }
    if (path === "/v1/channels/discord/oauth/init" && method === "POST") {
      return await handleDiscordOAuthInit(request, env, runtime);
    }
    if (path === "/v1/channels/discord/oauth/callback" && method === "GET") {
      return await handleDiscordOAuthCallback(request, env, runtime);
    }
    if (path === "/v1/channels/oauth/redeem" && method === "POST") {
      return await handleOAuthRedeem(request, env, runtime);
    }
    if (path === "/v1/channels/oauth/ack" && method === "POST") {
      return await handleOAuthAck(request, env, runtime);
    }
    if (path === "/v1/channels/telegram/deeplink/start" && method === "POST") {
      return await handleTelegramDeepLinkStart(request, env, runtime);
    }
    if (path === "/v1/channels/bindings/unbind" && method === "POST") {
      return await handleBindingUnbind(request, env, runtime);
    }

    // Platform inbound webhooks (pre-parse cryptographic verification)
    if (path === "/v1/channels/slack/events" && method === "POST") {
      return await handleSlackEventsWebhook(request, env, runtime);
    }
    if (path === "/v1/channels/slack/commands" && method === "POST") {
      return await handleSlackCommandsWebhook(request, env, runtime, ctx);
    }
    if (path === "/v1/channels/slack/interactions" && method === "POST") {
      return await handleSlackInteractionsWebhook(request, env, runtime, ctx);
    }
    if (path === "/v1/channels/discord/interactions" && method === "POST") {
      return await handleDiscordInteractionsWebhook(request, env, runtime);
    }
    if (path === "/v1/channels/telegram/webhook" && method === "POST") {
      return await handleTelegramWebhook(request, env, runtime);
    }

    // Managed outbound REST relay (0 B file egress)
    if (path === "/v1/channels/discord/tools" && method === "POST") {
      return await handleChannelTool(request, env, runtime, "discord");
    }
    if (path === "/v1/channels/telegram/tools" && method === "POST") {
      return await handleChannelTool(request, env, runtime, "telegram");
    }
    if (path === "/v1/channels/discord/send" && method === "POST") {
      return await handleDiscordOutboundSend(request, env, runtime);
    }
    if (path === "/v1/channels/telegram/send" && method === "POST") {
      return await handleTelegramOutboundSend(request, env, runtime);
    }

    return jsonResponse({ error: "not_found", message: "Unknown bridge route" }, 404);
  } catch (err) {
    return errorResponse(err);
  }
}

export async function handleScheduled(
  env: Env,
  runtimeOverride?: AuthRuntime,
): Promise<{
  readonly synced: boolean;
  readonly ingested: number;
  readonly retried: number;
  readonly cleared: number;
}> {
  const runtime = runtimeOverride ?? defaultRuntime();
  const nowSec = runtime.nowSec();

  let synced = false;
  let ingested = 0;
  try {
    const syncRes = await syncRevocationFeed(env, runtime);
    synced = true;
    ingested = syncRes.ingested;
  } catch {
    // Feed failure leaves revocation_sync_meta.last_synced_at untouched so endpoints fail closed once stale.
    synced = false;
  }

  const retryRes = await retryPendingTerminations(env, nowSec);

  // Garbage-collect expired transient tables.
  await Promise.all([
    env.DB.prepare("DELETE FROM spent_nonces WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM pending_oauth WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM pending_deeplinks WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM telegram_bound_handoffs WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM webhook_dedup WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM pending_webhook_deliveries WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM revocations WHERE expires_at <= ?").bind(nowSec).run(),
    env.DB.prepare("DELETE FROM active_host_sessions WHERE expires_at <= ?").bind(nowSec).run(),
  ]).catch(() => undefined);

  return {
    synced,
    ingested,
    retried: retryRes.retried,
    cleared: retryRes.cleared,
  };
}

const worker = {
  async fetch(
    request: Request,
    env: Env,
    ctx?: ExecutionContextLike,
  ): Promise<Response> {
    return handleFetch(request, env, undefined, ctx);
  },

  async scheduled(
    _controller: { readonly cron?: string; readonly scheduledTime?: number },
    env: Env,
    ctx?: ExecutionContextLike,
  ): Promise<void> {
    const task = handleScheduled(env);
    if (ctx !== undefined) {
      ctx.waitUntil(task);
      return;
    }
    await task;
  },
};

export default worker;
