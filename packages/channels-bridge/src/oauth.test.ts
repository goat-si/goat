import { describe, expect, it } from "vitest";
import { sha256Base64Url } from "./crypto.ts";
import { handleFetch } from "./index.ts";
import { registerDiscordGlobalCommands } from "./discordCommands.ts";
import { claimChannelBinding, validateCallbackTarget } from "./oauth.ts";
import { CUSTOM_SCHEME_ALLOWLIST } from "./oauthState.ts";
import { createBridgeTestContext } from "./testing/harness.ts";

// The package compiles with `types: []`, so Node built-ins are loaded untyped.
interface NodeFs {
  readFileSync(path: URL, encoding: "utf8"): string;
}

async function loadFs(): Promise<NodeFs> {
  return (await import("node:fs" as string)) as NodeFs;
}

function parseRustConnectorMobileSchemes(source: string): string[] {
  const match =
    /pub\s+const\s+CONNECTOR_MOBILE_SCHEMES\s*:\s*\[&str;\s*(\d+)\]\s*=\s*\[([\s\S]*?)\];/.exec(
      source,
    );
  const lenText = match?.[1];
  const body = match?.[2];
  if (lenText === undefined || body === undefined) {
    throw new Error(
      "Could not find CONNECTOR_MOBILE_SCHEMES in crates/goat2-contracts/src/connector.rs",
    );
  }
  const declaredLen = Number.parseInt(lenText, 10);
  const entries: string[] = [];
  for (const m of body.matchAll(/"([^"]+)"/g)) {
    const scheme = m[1];
    if (scheme !== undefined) {
      entries.push(scheme);
    }
  }
  if (entries.length !== declaredLen || entries.length === 0) {
    throw new Error(
      `Expected ${declaredLen} entries in CONNECTOR_MOBILE_SCHEMES, parsed ${entries.length}`,
    );
  }
  return entries;
}

