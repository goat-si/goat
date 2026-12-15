import { describe, expect, it } from "vitest";
import type { HostClient } from "../host/client.ts";
import { createSlackHostPort } from "./slackHostAdapter.ts";

const BOT_TOKEN = "xoxb-1234-5678-SecretBotToken";

function fakeClient(options: { readonly slackChannel?: boolean; readonly reply?: (body: Record<string, unknown>) => unknown }) {
  const sent: Array<Record<string, unknown>> = [];
  const client = {
    getSnapshot: () => ({ connection: "open" }),
    watchHostStatus: (cb: (status: Record<string, unknown> | null) => void) => {
      queueMicrotask(() => cb({ type: "host_status", ...(options.slackChannel ? { slackChannel: true } : {}) }));
      return () => {};
    },
    command: async (body: Record<string, unknown>) => {
      sent.push(body);
      return options.reply ? options.reply(body) : { type: "command_result", reqId: "r", ok: false };
    },
  };
  return { client: client as unknown as HostClient, sent };
}

const CONFIG = {
  connectionId: "slack-default",
  enabled: true,
  hasAppToken: true,
  hasBotToken: true,
  hasSigningSecret: false,
  authMode: "linked",
  unlinkedRuntimeModeCeiling: "approval-required",
  channelScope: "all",
  allowedChannelIds: [],
  botBindings: [],
  status: "connected",
};

