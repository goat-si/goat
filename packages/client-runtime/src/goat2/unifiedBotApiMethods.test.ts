import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import { GOAT2_BOT_API_METHODS } from "@goat2/client";
import {
  registerGoat2UnifiedBotApiMethods,
  runGoat2BotApiOp,
} from "./unifiedBotChannelMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) =>
  Effect.runPromise(Effect.scoped(effect));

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

const STATUS = {
  botId: "main",
  enabled: true,
  keyId: "key-1",
  keyHint: "gbak_AbCd",
  keyGeneration: 1,
  actsAsOwner: false,
  permissionVersion: 0,
  issuedAt: "2026-12-18T10:00:00Z",
  path: "/v1/bots/main/messages",
};

function host(command?: (frame: { type: string; request: { op: string } }) => unknown) {
  return makeHostDouble({
    hello,
    subscriptions: {},
    ...(command ? { command } : {}),
  } as Parameters<typeof makeHostDouble>[0]);
}

describe("goat2 bot_api methods (phone)", () => {
  it("registers the shared method", () => {
    expect(Object.keys(registerGoat2UnifiedBotApiMethods())).toEqual(
      Object.values(GOAT2_BOT_API_METHODS),
    );
    expect(typeof goat2Methods[GOAT2_BOT_API_METHODS.op]).toBe("function");
  });

  it("forwards status and attempts reads", async () => {
    const h = host((frame) =>
      frame.type === "bot_api"
        ? {
            type: "command_result",
            ok: true,
            value: {
              botApi: frame.request.op === "status"
                ? { kind: "status", status: STATUS }
                : { kind: "attempts", botId: "main", attempts: [] },
            },
          }
        : { type: "command_result", ok: true, value: {} },
    );
    const [status, attempts] = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return [
          yield* runGoat2BotApiOp(wire, { op: "status", botId: "main" }),
          yield* runGoat2BotApiOp(wire, { op: "list_attempts", botId: "main" }),
        ] as const;
      }),
    );
    expect(status).toMatchObject({ ok: true, result: { kind: "status", status: STATUS } });
    expect(attempts).toMatchObject({ ok: true, result: { kind: "attempts", attempts: [] } });
    expect(h.sent.filter((frame) => frame.type === "bot_api")).toHaveLength(2);
  });

  it("refuses every write before it reaches the phone socket", async () => {
    const h = host();
    const results = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return [
          yield* runGoat2BotApiOp(wire, { op: "enable", botId: "main" }),
          yield* runGoat2BotApiOp(wire, { op: "rotate_key", botId: "main" }),
          yield* runGoat2BotApiOp(wire, { op: "disable", botId: "main" }),
          yield* runGoat2BotApiOp(wire, { op: "set_acts_as_owner", botId: "main", actsAsOwner: true }),
        ] as const;
      }),
    );
    for (const result of results) expect(result).toMatchObject({ ok: false, reason: "local_ui_only" });
    expect(h.sent.some((frame) => frame.type === "bot_api")).toBe(false);
  });

  it("reports a missing answer", async () => {
    const h = host(() => ({ type: "command_result", ok: true, value: {} }));
    const result = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return yield* runGoat2BotApiOp(wire, { op: "status", botId: "main" });
      }),
    );
    expect(result).toMatchObject({ ok: false, reason: "no_answer" });
  });

  it("redacts a plaintext key from transport errors", async () => {
    const key = "gbak_TestSecret_123";
    const h = host(() => ({
      type: "command_result",
      ok: false,
      error: {
        code: "invalid_request",
        reason: "failed",
        message: `Could not process ${key}`,
        retryable: false,
      },
    }));
    const result = await run(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return yield* runGoat2BotApiOp(wire, { op: "status", botId: "main" });
      }),
    );
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.message).not.toContain(key);
      expect(result.message).toContain("[redacted]");
    }
  });
});