describe("1-Click OAuth, callback allowlist, provider-verified ownership & anti-replay", () => {
  it("enforces strict callback destination allowlist and rejects open redirects", () => {
    const allowed = [
      "http://127.0.0.1:41234/api/channels/oauth/callback",
      "http://[::1]:1024/api/channels/oauth/callback",
      "http://127.0.0.1:65535/api/channels/oauth/callback",
      "goat2://oauth/callback",
      "goat2-dev://oauth/callback",
      "goat2-preview://oauth/callback",
      "goat2-native://oauth/callback",
      "goat2-native-dev://oauth/callback",
      "https://app.trygoat.ai/",
      "https://nightly.app.trygoat.ai/",
      "manual",
    ];
    for (const target of allowed) {
      expect(() => validateCallbackTarget(target), target).not.toThrow();
    }

    const rejected = [
      "https://evil.example/callback",
      "http://localhost:41234/api/channels/oauth/callback",
      "http://127.0.0.1:80/api/channels/oauth/callback",
      "http://127.0.0.1:1023/api/channels/oauth/callback",
      "http://127.0.0.1:41234/other/path",
      "http://user:pass@127.0.0.1:41234/api/channels/oauth/callback",
      "http://127.0.0.1:41234/api/channels/oauth/callback?extra=1",
      "http://127.0.0.1:41234/api/channels/oauth/callback#frag",
      "https://app.trygoat.ai/evil",
      "goat://oauth/callback",
      "goat2://oauth/callback?evil=1",
      "goat2-native-evil://oauth/callback",
      "goat2-nativedev://oauth/callback",
      "goat2-native.dev://oauth/callback",
      "GOAT2-NATIVE://oauth/callback",
      "GOAT2-NATIVE-DEV://oauth/callback",
      "goat2-native://oauth:8080/callback",
      "goat2-native-dev://oauth:8080/callback",
      "goat2-native://oauth/callback?x=1",
      "goat2-native-dev://oauth/callback?x=1",
      "goat2-native://user@oauth/callback",
      "goat2-native://user:pass@oauth/callback",
      "goat2-native://oauth/callback#frag",
      "goat2-native://oauth/other",
      "goat2-native://oauth/callback/",
      "goat2-native://other/callback",
      "goat2-native://",
      "goat2-native-dev://oauth/other",
      "javascript:alert(1)",
    ];
    for (const target of rejected) {
      expect(() => validateCallbackTarget(target), target).toThrow();
    }
  });

  it("keeps CUSTOM_SCHEME_ALLOWLIST in exact parity with Rust CONNECTOR_MOBILE_SCHEMES", async () => {
    const fs = await loadFs();
    const rustSource = fs.readFileSync(
      new URL("../../../crates/goat2-contracts/src/connector.rs", import.meta.url),
      "utf8",
    );
    const rustSchemes = parseRustConnectorMobileSchemes(rustSource);
    const expectedAllowlist = rustSchemes.map((scheme) => `${scheme}://oauth/callback`);

    expect([...CUSTOM_SCHEME_ALLOWLIST]).toEqual(expectedAllowlist);
    expect(CUSTOM_SCHEME_ALLOWLIST.has("goat://oauth/callback")).toBe(false);
    for (const target of expectedAllowlist) {
      expect(validateCallbackTarget(target)).toEqual({ kind: "custom_scheme", raw: target });
    }
  });

  it("rejects duplicate query params and client-supplied externalScopeId/teamId/guildId/chatId", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken();

    // Client attempts to supply arbitrary teamId / guildId / chatId
    for (const [path, badBody] of [
      ["/v1/channels/slack/oauth/init", { connectionId: "s1", hostState: "0123456789abcdef", callbackTarget: "manual", teamId: "T_SPOOF" }],
      ["/v1/channels/discord/oauth/init", { connectionId: "d1", hostState: "0123456789abcdef", callbackTarget: "manual", guildId: "G_SPOOF" }],
      ["/v1/channels/telegram/deeplink/start", { connectionId: "t1", chatId: "123456" }],
    ] as const) {
      const res = await handleFetch(
        new Request(`https://channels.trygoat.ai${path}`, {
          method: "POST",
          headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
          body: JSON.stringify(badBody),
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(res.status, path).toBe(400);
      expect((await res.json() as { error: string }).error).toBe("client_scope_forbidden");
    }

    // Duplicate query parameters rejected on callbacks & start routes
    const dupSlack = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/oauth/callback?state=a&state=b&code=123"),
      ctx.env,
      ctx.runtime,
    );
    expect(dupSlack.status).toBe(400);
    expect((await dupSlack.json() as { error: string }).error).toBe("duplicate_query_param");

    const dupDiscord = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/oauth/callback?code=a&code=b&state=xyz"),
      ctx.env,
      ctx.runtime,
    );
    expect(dupDiscord.status).toBe(400);
    expect((await dupDiscord.json() as { error: string }).error).toBe("duplicate_query_param");
  });

  it.each(["slack-acme", "slack-oauth"])("completes Slack OAuth v2 flow for %s, hands xoxb- once with 0 tokens at rest, and rejects state/handoff replay (409)", async (connectionId) => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_slack", sub: "acct_slack", nodeId: "node_s1" });
    const hostState = "host-state-random-256bit-value-0001";

    ctx.setFetchMock(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://slack.com/api/oauth.v2.access") {
        return new Response(
          JSON.stringify({
            ok: true,
            access_token: "xoxb-workspace-secret-token-999",
            refresh_token: "xoxe-1-refresh-token-888",
            bot_user_id: "U_BOT_1",
            authed_user: { id: "U_INSTALLER_1", access_token: "xoxp-never-forward" },
            scope: "chat:write,files:read",
            team: { id: "T_VERIFIED_1", name: "Acme Workspace" },
          }),
          { status: 200 },
        );
      }
      return new Response("", { status: 418 });
    });

    const initRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/oauth/init", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({
          connectionId,
          hostState,
          callbackTarget: "http://127.0.0.1:45555/api/channels/oauth/callback",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(initRes.status).toBe(200);
    const { authorizeUrl } = (await initRes.json()) as { authorizeUrl: string };
    const authParsed = new URL(authorizeUrl);
    const scopes = (authParsed.searchParams.get("scope") ?? "").split(",");
    expect(scopes).toEqual(expect.arrayContaining(["channels:join", "users:read.email", "files:write", "reactions:write"]));
    expect(authParsed.searchParams.has("user_scope")).toBe(false);
    expect(scopes).toContain("commands");
    const outerState = authParsed.searchParams.get("state") ?? "";
    expect(outerState.length).toBeGreaterThan(20);

    // Callback derives team_id solely from oauth.v2.access and redirects to loopback callback
    const cbRes = await handleFetch(
      new Request(
        `https://channels.trygoat.ai/v1/channels/slack/oauth/callback?code=slack-auth-code&state=${encodeURIComponent(outerState)}`,
      ),
      ctx.env,
      ctx.runtime,
    );
    expect(cbRes.status).toBe(302);
    const location = cbRes.headers.get("location") ?? "";
    expect(location.startsWith("http://127.0.0.1:45555/api/channels/oauth/callback?")).toBe(true);
    const handoffCode = new URL(location).searchParams.get("handoff") ?? "";
    expect(handoffCode.length).toBeGreaterThan(16);

    // Replaying OAuth callback state -> 409 state_replayed
    const replayCb = await handleFetch(
      new Request(
        `https://channels.trygoat.ai/v1/channels/slack/oauth/callback?code=slack-auth-code&state=${encodeURIComponent(outerState)}`,
      ),
      ctx.env,
      ctx.runtime,
    );
    expect(replayCb.status).toBe(409);
    expect((await replayCb.json() as { error: string }).error).toBe("state_replayed");

    // Redeem is idempotent for the owning host until explicit /ack (survives dropped HTTP response / pre-commit crash)
    const redeemRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(redeemRes.status).toBe(200);
    const redeemed = (await redeemRes.json()) as {
      ok: boolean;
      handoff: {
        connectionId: string;
        botToken: string;
        refreshToken: string;
        teamId: string;
        authedUserId?: string;
        bindingVersion: number;
      };
    };
    expect(redeemed.handoff.teamId).toBe("T_VERIFIED_1");
    expect(redeemed.handoff.connectionId).toBe(connectionId === "slack-oauth" ? "slack-T_VERIFIED_1" : connectionId);
    expect(redeemed.handoff.authedUserId).toBe("U_INSTALLER_1");
    expect(JSON.stringify(redeemed.handoff)).not.toContain("xoxp-never-forward");
    expect(redeemed.handoff.botToken).toBe("xoxb-workspace-secret-token-999");
    expect(redeemed.handoff.refreshToken).toBe("xoxe-1-refresh-token-888");
    expect(redeemed.handoff.bindingVersion).toBe(1);

    // Simulated dropped response before local durable write -> same owning host can replay redeem cleanly
    const retryBeforeAck = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(retryBeforeAck.status).toBe(200);

    // ACK without hostState -> 400; ACK with wrong hostState -> 403
    const badAckNoState = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/ack", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "slack", handoffCode }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(badAckNoState.status).toBe(400);

    // Explicit host ACK after local AES-256-GCM seal purges handoff from D1 and marks spent
    const ackRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/ack", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "slack", handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(ackRes.status).toBe(200);

    // Idempotent ACK retry (simulating dropped ACK HTTP response) -> 200
    const ackRetry = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/ack", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "slack", handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(ackRetry.status).toBe(200);

    // 0 workspace tokens remain at rest in bridge D1!
    expect(ctx.db.pendingOAuth.size).toBe(0);

    // Replaying handoff code after ACK -> 409 handoff_replayed
    const replayRedeem = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(replayRedeem.status).toBe(409);
    expect((await replayRedeem.json() as { error: string }).error).toBe("handoff_replayed");
  });

  it("completes Discord OAuth2 with PKCE S256, derives guild_id solely from token response, and never leaks managed bot token", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_disc", sub: "acct_disc", nodeId: "node_d1" });
    const hostState = "discord-host-state-256bit-value-0002";

    let capturedChallenge = "";
    let capturedVerifier = "";
    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://discord.com/api/v10/oauth2/token") {
        const params = new URLSearchParams(String(init?.body ?? ""));
        capturedVerifier = params.get("code_verifier") ?? "";
        return new Response(
          JSON.stringify({
            access_token: "discord-oauth-user-token-never-forwarded",
            token_type: "Bearer",
            guild: { id: "G_VERIFIED_999", name: "GOAT Guild" },
          }),
          { status: 200 },
        );
      }
      return new Response("", { status: 418 });
    });

    const initRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/oauth/init", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({
          connectionId: "discord-main",
          hostState,
          callbackTarget: "manual",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(initRes.status).toBe(200);
    const { authorizeUrl } = (await initRes.json()) as { authorizeUrl: string };
    const authUrlObj = new URL(authorizeUrl);
    capturedChallenge = authUrlObj.searchParams.get("code_challenge") ?? "";
    expect(authUrlObj.searchParams.get("code_challenge_method")).toBe("S256");
    const outerState = authUrlObj.searchParams.get("state") ?? "";

    // Even if attacker appends ?guild_id=G_SPOOFED to callback URL, bridge uses resp.guild.id ONLY!
    const cbRes = await handleFetch(
      new Request(
        `https://channels.trygoat.ai/v1/channels/discord/oauth/callback?code=disc-code&guild_id=G_SPOOFED&state=${encodeURIComponent(outerState)}`,
      ),
      ctx.env,
      ctx.runtime,
    );
    expect(cbRes.status).toBe(200);
    expect(cbRes.headers.get("content-security-policy")).toContain("default-src 'none'");
    expect(cbRes.headers.get("cache-control")).toBe("no-store");
    expect(cbRes.headers.get("referrer-policy")).toBe("no-referrer");

    // Verify PKCE S256 math matches!
    expect(await sha256Base64Url(capturedVerifier)).toBe(capturedChallenge);

    const html = await cbRes.text();
    const codeMatch = /<code>([^<]+)<\/code>/.exec(html);
    const handoffCode = codeMatch?.[1] ?? "";
    expect(handoffCode.length).toBeGreaterThan(16);

    const redeemRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(redeemRes.status).toBe(200);
    const bodyText = await redeemRes.text();
    expect(bodyText).toContain("G_VERIFIED_999");
    expect(bodyText).not.toContain("G_SPOOFED");
    expect(bodyText).not.toContain(ctx.env.DISCORD_BOT_TOKEN ?? "");
    expect(bodyText).not.toContain("discord-oauth-user-token");
  });

  it("enforces cross-account 409 conflict, concurrent claim race safety, and owner-verified unbind/re-claim", async () => {
    const ctx = await createBridgeTestContext();

    // Concurrent race between acct_1 and acct_2 claiming same guild
    const [r1, r2] = await Promise.allSettled([
      claimChannelBinding(ctx.db, "discord", "G_RACE", "acct_1", "node_1", "c1", ctx.nowSec),
      claimChannelBinding(ctx.db, "discord", "G_RACE", "acct_2", "node_2", "c2", ctx.nowSec),
    ]);
    const fulfilled = [r1, r2].filter((r) => r.status === "fulfilled");
    const rejected = [r1, r2].filter((r) => r.status === "rejected");
    expect(fulfilled.length).toBe(1);
    expect(rejected.length).toBe(1);

    // Same-account re-authorize increments version
    const reauth = await claimChannelBinding(ctx.db, "discord", "G_RACE", "acct_1", "node_1", "c1", ctx.nowSec + 10);
    expect(reauth.version).toBe(2);

    // Non-owner cannot unbind
    const tokOther = await ctx.mintHostToken({ accountId: "acct_2", sub: "acct_2", nodeId: "node_2" });
    const badUnbind = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/bindings/unbind", {
        method: "POST",
        headers: { authorization: `Bearer ${tokOther}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "discord", externalScopeId: "G_RACE" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(badUnbind.status).toBe(404);

    // Owner unbinds cleanly -> another account can now claim without deadlock
    const tokOwner = await ctx.mintHostToken({ accountId: "acct_1", sub: "acct_1", nodeId: "node_1" });
    const okUnbind = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/bindings/unbind", {
        method: "POST",
        headers: { authorization: `Bearer ${tokOwner}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "discord", externalScopeId: "G_RACE" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(okUnbind.status).toBe(200);

    const reclaimed = await claimChannelBinding(ctx.db, "discord", "G_RACE", "acct_2", "node_2", "c2", ctx.nowSec + 20);
    expect(reclaimed.version).toBe(4);
  });

  it("generates Telegram signed base64url deep-link nonce <= 64 chars", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken();
    const res = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-main", botId: "main" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(res.status).toBe(200);
    const json = (await res.json()) as { deepLinkUrl: string; nonce: string };
    expect(json.nonce.length).toBeLessThanOrEqual(64);
    expect(/^[A-Za-z0-9_-]+$/.test(json.nonce)).toBe(true);
    expect(json.deepLinkUrl).toBe(`https://t.me/Goat2Bot?start=${json.nonce}`);
  });

  it("delivers telegram_deeplink_bound and redeems verified Telegram deep-link once for owning host, rejecting wrong host (403) and forged/replayed handoffs (404/409)", async () => {
    const ctx = await createBridgeTestContext();
    const ownerTok = await ctx.mintHostToken({
      accountId: "acct_tg_owner",
      sub: "acct_tg_owner",
      nodeId: "node_tg_owner",
    });
    const wrongNodeTok = await ctx.mintHostToken({
      accountId: "acct_tg_owner",
      sub: "acct_tg_owner",
      nodeId: "node_tg_other",
    });
    const wrongAcctTok = await ctx.mintHostToken({
      accountId: "acct_tg_other",
      sub: "acct_tg_other",
      nodeId: "node_tg_owner",
    });
    const secretToken = ctx.env.TELEGRAM_WEBHOOK_SECRET ?? "";

    // Connect owning host WS so it receives telegram_deeplink_bound immediately.
    const connectRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${ownerTok}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(connectRes.status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_tg_owner")?.[0];

    // 1. Start deep-link
    const startRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-verified", botId: "main" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(startRes.status).toBe(200);
    const { nonce } = (await startRes.json()) as { nonce: string };

    // 2. Verified Telegram webhook delivers /start <nonce>
    const webhookRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/webhook", {
        method: "POST",
        headers: { "x-telegram-bot-api-secret-token": secretToken },
        body: JSON.stringify({
          update_id: 5001,
          message: {
            message_id: 42,
            chat: { id: 123456789, type: "private", first_name: "Jun", last_name: "Kim" },
            from: { id: 999888777, username: "junkim" },
            text: `/start ${nonce}`,
          },
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(webhookRes.status).toBe(200);

    // Host DO received telegram_deeplink_bound with verified metadata and handoffCode.
    const boundFrame = ws?.receivedFrames.find((f) => f.type === "telegram_deeplink_bound");
    expect(boundFrame).toBeDefined();
    let handoffCode = "";
    if (boundFrame?.type === "telegram_deeplink_bound") {
      expect(boundFrame.nonce).toBe(nonce);
      expect(boundFrame.chatId).toBe("123456789");
      expect(boundFrame.telegramUserId).toBe("999888777");
      expect(boundFrame.chatTitle).toBe("Jun Kim");
      expect(boundFrame.botUsername).toBe("Goat2Bot");
      expect(boundFrame.handoffCode.length).toBeGreaterThan(16);
      handoffCode = boundFrame.handoffCode;
    }

    // 3. Forged handoffCode -> 404 handoff_not_found
    const forgedRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "telegram", handoffCode: "forged-handoff-code-12345" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(forgedRes.status).toBe(404);
    expect((await forgedRes.json() as { error: string }).error).toBe("handoff_not_found");

    // 4. Attempting to smuggle client-supplied chatId / externalUserId -> 400 client_scope_forbidden
    const smuggleRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({
          platform: "telegram",
          handoffCode,
          chatId: "999999",
          externalUserId: "evil_user",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(smuggleRes.status).toBe(400);
    expect((await smuggleRes.json() as { error: string }).error).toBe("client_scope_forbidden");

    // 5. Wrong host nodeId or wrong accountId -> 403 handoff_owner_mismatch (does NOT consume handoff)
    for (const badTok of [wrongNodeTok, wrongAcctTok]) {
      const wrongRes = await handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
          method: "POST",
          headers: { authorization: `Bearer ${badTok}`, "content-type": "application/json" },
          body: JSON.stringify({ platform: "telegram", handoffCode }),
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(wrongRes.status).toBe(403);
      expect((await wrongRes.json() as { error: string }).error).toBe("handoff_owner_mismatch");
    }

    // 6. Owning host redeems once -> 200 with provider-verified fields only (ZERO bot token)
    const okRedeem = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "telegram", handoffCode, nonce }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(okRedeem.status).toBe(200);
    const redeemText = await okRedeem.text();
    expect(redeemText).not.toContain(ctx.env.TELEGRAM_BOT_TOKEN ?? "");
    const redeemed = JSON.parse(redeemText) as {
      ok: boolean;
      handoff: {
        platform: string;
        connectionId: string;
        chatId: string;
        telegramUserId: string;
        chatTitle: string;
        botUsername: string;
      };
    };
    expect(redeemed.ok).toBe(true);
    expect(redeemed.handoff.platform).toBe("telegram");
    expect(redeemed.handoff.connectionId).toBe("tg-verified");
    expect(redeemed.handoff.chatId).toBe("123456789");
    expect(redeemed.handoff.telegramUserId).toBe("999888777");
    expect(redeemed.handoff.chatTitle).toBe("Jun Kim");
    expect(redeemed.handoff.botUsername).toBe("Goat2Bot");

    // 6b. Simulated interruption after redeem and before local commit -> same owning host retries idempotently
    const retryTgRedeem = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "telegram", handoffCode, nonce }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(retryTgRedeem.status).toBe(200);

    // 6c. Explicit ACK after local commit purges telegram_bound_handoffs and marks spent
    const ackTgRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/ack", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "telegram", handoffCode, nonce }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(ackTgRes.status).toBe(200);
    expect(ctx.db.telegramBoundHandoffs.size).toBe(0);

    // 7. Replaying consumed handoff after ACK -> 409 handoff_replayed
    const replayRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${ownerTok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "telegram", handoffCode }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(replayRes.status).toBe(409);
    expect((await replayRes.json() as { error: string }).error).toBe("handoff_replayed");
  });
});

describe("OAuth callback state checks before provider errors (#5554) and the state_ref contract (#5583)", () => {
  async function init(platform: "slack" | "discord", callbackTarget: string) {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: `acct_${platform}_err`, sub: `acct_${platform}_err`, nodeId: `node_${platform}_err` });
    let tokenCalls = 0;
    ctx.setFetchMock(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://slack.com/api/oauth.v2.access") {
        tokenCalls += 1;
        return new Response(
          JSON.stringify({ ok: true, access_token: "xoxb-err-test", bot_user_id: "U_B", scope: "chat:write", team: { id: "T_ERR", name: "Err" } }),
          { status: 200 },
        );
      }
      if (url === "https://discord.com/api/v10/oauth2/token") {
        tokenCalls += 1;
        return new Response(JSON.stringify({ access_token: "never-forwarded", guild: { id: "G_ERR", name: "Err Guild" } }), { status: 200 });
      }
      return new Response("", { status: 418 });
    });
    const initRes = await handleFetch(
      new Request(`https://channels.trygoat.ai/v1/channels/${platform}/oauth/init`, {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: `${platform}-err`, hostState: `${platform}-host-state-0123456789abcdef`, callbackTarget }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(initRes.status).toBe(200);
    const body = (await initRes.json()) as { authorizeUrl: string; stateJti: string };
    const outerState = new URL(body.authorizeUrl).searchParams.get("state") ?? "";
    const callback = (query: string) =>
      handleFetch(new Request(`https://channels.trygoat.ai/v1/channels/${platform}/oauth/callback?${query}`), ctx.env, ctx.runtime);
    return { outerState, stateJti: body.stateJti, callback, tokenCalls: () => tokenCalls };
  }

  for (const platform of ["slack", "discord"] as const) {
    it(`${platform}: a provider error with a forged or missing state is a state failure, not a cancellation`, async () => {
      const { outerState, callback, tokenCalls } = await init(platform, "http://127.0.0.1:45555/api/channels/oauth/callback");

      const forged = await callback("error=access_denied&state=qa-wrong-state");
      expect(forged.status).toBe(400);
      expect(((await forged.json()) as { error: string }).error).toBe("invalid_state");

      const tampered = await callback(`error=access_denied&state=${encodeURIComponent(`${outerState.split(".")[0]}.AAAA`)}`);
      expect(((await tampered.json()) as { error: string }).error).toBe("invalid_state");

      const missing = await callback("error=access_denied");
      expect(missing.status).toBe(400);
      expect(((await missing.json()) as { error: string }).error).toBe("missing_oauth_params");

      // A verified state with a provider error is the real cancellation, and it does not spend the transaction.
      const denied = await callback(`error=access_denied&state=${encodeURIComponent(outerState)}`);
      expect(denied.status).toBe(400);
      expect(((await denied.json()) as { error: string }).error).toBe("oauth_denied");
      expect(tokenCalls(), "no provider call happens on any error").toBe(0);

      const completed = await callback(`code=provider-code&state=${encodeURIComponent(outerState)}`);
      expect(completed.status).toBe(302);
    });
  }

  it("redirects loopback and hosted targets with state_ref equal to the init response's stateJti", async () => {
    for (const target of ["http://127.0.0.1:45555/api/channels/oauth/callback", "https://nightly.app.trygoat.ai/"]) {
      const { outerState, stateJti, callback } = await init("slack", target);
      expect(stateJti.length).toBeGreaterThanOrEqual(16);
      const res = await callback(`code=provider-code&state=${encodeURIComponent(outerState)}`);
      expect(res.status).toBe(302);
      const location = new URL(res.headers.get("location") ?? "");
      const params = target.startsWith("https://") ? new URLSearchParams(location.hash.slice(1)) : location.searchParams;
      expect(params.get("state_ref")).toBe(stateJti);
      expect(params.has("state"), "the raw host state never appears in a browser-visible URL").toBe(false);
    }
  });

  it("requests Discord identify scope, integration_type=0, and full managed bot permissions (incl. ADD_REACTIONS + SEND_MESSAGES_IN_THREADS), fetches @me without leaking access_token, binds DM user scope, registers guild slash commands, and cascades DM unbind", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_disc_full", sub: "acct_disc_full", nodeId: "node_df1" });
    const hostState = "discord-host-state-256bit-full-0001";

    let capturedMeAuth = "";
    let registeredGuildUrl = "";
    let registeredCommandsBody: unknown = null;

    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://discord.com/api/v10/oauth2/token") {
        return new Response(
          JSON.stringify({
            access_token: "discord-user-secret-access-token",
            token_type: "Bearer",
            scope: "bot applications.commands identify",
            guild: { id: "G_FULL_1", name: "Opencodex Guild" },
          }),
          { status: 200 },
        );
      }
      if (url === "https://discord.com/api/v10/users/@me") {
        const authorization = new Headers(init?.headers).get("authorization");
        if (authorization === `Bot ${ctx.env.DISCORD_BOT_TOKEN}` && init?.redirect === "manual") {
          return Response.json({ id: ctx.env.DISCORD_CLIENT_ID, username: "goat_bot", bot: true });
        }
        capturedMeAuth = authorization ?? "";
        return new Response(
          JSON.stringify({ id: "U_INSTALLER_42", username: "jun_dev", global_name: "Jun" }),
          { status: 200 },
        );
      }
      if (url === "https://discord.com/api/v10/applications/discord-client-id-123/guilds/G_FULL_1/commands") {
        registeredGuildUrl = url;
        registeredCommandsBody = JSON.parse(String(init?.body ?? "[]"));
        return new Response(JSON.stringify([]), { status: 200 });
      }
      return new Response("", { status: 418 });
    });

    const initRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/discord/oauth/init", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({
          connectionId: "discord-oauth",
          hostState,
          callbackTarget: "manual",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(initRes.status).toBe(200);
    const { authorizeUrl } = (await initRes.json()) as { authorizeUrl: string };
    const authUrlObj = new URL(authorizeUrl);
    expect(authUrlObj.searchParams.get("scope")).toBe("bot applications.commands identify");
    expect(authUrlObj.searchParams.get("integration_type")).toBe("0");

    const perms = BigInt(authUrlObj.searchParams.get("permissions") ?? "0");
    expect((perms & (1n << 6n)) !== 0n, "ADD_REACTIONS bit 6").toBe(true);
    expect((perms & (1n << 10n)) !== 0n, "VIEW_CHANNEL bit 10").toBe(true);
    expect((perms & (1n << 11n)) !== 0n, "SEND_MESSAGES bit 11").toBe(true);
    expect((perms & (1n << 16n)) !== 0n, "READ_MESSAGE_HISTORY bit 16").toBe(true);
    expect((perms & (1n << 38n)) !== 0n, "SEND_MESSAGES_IN_THREADS bit 38").toBe(true);
    expect(perms.toString()).toBe("274877975616");

    const outerState = authUrlObj.searchParams.get("state") ?? "";
    const cbRes = await handleFetch(
      new Request(
        `https://channels.trygoat.ai/v1/channels/discord/oauth/callback?code=disc-code-2&state=${encodeURIComponent(outerState)}`,
      ),
      ctx.env,
      ctx.runtime,
    );
    expect(cbRes.status).toBe(200);
    expect(capturedMeAuth).toBe("Bearer discord-user-secret-access-token");
    expect(registeredGuildUrl).toBe(
      "https://discord.com/api/v10/applications/discord-client-id-123/guilds/G_FULL_1/commands",
    );
    expect(Array.isArray(registeredCommandsBody)).toBe(true);
    const cmdNames = (registeredCommandsBody as Array<{ name: string }>).map((c) => c.name);
    expect(cmdNames).toEqual(["goat", "new", "link"]);

    // Verify DM user binding was also recorded for U_INSTALLER_42
    expect(ctx.db.channelBindings.get("discord\u0000user:U_INSTALLER_42")?.status).toBe("active");
    expect(ctx.db.channelBindings.get("discord\u0000user:U_INSTALLER_42")?.host_node_id).toBe("node_df1");

    const html = await cbRes.text();
    const handoffCode = /<code>([^<]+)<\/code>/.exec(html)?.[1] ?? "";
    const redeemRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/oauth/redeem", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "discord", handoffCode, hostState }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(redeemRes.status).toBe(200);
    const redeemText = await redeemRes.text();
    expect(redeemText).not.toContain("discord-user-secret-access-token");
    expect(redeemText).not.toContain(ctx.env.DISCORD_BOT_TOKEN ?? "NEVER");
    const redeemJson = JSON.parse(redeemText) as {
      handoff: { authedUserId?: string; authedUsername?: string; commandsRegistered?: boolean; botHandle?: string };
    };
    expect(redeemJson.handoff.botHandle).toBe("goat_bot");
    expect(redeemJson.handoff.authedUserId).toBe("U_INSTALLER_42");
    expect(redeemJson.handoff.authedUsername).toBe("Jun");
    expect(redeemJson.handoff.commandsRegistered).toBe(true);

    // Unbinding the sole guild binding cascades revocation to user:U_INSTALLER_42
    const unbindRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/bindings/unbind", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "discord", externalScopeId: "G_FULL_1" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(unbindRes.status).toBe(200);
    expect(ctx.db.channelBindings.get("discord\u0000G_FULL_1")?.status).toBe("revoked");
    expect(ctx.db.channelBindings.get("discord\u0000user:U_INSTALLER_42")?.status).toBe("revoked");
  });

  it("registers global BOT_DM Discord commands strictly with integration_types=[0] and contexts=[1] (no guild overlap, no dm_permission)", async () => {
    const ctx = await createBridgeTestContext();
    let capturedUrl = "";
    let capturedBody: Array<Record<string, unknown>> = [];
    ctx.setFetchMock(async (input, init) => {
      capturedUrl = typeof input === "string" ? input : input.toString();
      capturedBody = JSON.parse(String(init?.body ?? "[]")) as Array<Record<string, unknown>>;
      return new Response(JSON.stringify(capturedBody), { status: 200 });
    });

    const res = await registerDiscordGlobalCommands(ctx.env, ctx.runtime);
    expect(res.ok).toBe(true);
    expect(capturedUrl).toBe("https://discord.com/api/v10/applications/discord-client-id-123/commands");
    expect(capturedBody.map((c) => c["name"])).toEqual(["goat", "new", "link"]);
    for (const cmd of capturedBody) {
      expect(cmd["integration_types"]).toEqual([0]);
      expect(cmd["contexts"]).toEqual([1]);
      expect("dm_permission" in cmd).toBe(false);
    }
  });

  it("rolls back guild revocation atomically if DM cascade fails, then succeeds cleanly on retry", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_atom", sub: "acct_atom", nodeId: "node_atom" });
    await claimChannelBinding(ctx.db, "discord", "G_ATOM_1", "acct_atom", "node_atom", "discord-oauth", ctx.nowSec);
    await claimChannelBinding(ctx.db, "discord", "user:U_ATOM_1", "acct_atom", "node_atom", "discord-oauth", ctx.nowSec);

    ctx.db.failQueryPredicate = (sql) => sql.includes("LIKE 'user:%'");
    const firstRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/bindings/unbind", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "discord", externalScopeId: "G_ATOM_1" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(firstRes.status).toBe(500);
    // Atomic rollback: guild binding must remain active so retry can succeed cleanly.
    expect(ctx.db.channelBindings.get("discord\u0000G_ATOM_1")?.status).toBe("active");
    expect(ctx.db.channelBindings.get("discord\u0000user:U_ATOM_1")?.status).toBe("active");

    ctx.db.failQueryPredicate = undefined;
    const retryRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/bindings/unbind", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ platform: "discord", externalScopeId: "G_ATOM_1" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(retryRes.status).toBe(200);
    expect(ctx.db.channelBindings.get("discord\u0000G_ATOM_1")?.status).toBe("revoked");
    expect(ctx.db.channelBindings.get("discord\u0000user:U_ATOM_1")?.status).toBe("revoked");
  });

  it("skips side effects on guild 409 conflict and preserves existing owner's user:<id> binding on cross-account guild install", async () => {
    const ctx = await createBridgeTestContext();
    await claimChannelBinding(ctx.db, "discord", "G_TAKEN", "acct_orig", "node_orig", "discord-oauth", ctx.nowSec);
    await claimChannelBinding(ctx.db, "discord", "user:U_SHARED", "acct_orig", "node_orig", "discord-oauth", ctx.nowSec);

    const tokOther = await ctx.mintHostToken({ accountId: "acct_other", sub: "acct_other", nodeId: "node_other" });
    let meCalls = 0;
    let botCalls = 0;
    let cmdCalls = 0;
    let tokenGuildId = "G_TAKEN";
    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://discord.com/api/v10/oauth2/token") {
        return new Response(
          JSON.stringify({ access_token: "tok-other", guild: { id: tokenGuildId, name: "Guild" } }),
          { status: 200 },
        );
      }
      if (url === "https://discord.com/api/v10/users/@me") {
        if (new Headers(init?.headers).get("authorization") === `Bot ${ctx.env.DISCORD_BOT_TOKEN}`) {
          botCalls += 1;
          return Response.json({ id: "other", bot: true, username: "wrong_bot" });
        }
        meCalls += 1;
        return new Response(JSON.stringify({ id: "U_SHARED", username: "shared" }), { status: 200 });
      }
      if (url.includes("/commands")) {
        cmdCalls += 1;
        return new Response("[]", { status: 200 });
      }
      return new Response("", { status: 418 });
    });

    const runDiscordOAuth = async (hostState: string): Promise<Response> => {
      const initRes = await handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/discord/oauth/init", {
          method: "POST",
          headers: { authorization: `Bearer ${tokOther}`, "content-type": "application/json" },
          body: JSON.stringify({ connectionId: "discord-oauth", hostState, callbackTarget: "manual" }),
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(initRes.status).toBe(200);
      const { authorizeUrl } = (await initRes.json()) as { authorizeUrl: string };
      const outerState = new URL(authorizeUrl).searchParams.get("state") ?? "";
      return handleFetch(
        new Request(`https://channels.trygoat.ai/v1/channels/discord/oauth/callback?code=c1&state=${encodeURIComponent(outerState)}`),
        ctx.env,
        ctx.runtime,
      );
    };

    // 1. Guild 409 conflict must not call /users/@me, register commands, or touch user:U_SHARED
    const conflictRes = await runDiscordOAuth("state-conflict-0001");
    expect(conflictRes.status).toBe(409);
    expect(botCalls).toBe(0);
    expect(meCalls).toBe(0);
    expect(cmdCalls).toBe(0);
    expect(ctx.db.channelBindings.get("discord\u0000user:U_SHARED")?.account_id).toBe("acct_orig");

    // 2. Installing a different guild with the same Discord user succeeds for the guild while preserving acct_orig's DM binding
    tokenGuildId = "G_OTHER_NEW";
    const okRes = await runDiscordOAuth("state-other-ok-0001");
    expect(okRes.status).toBe(200);
    expect(botCalls).toBe(1);
    const handoffCode = /<code>([^<]+)<\/code>/.exec(await okRes.text())?.[1] ?? "";
    const payload = ctx.db.pendingOAuth.get(handoffCode)?.payload_json;
    expect(payload).toBeDefined();
    expect(JSON.parse(payload ?? "{}")).not.toHaveProperty("botHandle");
    expect(meCalls).toBe(1);
    expect(cmdCalls).toBe(1);
    expect(ctx.db.channelBindings.get("discord\u0000G_OTHER_NEW")?.account_id).toBe("acct_other");
    expect(ctx.db.channelBindings.get("discord\u0000user:U_SHARED")?.account_id).toBe("acct_orig");
    expect(ctx.db.channelBindings.get("discord\u0000user:U_SHARED")?.host_node_id).toBe("node_orig");
  });
});

