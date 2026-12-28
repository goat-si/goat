import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import {
  createBridgeTestContext,
  signDiscordInteraction,
  type BridgeTestContext,
} from "./testing/harness.ts";

async function connectHostWs(ctx: BridgeTestContext, token: string): Promise<Response> {
  return handleFetch(
    new Request("https://channels.trygoat.ai/v1/host/connect", {
      method: "GET",
      headers: { authorization: `Bearer ${token}` },
    }),
    ctx.env,
    ctx.runtime,
  );
}

async function postAuthedJson(
  ctx: BridgeTestContext,
  path: string,
  token: string,
  payload: unknown,
): Promise<Response> {
  return handleFetch(
    new Request(`https://channels.trygoat.ai${path}`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
      },
      body: JSON.stringify(payload),
    }),
    ctx.env,
    ctx.runtime,
  );
}

describe("Managed Discord interactions webhook & outbound relay", () => {
  it("extracts Discord slash command arguments recursively, handles components/autocomplete/ephemeral /link, routes Bot DMs via user:<id>, rejects Group DMs and unbound scopes ephemerally, and relays interaction webhooks without Bot token", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_dm", sub: "acct_dm", nodeId: "node_dm" });
    await claimChannelBinding(ctx.db, "discord", "G_DM_1", "acct_dm", "node_dm", "discord-oauth", ctx.nowSec);
    await claimChannelBinding(ctx.db, "discord", "user:U_OWNER_1", "acct_dm", "node_dm", "discord-oauth", ctx.nowSec);

    await connectHostWs(ctx, tok);
    const ws = ctx.hubs.clientSockets.get("node_dm")?.[0];

    const postDiscord = async (payload: unknown): Promise<Response> => {
      const body = JSON.stringify(payload);
      const sig = await signDiscordInteraction(ctx.discordKey, ctx.nowSec, body);
      return handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/discord/interactions", {
          method: "POST",
          headers: {
            "x-signature-ed25519": sig.signature,
            "x-signature-timestamp": sig.timestamp,
          },
          body,
        }),
        ctx.env,
        ctx.runtime,
      );
    };

    // 1. Autocomplete (type 4) -> { type: 8, data: { choices: [] } }
    const autoRes = await postDiscord({ id: "INT_AUTO", type: 4, data: { name: "goat" } });
    expect(autoRes.status).toBe(200);
    expect(await autoRes.json()).toEqual({ type: 8, data: { choices: [] } });

    // 2. Guild slash command with prompt option preserves full arguments
    const goatRes = await postDiscord({
      id: "INT_GOAT_1",
      type: 2,
      guild_id: "G_DM_1",
      channel_id: "CH_1",
      channel: { id: "CH_1", type: 0, name: "ops" },
      application_id: "discord-client-id-123",
      token: "inter-tok-0123456789abcdef",
      data: {
        name: "goat",
        options: [
          { name: "prompt", type: 3, value: "summarize PR 5863" },
          { name: "attachment", type: 11, value: "999888777" },
        ],
      },
      member: { user: { id: "U_OWNER_1", username: "jun" } },
    });
    expect(goatRes.status).toBe(200);
    expect(await goatRes.json()).toEqual({ type: 5 });

    // 3. Guild /link command defers ephemerally (flags: 64) AND preserves code (even on dedup hit)
    const linkPayload = {
      id: "INT_LINK_1",
      type: 2,
      guild_id: "G_DM_1",
      channel_id: "CH_1",
      application_id: "discord-client-id-123",
      token: "inter-tok-link-0123456789",
      data: {
        name: "link",
        options: [{ name: "code", type: 3, value: "ABCD1234EFGH" }],
      },
      member: { user: { id: "U_OWNER_1", username: "jun" } },
    };
    const linkRes1 = await postDiscord(linkPayload);
    expect(linkRes1.status).toBe(200);
    expect(await linkRes1.json()).toEqual({ type: 5, data: { flags: 64 } });
    const linkResDup = await postDiscord(linkPayload);
    expect(linkResDup.status).toBe(200);
    expect(await linkResDup.json()).toEqual({ type: 5, data: { flags: 64 } });

    // 4. Bot DM slash command (guild_id absent, context=1, channel.type=1) routes via user:U_OWNER_1
    const dmRes = await postDiscord({
      id: "INT_DM_1",
      type: 2,
      context: 1,
      channel_id: "DM_CH_1",
      channel: { id: "DM_CH_1", type: 1 },
      application_id: "discord-client-id-123",
      token: "inter-tok-dm-0123456789ab",
      data: {
        name: "new",
        options: [{ name: "prompt", type: 3, value: "hello from DM" }],
      },
      user: { id: "U_OWNER_1", username: "jun" },
    });
    expect(dmRes.status).toBe(200);
    expect(await dmRes.json()).toEqual({ type: 5 });

    // 5. Group DM (channel.type=3 or context=2) and non-DM channel.type=0 without guild_id are rejected ephemerally
    const groupDmRes = await postDiscord({
      id: "INT_GDM_1",
      type: 2,
      context: 2,
      channel_id: "GDM_CH_1",
      channel: { id: "GDM_CH_1", type: 3 },
      application_id: "discord-client-id-123",
      token: "inter-tok-gdm-0123456789a",
      data: { name: "goat", options: [{ name: "prompt", type: 3, value: "secret" }] },
      user: { id: "U_OWNER_1", username: "jun" },
    });
    expect(groupDmRes.status).toBe(200);
    const groupDmJson = (await groupDmRes.json()) as { type: number; data?: { flags?: number; content?: string } };
    expect(groupDmJson.type).toBe(4);
    expect(groupDmJson.data?.flags).toBe(64);

    const bogusDmChanRes = await postDiscord({
      id: "INT_GDM_TYPE0",
      type: 2,
      channel_id: "CH_ZERO",
      channel: { id: "CH_ZERO", type: 0 },
      application_id: "discord-client-id-123",
      token: "inter-tok-gdm0-0123456789",
      data: { name: "goat", options: [{ name: "prompt", type: 3, value: "nope" }] },
      user: { id: "U_OWNER_1", username: "jun" },
    });
    expect(bogusDmChanRes.status).toBe(200);
    const bogusDmChanJson = (await bogusDmChanRes.json()) as { type: number; data?: { flags?: number } };
    expect(bogusDmChanJson.type).toBe(4);
    expect(bogusDmChanJson.data?.flags).toBe(64);

    // 6. Unbound guild OR unbound DM returns immediate ephemeral type 4 (never hangs type 5!)
    const unboundRes = await postDiscord({
      id: "INT_UNBOUND_1",
      type: 2,
      guild_id: "G_UNKNOWN",
      channel_id: "CH_UNKNOWN",
      application_id: "discord-client-id-123",
      token: "inter-tok-unb-0123456789a",
      data: { name: "goat", options: [{ name: "prompt", type: 3, value: "hi" }] },
      member: { user: { id: "U_STRANGER", username: "stranger" } },
    });
    expect(unboundRes.status).toBe(200);
    const unboundJson = (await unboundRes.json()) as { type: number; data?: { flags?: number } };
    expect(unboundJson.type).toBe(4);
    expect(unboundJson.data?.flags).toBe(64);

    // 7. Component interaction (type 3) extracts custom_id + values
    const compRes = await postDiscord({
      id: "INT_COMP_1",
      type: 3,
      guild_id: "G_DM_1",
      channel_id: "CH_1",
      application_id: "discord-client-id-123",
      token: "inter-tok-comp-0123456789",
      data: { custom_id: "approve:req_1", values: ["allow"] },
      member: { user: { id: "U_OWNER_1", username: "jun" } },
    });
    expect(compRes.status).toBe(200);
    expect(await compRes.json()).toEqual({ type: 6 });

    const inbound = (ws?.receivedFrames ?? [])
      .filter((f): f is Extract<typeof f, { type: "inbound_event" }> => f.type === "inbound_event")
      .map((f) => f.event);
    expect(inbound.map((e) => e.text)).toEqual([
      "/goat summarize PR 5863",
      "/link ABCD1234EFGH",
      "/new hello from DM",
      "approve:req_1 allow",
    ]);
    // The room name goes along where Discord sends one; a DM has none.
    expect(inbound[0]?.channelName).toBe("ops");
    expect(inbound[2]?.channelName).toBeUndefined();
    expect(inbound[2]?.isDirectMessage).toBe(true);
    expect(inbound[2]?.guildId).toBeUndefined();
    expect(inbound[2]?.externalScopeId).toBe("user:U_OWNER_1");

    // 8. Outbound interaction edit_interaction_original & send_interaction_followup omit Bot auth header, pin DISCORD_CLIENT_ID, and scrub tokens on error
    const seenCalls: Array<{ url: string; method: string; auth: string | null; body: string }> = [];
    ctx.setFetchMock(async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      seenCalls.push({
        url,
        method: init?.method ?? "GET",
        auth: new Headers(init?.headers).get("authorization"),
        body: String(init?.body ?? ""),
      });
      if (url.includes("secret-err-token-12345678")) {
        return new Response(
          JSON.stringify({ message: "bad webhook secret-err-token-12345678" }),
          { status: 404 },
        );
      }
      return new Response(JSON.stringify({ id: "MSG_ORIG_1" }), { status: 200 });
    });

    const editOrig = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "edit_interaction_original",
      externalScopeId: "user:U_OWNER_1",
      applicationId: "discord-client-id-123",
      interactionToken: "inter-tok-dm-0123456789ab",
      content: "Hello from GOAT!",
    });
    expect(editOrig.status).toBe(200);
    expect(seenCalls[0]?.url).toBe(
      "https://discord.com/api/v10/webhooks/discord-client-id-123/inter-tok-dm-0123456789ab/messages/@original",
    );
    expect(seenCalls[0]?.method).toBe("PATCH");
    expect(seenCalls[0]?.auth).toBeNull();

    const followup = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "send_interaction_followup",
      guildId: "G_DM_1",
      interactionToken: "inter-tok-dm-0123456789ab",
      content: "Second chunk",
      ephemeral: true,
    });
    expect(followup.status).toBe(200);
    expect(seenCalls[1]?.url).toBe(
      "https://discord.com/api/v10/webhooks/discord-client-id-123/inter-tok-dm-0123456789ab",
    );
    expect(seenCalls[1]?.method).toBe("POST");
    expect(seenCalls[1]?.auth).toBeNull();
    expect(JSON.parse(seenCalls[1]?.body ?? "{}").flags).toBe(64);

    // Mismatched applicationId rejected 400
    const badApp = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "edit_interaction_original",
      guildId: "G_DM_1",
      applicationId: "EVIL_APP_ID",
      interactionToken: "inter-tok-dm-0123456789ab",
      content: "nope",
    });
    expect(badApp.status).toBe(400);

    // Non-interaction send_message rejects user:* scope BEFORE channel lookup oracle
    const userScopeSend = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "send_message",
      guildId: "user:U_OWNER_1",
      channelId: "CH_OTHER",
      content: "oracle",
    });
    expect(userScopeSend.status).toBe(400);

    // Upstream error scrubs interactionToken completely
    const scrubbedErr = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, {
      action: "edit_interaction_original",
      guildId: "G_DM_1",
      interactionToken: "secret-err-token-12345678",
      content: "boom",
    });
    expect(scrubbedErr.status).toBe(404);
    const scrubbedJson = (await scrubbedErr.json()) as { detail: string };
    expect(scrubbedJson.detail).not.toContain("secret-err-token-12345678");
    expect(scrubbedJson.detail).toContain("[REDACTED]");

    // 9. Nested subcommand group + subcommand + non-string options, modal submit (Action Row + Label type 18), and unknown interaction type 400
    const nestedRes = await postDiscord({
      id: "INT_NESTED_1",
      type: 2,
      guild_id: "G_DM_1",
      channel_id: "CH_1",
      application_id: "discord-client-id-123",
      token: "inter-tok-nest-0123456789",
      data: {
        name: "goat",
        options: [
          {
            type: 2,
            name: "thread",
            options: [
              {
                type: 1,
                name: "ask",
                options: [
                  { type: 3, name: "prompt", value: "check build" },
                  { type: 4, name: "limit", value: 5 },
                  { type: 5, name: "verbose", value: true },
                ],
              },
            ],
          },
        ],
      },
      member: { user: { id: "U_OWNER_1", username: "jun" } },
    });
    expect(nestedRes.status).toBe(200);

    const modalRes = await postDiscord({
      id: "INT_MODAL_1",
      type: 5,
      guild_id: "G_DM_1",
      channel_id: "CH_1",
      application_id: "discord-client-id-123",
      token: "inter-tok-modal-012345678",
      data: {
        custom_id: "feedback_modal",
        components: [
          { type: 1, components: [{ type: 4, value: "line one" }] },
          { type: 18, component: { type: 4, value: "line two" } },
        ],
      },
      member: { user: { id: "U_OWNER_1", username: "jun" } },
    });
    expect(modalRes.status).toBe(200);

    const unknownRes = await postDiscord({ id: "INT_BAD_TYPE", type: 99 });
    expect(unknownRes.status).toBe(400);

    const extraTexts = (ws?.receivedFrames ?? [])
      .filter((f): f is Extract<typeof f, { type: "inbound_event" }> => f.type === "inbound_event")
      .slice(-2)
      .map((f) => f.event.text);
    expect(extraTexts).toEqual([
      "/goat thread ask check build 5 true",
      "feedback_modal line one line two",
    ]);
  });
});

