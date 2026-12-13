import { describe, expect, it } from "vitest";
import { handleFetch } from "./index.ts";
import { claimChannelBinding } from "./oauth.ts";
import {
  createBridgeTestContext,
  signSlackRequest,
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

async function postSignedForm(
  ctx: BridgeTestContext,
  path: "/v1/channels/slack/commands" | "/v1/channels/slack/interactions",
  params: Record<string, string>,
  timestampSec = ctx.nowSec,
): Promise<Response> {
  const body = new URLSearchParams(params).toString();
  const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", timestampSec, body);
  return handleFetch(
    new Request(`https://channels.trygoat.ai${path}`, {
      method: "POST",
      headers: {
        "content-type": "application/x-www-form-urlencoded",
        "x-slack-request-timestamp": sig.timestamp,
        "x-slack-signature": sig.signature,
      },
      body,
    }),
    ctx.env,
    ctx.runtime,
  );
}

describe("Slack slash commands (/v1/channels/slack/commands & interactions fallback)", () => {
  it("verifies signature, forwards /new to bound host without leaking response_url or api_app_id, dedups, and returns 200 ephemeral", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_cmd", sub: "acct_cmd", nodeId: "node_cmd" });
    await claimChannelBinding(ctx.db, "slack", "T_CMD_1", "acct_cmd", "node_cmd", "slack-T_CMD_1", ctx.nowSec);

    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_cmd")?.[0];

    // 1. Invalid signature -> 401
    const badSig = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/slack/commands", {
        method: "POST",
        headers: {
          "content-type": "application/x-www-form-urlencoded",
          "x-slack-request-timestamp": String(ctx.nowSec),
          "x-slack-signature": "v0=deadbeef",
        },
        body: "command=%2Fnew&team_id=T_CMD_1&channel_id=C_GEN&user_id=U_1",
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(badSig.status).toBe(401);

    // 2. Valid /new <prompt> on /v1/channels/slack/commands -> 200 ephemeral + forwarded WS frame
    const secretResponseUrl = "https://hooks.slack.com/commands/T_CMD_1/999/SECRET_CAPABILITY_TOKEN";
    const res1 = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      token: "legacy-verification-token-secret",
      team_id: "T_CMD_1",
      channel_id: "C_GEN",
      user_id: "U_1",
      user_name: "jun",
      command: "/new",
      text: "summarize Q4 roadmap",
      api_app_id: "A_GOAT_APP",
      trigger_id: "trig-1001",
      response_url: secretResponseUrl,
    });
    expect(res1.status).toBe(200);
    const body1 = (await res1.json()) as { response_type?: string; text?: string };
    expect(body1.response_type).toBe("ephemeral");
    expect(body1.text).toContain("/new");

    const frames = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(frames.length).toBe(1);
    const rawFrames = JSON.stringify(frames);
    expect(rawFrames).not.toContain("SECRET_CAPABILITY_TOKEN");
    expect(rawFrames).not.toContain("legacy-verification-token-secret");
    expect(rawFrames).not.toContain("A_GOAT_APP");
    if (frames[0]?.type === "inbound_event") {
      expect(frames[0].event.platform).toBe("slack");
      expect(frames[0].event.kind).toBe("slash_command");
      expect(frames[0].event.externalScopeId).toBe("T_CMD_1");
      expect(frames[0].event.connectionId).toBe("slack-T_CMD_1");
      expect(frames[0].event.channelId).toBe("C_GEN");
      expect(frames[0].event.senderId).toBe("U_1");
      expect(frames[0].event.text).toBe("/new summarize Q4 roadmap");
      expect(frames[0].event.appId).toBeUndefined();
    }

    // 3. Duplicate trigger_id -> 200 ephemeral, NOT re-delivered
    const dupRes = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_CMD_1",
      channel_id: "C_GEN",
      user_id: "U_1",
      command: "/new",
      text: "summarize Q4 roadmap",
      trigger_id: "trig-1001",
    });
    expect(dupRes.status).toBe(200);
    expect((ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? []).length).toBe(1);

    // 4. Form-encoded slash command sent to /v1/channels/slack/interactions (no `payload` key) delegates cleanly!
    const interCmd = await postSignedForm(ctx, "/v1/channels/slack/interactions", {
      team_id: "T_CMD_1",
      channel_id: "D_DM1",
      user_id: "U_1",
      command: "/new",
      text: "",
      trigger_id: "trig-1002",
    });
    expect(interCmd.status).toBe(200);
    const interBody = (await interCmd.json()) as { response_type?: string; text?: string };
    expect(interBody.response_type).toBe("ephemeral");
    const framesAfter = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(framesAfter.length).toBe(2);
    if (framesAfter[1]?.type === "inbound_event") {
      expect(framesAfter[1].event.kind).toBe("slash_command");
      expect(framesAfter[1].event.channelId).toBe("D_DM1");
      expect(framesAfter[1].event.text).toBe("/new");
    }

    // 5. Unbound workspace -> immediate 200 ephemeral guidance (never 404/500)
    const unbound = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_UNBOUND",
      channel_id: "C_X",
      user_id: "U_X",
      command: "/new",
      trigger_id: "trig-1003",
    });
    expect(unbound.status).toBe(200);
    const unboundBody = (await unbound.json()) as { response_type?: string; text?: string };
    expect(unboundBody.response_type).toBe("ephemeral");
    expect(unboundBody.text).toContain("Settings > Channels > Slack");

    // 6. Missing trigger_id uses hashed fallback dedup without leaking response_url
    const noTrig1 = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_CMD_1",
      channel_id: "C_GEN",
      user_id: "U_1",
      command: "/new",
      text: "no-trig",
      response_url: secretResponseUrl,
    });
    expect(noTrig1.status).toBe(200);
    const noTrig2 = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_CMD_1",
      channel_id: "C_GEN",
      user_id: "U_1",
      command: "/new",
      text: "no-trig",
      response_url: secretResponseUrl,
    });
    expect(noTrig2.status).toBe(200);
    const allFrames = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(allFrames.length).toBe(3);
    expect(JSON.stringify(allFrames[2])).not.toContain("SECRET_CAPABILITY_TOKEN");

    // 7. Invalid command -> 400; missing channel_id -> 200 ephemeral guidance
    const badCmd = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_CMD_1",
      channel_id: "C_GEN",
      user_id: "U_1",
      command: "new",
      trigger_id: "trig-bad-cmd",
    });
    expect(badCmd.status).toBe(400);

    const missingChan = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_CMD_1",
      channel_id: "",
      user_id: "U_1",
      command: "/new",
      trigger_id: "trig-no-ch",
    });
    expect(missingChan.status).toBe(200);
    expect(((await missingChan.json()) as { text?: string }).text).toContain("Missing Slack");

    // 8. Offline host queues delivery in D1 and returns 200 ephemeral queued reply
    await claimChannelBinding(ctx.db, "slack", "T_OFF_1", "acct_cmd", "node_offline", "slack-T_OFF_1", ctx.nowSec);
    const offRes = await postSignedForm(ctx, "/v1/channels/slack/commands", {
      team_id: "T_OFF_1",
      channel_id: "C_OFF",
      user_id: "U_1",
      command: "/new",
      text: "later",
      trigger_id: "trig-off-1",
    });
    expect(offRes.status).toBe(200);
    expect(((await offRes.json()) as { text?: string }).text).toContain("host offline");
  });

  it("filters unsupported event types, bot posts, and non-file_share subtypes while forwarding eventType, channelType, and clientMsgId", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ accountId: "acct_ev", sub: "acct_ev", nodeId: "node_ev" });
    await claimChannelBinding(ctx.db, "slack", "T_EV_1", "acct_ev", "node_ev", "slack-T_EV_1", ctx.nowSec);
    expect((await connectHostWs(ctx, tok)).status).toBe(200);
    const ws = ctx.hubs.clientSockets.get("node_ev")?.[0];

    const postEv = async (payload: unknown) => {
      const body = JSON.stringify(payload);
      const sig = await signSlackRequest(ctx.env.SLACK_SIGNING_SECRET ?? "", ctx.nowSec, body);
      return handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/slack/events", {
          method: "POST",
          headers: {
            "content-type": "application/json",
            "x-slack-request-timestamp": sig.timestamp,
            "x-slack-signature": sig.signature,
          },
          body,
        }),
        ctx.env,
        ctx.runtime,
      );
    };

    // Bot echo & message_changed subtype ignored
    const botRes = await postEv({
      type: "event_callback",
      team_id: "T_EV_1",
      event_id: "Ev_BOT_1",
      event: { type: "message", subtype: "bot_message", bot_id: "B_1", channel: "C_1", text: "echo", ts: "1.1" },
    });
    expect(botRes.status).toBe(200);
    expect((await botRes.json() as { ignored?: boolean }).ignored).toBe(true);

    const editRes = await postEv({
      type: "event_callback",
      team_id: "T_EV_1",
      event_id: "Ev_EDIT_1",
      event: { type: "message", subtype: "message_changed", hidden: true, channel: "C_1", ts: "1.2" },
    });
    expect(editRes.status).toBe(200);
    expect((await editRes.json() as { ignored?: boolean }).ignored).toBe(true);

    const homeRes = await postEv({
      type: "event_callback",
      team_id: "T_EV_1",
      event_id: "Ev_HOME_1",
      event: { type: "app_home_opened", channel: "D_1", user: "U_UNLINKED", tab: "messages" },
    });
    expect(homeRes.status).toBe(200);
    expect((await homeRes.json() as { ignored?: boolean }).ignored).toBe(true);

    // app_mention & file_share forward eventType, channelType, and clientMsgId
    const mentionRes = await postEv({
      type: "event_callback",
      team_id: "T_EV_1",
      event_id: "Ev_MENTION_1",
      event: {
        type: "app_mention",
        channel: "C_1",
        channel_type: "channel",
        user: "U_HUMAN",
        client_msg_id: "cmsg-1",
        text: "<@U_BOT> hello",
        ts: "1.3",
      },
    });
    expect(mentionRes.status).toBe(200);
    const fileShareRes = await postEv({
      type: "event_callback",
      team_id: "T_EV_1",
      event_id: "Ev_FILE_1",
      event: {
        type: "message",
        subtype: "file_share",
        channel: "D_1",
        channel_type: "im",
        user: "U_HUMAN",
        bot_profile: null,
        client_msg_id: "cmsg-2",
        text: "see file",
        ts: "1.4",
      },
    });
    expect(fileShareRes.status).toBe(200);
    const delivered = ws?.receivedFrames.filter((f) => f.type === "inbound_event") ?? [];
    expect(delivered.length).toBe(2);
    if (delivered[0]?.type === "inbound_event") {
      expect(delivered[0].event.eventType).toBe("app_mention");
      expect(delivered[0].event.channelType).toBe("channel");
      expect(delivered[0].event.clientMsgId).toBe("cmsg-1");
    }
    if (delivered[1]?.type === "inbound_event") {
      expect(delivered[1].event.eventType).toBe("message");
      expect(delivered[1].event.channelType).toBe("im");
      expect(delivered[1].event.clientMsgId).toBe("cmsg-2");
    }
  });
});
