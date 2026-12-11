// Settings > Channels (Slack) on the phone against a host double: nothing reaches a host whose phone socket does not
// serve slack_channel (it says desktop_only when host_status.slackChannel, unsupported otherwise); a host that
// advertises the phone capability gets the op and its answer comes back as is; refusals keep their message.
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import { GOAT2_SLACK_CHANNEL_METHODS } from "@goat2/client/slack-channel";
import { goat2SlackAvailability, registerGoat2SlackChannelMethods, runGoat2SlackOp } from "./slackChannelMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));
const STATUS = { type: "host_status", pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 } };
const hello = (capabilities: string[]) => ({
  type: "phone_hello",
  hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
  environmentId: "machine",
  label: "Machine",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
});
const CONFIG = {
  connectionId: "slack-main", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: false,
  teamId: "T01", botUserId: "U01", authMode: "linked", unlinkedRuntimeModeCeiling: "approval-required",
  channelScope: "all", allowedChannelIds: [], botBindings: [], status: "connected",
};

function host(opts: { phone: boolean; hostSlack: boolean; command?: (frame: { type: string }) => unknown }) {
  return makeHostDouble({
    hello: hello(opts.phone ? ["host_memory", "slack_channel"] : ["host_memory"]),
    subscriptions: { subscribe_host_status: [{ ...STATUS, ...(opts.hostSlack ? { slackChannel: true } : {}) }] },
    ...(opts.command ? { command: opts.command } : {}),
  } as Parameters<typeof makeHostDouble>[0]);
}

describe("goat2 Slack channel methods (phone)", () => {
  it("are registered on the session", () => {
    expect(Object.keys(registerGoat2SlackChannelMethods())).toEqual(Object.values(GOAT2_SLACK_CHANNEL_METHODS));
    for (const name of Object.values(GOAT2_SLACK_CHANNEL_METHODS)) expect(typeof goat2Methods[name]).toBe("function");
  });

  it("a host that runs Slack but not for phones: desktop_only, and an op is never sent", async () => {
    const h = host({ phone: false, hostSlack: true });
    const [availability, op] = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return [yield* goat2SlackAvailability(wire), yield* runGoat2SlackOp(wire, { op: "get_settings" })] as const;
    }));
    expect(availability).toBe("desktop_only");
    expect(op).toMatchObject({ ok: false, reason: "desktop_only" });
    expect(h.sent.some((f) => f.type === "slack_channel")).toBe(false);
  });

  it("a host without Slack: unsupported", async () => {
    const h = host({ phone: false, hostSlack: false });
    const availability = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* goat2SlackAvailability(wire);
    }));
    expect(availability).toBe("unsupported");
  });

  it("a host that serves Slack to phones gets the op and answers with the connection", async () => {
    const h = host({
      phone: true,
      hostSlack: true,
      command: (frame) =>
        frame.type === "slack_channel"
          ? { type: "command_result", ok: true, value: { slackChannel: { config: CONFIG, linkedUsers: [], linkCode: { code: "GOAT-7X9K", expiresAt: "2026-12-05T12:15:00Z" } } } }
          : { type: "command_result", ok: true },
    });
    const [availability, op] = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return [yield* goat2SlackAvailability(wire), yield* runGoat2SlackOp(wire, { op: "issue_link_code", connectionId: "slack-main" })] as const;
    }));
    expect(availability).toBe("phone");
    expect(op).toMatchObject({ ok: true, result: { linkCode: { code: "GOAT-7X9K" }, config: { connectionId: "slack-main" } } });
    expect(h.sent.find((f) => f.type === "slack_channel")).toMatchObject({ request: { op: "issue_link_code", connectionId: "slack-main" } });
  });

  it("keeps the host's refusal message", async () => {
    const h = host({
      phone: true,
      hostSlack: true,
      command: () => ({ type: "command_result", ok: false, error: { code: "unavailable", reason: "lease_conflict", message: "Another computer holds the Slack connection.", retryable: true } }),
    });
    const op = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* runGoat2SlackOp(wire, { op: "reconnect", connectionId: "slack-main" });
    }));
    expect(op).toEqual({ ok: false, reason: "lease_conflict", message: "Another computer holds the Slack connection." });
  });

  it("redacts token-shaped text in a refusal", async () => {
    const token = ["xoxb", "1111", "abcdef"].join("-");
    const h = host({
      phone: true,
      hostSlack: true,
      command: () => ({ type: "command_result", ok: false, error: { code: "invalid", reason: "invalid_token", message: "Slack rejected " + token, retryable: false } }),
    });
    const op = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* runGoat2SlackOp(wire, { op: "get_settings" });
    }));
    expect(op).toEqual({ ok: false, reason: "invalid_token", message: "Slack rejected [redacted]" });
  });
});

