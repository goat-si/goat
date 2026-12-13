import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import { GOAT2_BOT_CHANNEL_METHODS } from "@goat2/client/bot-channels";
import {
  goat2BotChannelsAvailability,
  registerGoat2UnifiedBotChannelMethods,
  runGoat2BotChannelOp,
} from "./unifiedBotChannelMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) =>
  Effect.runPromise(Effect.scoped(effect));

const STATUS = {
  type: "host_status",
  pressure: { level: "normal" },
  disk: { totalBytes: 1, freeBytes: 1 },
  admission: { running: 0, starting: 0 },
};

const hello = {
  type: "phone_hello",
  hello: {
    protocolVersion: 1,
    minProtocolVersion: 1,
    capabilities: ["host_memory"],
    hostVersion: "test",
  },
  environmentId: "machine",
  label: "Machine",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
};

const CONNECTION = {
  connectionId: "discord-main",
  platform: "discord",
  mode: "oauthManaged",
  enabled: true,
  status: "connected",
  displayName: "GOAT Guild",
  externalScopeId: "99887766",
  hasAppToken: false,
  hasBotToken: true,
  hasUserToken: false,
  hasSigningSecret: false,
  hasPublicKey: true,
  authMode: "linked",
  unlinkedRuntimeModeCeiling: "approval-required",
  channelScope: "all",
  allowedScopeIds: [],
  botBindings: [],
  attachmentCapability: { inboundDirect: false, outboundDirect: false },
};

function host(opts: { botChannels: boolean; command?: (frame: { type: string }) => unknown }) {
  return makeHostDouble({
    hello,
    subscriptions: {
      subscribe_host_status: [
        { ...STATUS, ...(opts.botChannels ? { botChannels: true } : {}) },
      ],
    },
    ...(opts.command ? { command: opts.command } : {}),
  } as Parameters<typeof makeHostDouble>[0]);
}

describe("goat2 unified bot_channel methods (phone)", () => {
  it("registers on goat2Methods", () => {
    expect(Object.keys(registerGoat2UnifiedBotChannelMethods())).toEqual(
      Object.values(GOAT2_BOT_CHANNEL_METHODS),
    );
    for (const name of Object.values(GOAT2_BOT_CHANNEL_METHODS)) {
      expect(typeof goat2Methods[name]).toBe("function");
    }
  });

  it("reports disabled when host_status.botChannels is absent and never sends bot_channel", async () => {
    const h = host({ botChannels: false });
    const [availability, op] = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return [
          yield* goat2BotChannelsAvailability(wire),
          yield* runGoat2BotChannelOp(wire, { op: "list_connections" }),
        ] as const;
      }),
    );
    expect(availability).toBe("disabled");
    expect(op).toMatchObject({ ok: false, reason: "bot_channels_disabled" });
    expect(h.sent.some((frame) => frame.type === "bot_channel")).toBe(false);
  });

  it("refuses LocalUiOnly ops (disconnect, remove_connection) without hitting the wire", async () => {
    const h = host({ botChannels: true });
    const results = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return [
          yield* runGoat2BotChannelOp(wire, {
            op: "disconnect",
            platform: "slack",
            connectionId: "s1",
          }),
          yield* runGoat2BotChannelOp(wire, {
            op: "remove_connection",
            platform: "telegram",
            connectionId: "t1",
          }),
        ] as const;
      }),
    );
    for (const res of results) {
      expect(res).toMatchObject({ ok: false, reason: "local_ui_only" });
    }
    expect(h.sent.some((frame) => frame.type === "bot_channel")).toBe(false);
  });

  it("forwards configure_byob over paired phone socket when botChannels is enabled", async () => {
    const h = host({
      botChannels: true,
      command: (frame) =>
        frame.type === "bot_channel"
          ? {
              type: "command_result",
              ok: true,
              value: {
                botChannel: {
                  kind: "connection",
                  connection: {
                    connectionId: "discord-byob-1",
                    platform: "discord",
                    mode: "byob",
                    enabled: true,
                    status: "connected",
                    hasAppToken: false,
                    hasBotToken: true,
                    hasUserToken: false,
                    hasSigningSecret: false,
                    hasPublicKey: false,
                    authMode: "linked",
                    unlinkedRuntimeModeCeiling: "full-access",
                    channelScope: "all",
                    allowedScopeIds: [],
                    botBindings: [],
                  },
                  linkedUsers: [],
                },
              },
            }
          : { type: "command_result", ok: true, value: {} },
    });
    const res = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return yield* runGoat2BotChannelOp(wire, {
          op: "configure_byob",
          platform: "discord",
          enabled: true,
        });
      }),
    );
    expect(res.ok).toBe(true);
    expect(h.sent.some((frame) => frame.type === "bot_channel")).toBe(true);
  });

  it("forwards phone-safe bot_channel ops when botChannels is enabled", async () => {
    const h = host({
      botChannels: true,
      command: (frame) =>
        frame.type === "bot_channel"
          ? {
              type: "command_result",
              ok: true,
              value: {
                botChannel: {
                  kind: "connections",
                  connections: [CONNECTION],
                },
              },
            }
          : { type: "command_result", ok: true },
    });
    const [availability, op] = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return [
          yield* goat2BotChannelsAvailability(wire),
          yield* runGoat2BotChannelOp(wire, { op: "list_connections" }),
        ] as const;
      }),
    );
    expect(availability).toBe("available");
    expect(op).toMatchObject({
      ok: true,
      result: { kind: "connections", connections: [CONNECTION] },
    });
    expect(h.sent.find((frame) => frame.type === "bot_channel")).toMatchObject({
      request: { op: "list_connections" },
    });
  });

  it("redacts Slack, Discord, and Telegram tokens from error messages", async () => {
    const slackTok = ["xoxb", "1111", "abcdef"].join("-");
    const tgTok = ["12345678", "AAH_abcdefghijklmnopqrstuvwxyz012345"].join(":");
    const h = host({
      botChannels: true,
      command: () => ({
        type: "command_result",
        ok: false,
        error: {
          code: "invalid_request",
          reason: "auth_failed",
          message: `bad ${slackTok} and ${tgTok}`,
          retryable: false,
        },
      }),
    });
    const op = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return yield* runGoat2BotChannelOp(wire, {
          op: "test_ping",
          platform: "telegram",
          connectionId: "tg-1",
        });
      }),
    );
    expect(op.ok).toBe(false);
    if (!op.ok) {
      expect(op.message).not.toContain(slackTok);
      expect(op.message).not.toContain(tgTok);
      expect(op.message).toContain("[redacted]");
    }
  });
});