it("relays Discord DM refusals and rounded retry delays on both outbound paths", async () => {
  const ctx = await createBridgeTestContext();
  const tok = await ctx.mintHostToken({ accountId: "acct_d", sub: "acct_d", nodeId: "node_d" });
  await claimChannelBinding(ctx.db, "discord", "G_OWNED", "acct_d", "node_d", "conn_d", ctx.nowSec);
  await connectHostWs(ctx, tok);
  ctx.setFetchMock(async (input) => {
    if (String(input).endsWith("/channels/CH_OWNED")) {
      return Response.json({ id: "CH_OWNED", guild_id: "G_OWNED", type: 0 });
    }
    return Response.json({ code: 40003, retry_after: 7.25 }, { status: 400 });
  });
  for (const target of [
    { guildId: "G_OWNED", channelId: "CH_OWNED" },
    { action: "send_interaction_followup", externalScopeId: "G_OWNED", interactionToken: "interaction-fixture-01" },
  ]) {
    const res = await postAuthedJson(ctx, "/v1/channels/discord/send", tok, { ...target, content: "hello" });
    expect(res.status).toBe(400);
    expect(await res.json()).toMatchObject({
      error: "discord_upstream_error", upstreamCode: 40003, retryAfterSecs: 8,
    });
  }
});