describe("createSlackHostPort", () => {
  it("saves opt-ins with the token-free op and the user token through configure with the saved settings", async () => {
    const ok = { type: "command_result", reqId: "r", ok: true, value: { slackChannel: { config: CONFIG, linkedUsers: [] } } };
    const { client, sent } = fakeClient({ slackChannel: true, reply: () => ok });
    const port = createSlackHostPort(client);
    const optIns = { members: true, history: true, historyChannelIds: ["C0123456789"], search: false };
    await port.saveToolOptIns("slack-default", optIns);
    expect(sent[0]).toEqual({ type: "slack_channel", request: { op: "set_tool_opt_ins", connectionId: "slack-default", toolOptIns: optIns } });
    const config = { ...CONFIG, allowedChannelIds: ["C0AAAAAAAA"], channelScope: "listed" } as Parameters<typeof port.saveUserToken>[0];
    const userToken = ["xoxp", "1", "2", "user"].join("-");
    await port.saveUserToken(config, userToken);
    expect(sent[1]?.["request"]).toMatchObject({
      op: "configure", connectionId: "slack-default", enabled: true, channelScope: "listed", allowedChannelIds: ["C0AAAAAAAA"],
      credentials: { userToken, clearUserToken: false, clearCredentials: false },
    });
    await port.saveUserToken(config, null);
    expect(sent[2]?.["request"]).toMatchObject({ credentials: { clearUserToken: true, clearCredentials: false } });
    expect(JSON.stringify(sent[2])).not.toContain("xoxp");
  });

  it("binds card operations to the displayed team and clears a token by omitting the secret", async () => {
    const { client, sent } = fakeClient({
      slackChannel: true,
      reply: () => ({ ok: true, value: { slackChannel: { config: CONFIG, linkedUsers: [] } } }),
    });
    const port = createSlackHostPort(client);
    const connectionId = "slack-studio";
    const teamId = "T02STUDIO01";
    const toolOptIns = { members: true, history: false, historyChannelIds: [], search: true };
    const userToken = ["xoxp", "1", "2", "test"].join("-");
    const expectedToolOptIns = { ...toolOptIns, members: false };
    await expect(port.saveToolOptIns(connectionId, toolOptIns, teamId)).rejects.toThrow();
    expect(sent).toHaveLength(0);
    await port.saveToolOptIns(connectionId, toolOptIns, teamId, expectedToolOptIns);
    await port.saveSearchToken(connectionId, teamId, userToken);
    await port.saveSearchToken(connectionId, teamId, null);
    expect(sent).toStrictEqual([
      { type: "slack_channel", request: { op: "set_tool_opt_ins", connectionId, teamId, toolOptIns, expectedToolOptIns } },
      { type: "slack_channel", request: { op: "set_search_token", connectionId, teamId, userToken } },
      { type: "slack_channel", request: { op: "set_search_token", connectionId, teamId } },
    ]);
  });

  it("never sends slack_channel to a host without host_status.slackChannel", async () => {
    const { client, sent } = fakeClient({});
    expect(await createSlackHostPort(client).load()).toEqual({ kind: "unavailable" });
    expect(sent).toEqual([]);
  });

  it("loads settings, saves with write-only credentials, and maps linked users", async () => {
    const { client, sent } = fakeClient({
      slackChannel: true,
      reply: () => ({
        type: "command_result",
        reqId: "r",
        ok: true,
        value: {
          slackChannel: {
            config: CONFIG,
            linkedUsers: [{ slackUserId: "U0ALICE", teamId: "T0123", goatAccountId: "owner", linkedAt: "2026-12-04T00:00:00Z" }],
          },
        },
      }),
    });
    const port = createSlackHostPort(client);
    const loaded = await port.load();
    expect(loaded).toMatchObject({ kind: "ready", config: { connectionId: "slack-default" } });
    expect(sent[0]).toEqual({ type: "slack_channel", request: { op: "get_settings" } });

    const saved = await port.save({
      connectionId: "slack-default",
      enabled: true,
      authMode: "linked",
      unlinkedRuntimeModeCeiling: "approval-required",
      channelScope: "all",
      allowedChannelIds: [],
      botBindings: [],
      credentials: { botToken: BOT_TOKEN },
    });
    expect(sent[1]).toMatchObject({
      type: "slack_channel",
      request: { op: "configure", enabled: true, credentials: { botToken: BOT_TOKEN, clearCredentials: false } },
    });
    expect(saved.linkedUsers).toEqual([{ slackUserId: "U0ALICE", goatAccountId: "owner", linkedAt: "2026-12-04T00:00:00Z" }]);
    expect(JSON.stringify(saved)).not.toContain(BOT_TOKEN);
  });

  it("turns a refused save into an error the page shows", async () => {
    const { client } = fakeClient({
      slackChannel: true,
      reply: () => ({
        type: "command_result",
        reqId: "r",
        ok: false,
        error: { code: "invalid_request", reason: "invalid_request", message: "invalid slack token: invalid_auth", retryable: false },
      }),
    });
    await expect(
      createSlackHostPort(client).save({
        enabled: true,
        authMode: "linked",
        unlinkedRuntimeModeCeiling: "approval-required",
        channelScope: "all",
        allowedChannelIds: [],
        botBindings: [],
      }),
    ).rejects.toThrow("invalid slack token: invalid_auth");
  });

  it("lists channels with the list_channels op and maps them for the picker", async () => {
    const { client, sent } = fakeClient({
      slackChannel: true,
      reply: () => ({
        type: "command_result",
        reqId: "r",
        ok: true,
        value: {
          slackChannel: {
            config: CONFIG,
            linkedUsers: [],
            channels: [{ id: "C0ENGCORE01", name: "eng-core", isPrivate: false, isMember: true }],
          },
        },
      }),
    });
    const port = createSlackHostPort(client);
    expect(await port.listChannels("slack-default")).toEqual({
      kind: "listed",
      channels: [{ id: "C0ENGCORE01", name: "eng-core", isPrivate: false, isMember: true }],
    });
    expect(sent[0]).toEqual({ type: "slack_channel", request: { op: "list_channels", connectionId: "slack-default" } });
    await port.listChannels();
    expect(sent[1]).toEqual({ type: "slack_channel", request: { op: "list_channels" } });
  });

  it("answers unavailable, never rejects, when the host cannot list channels", async () => {
    const refused = fakeClient({
      slackChannel: true,
      reply: () => ({
        type: "command_result",
        reqId: "r",
        ok: false,
        error: { code: "failed", reason: "failed", message: "missing_scope: channels:read", retryable: false },
      }),
    });
    expect(await createSlackHostPort(refused.client).listChannels("slack-default")).toEqual({
      kind: "unavailable",
      message: "missing_scope: channels:read",
    });
    const older = fakeClient({
      slackChannel: true,
      reply: () => ({ type: "command_result", reqId: "r", ok: true, value: { slackChannel: { config: CONFIG, linkedUsers: [] } } }),
    });
    expect(await createSlackHostPort(older.client).listChannels("slack-default")).toEqual({ kind: "unavailable" });
  });
});
