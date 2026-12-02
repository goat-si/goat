import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";

import { makeAcpMcpOverAcpBridge } from "./mcpOverAcpBridge.ts";

const endpoint = "http://127.0.0.1:1/mcp";
const authorization = "Bearer bridge-test";

const initializeReply = (id: unknown, sessionId: string) =>
  new Response(JSON.stringify({ jsonrpc: "2.0", id, result: { protocolVersion: "2025-06-18" } }), {
    headers: { "content-type": "application/json", "mcp-session-id": sessionId },
  });

describe("AcpMcpOverAcpBridge connection lifecycle", () => {
  it.effect("sixteen failed disconnects leave every slot free for new connections", () =>
    Effect.gen(function* () {
      let nextConnectionId = 0;
      const deleted: Array<string | null> = [];
      const bridge = yield* makeAcpMcpOverAcpBridge({
        endpoint,
        authorization,
        allocateConnectionId: Effect.sync(() => `connection-${++nextConnectionId}`),
        fetchImplementation: async (_url, init) => {
          if (init?.method === "DELETE") {
            deleted.push(new Headers(init.headers).get("mcp-session-id"));
            return new Response(null, { status: 503 });
          }
          const request = JSON.parse(String(init?.body)) as { readonly id: number };
          return initializeReply(request.id, `session-${nextConnectionId}`);
        },
      });
      for (let index = 0; index < 16; index++) {
        const { connectionId } = yield* bridge.connect({ serverId: "goat" });
        yield* bridge.message({ connectionId, method: "initialize" });
        const failure = yield* bridge.disconnect({ connectionId }).pipe(Effect.flip);
        expect(failure.message).toContain("HTTP 503");
      }
      expect(deleted).toHaveLength(16);
      expect(yield* bridge.connect({ serverId: "goat" })).toEqual({
        connectionId: "connection-17",
      });
    }).pipe(Effect.scoped),
  );

  it.effect("a request waiting behind a stalled initialize fails after 30 seconds", () =>
    Effect.gen(function* () {
      const initializeStarted = Promise.withResolvers<AbortSignal | undefined>();
      const bridge = yield* makeAcpMcpOverAcpBridge({
        endpoint,
        authorization,
        allocateConnectionId: Effect.succeed("connection-1"),
        fetchImplementation: (_url, init) => {
          initializeStarted.resolve(init?.signal ?? undefined);
          return new Promise<Response>(() => {});
        },
      });
      const { connectionId } = yield* bridge.connect({ serverId: "goat" });
      const initialize = yield* bridge
        .message({ connectionId, method: "initialize" })
        .pipe(Effect.flip, Effect.forkChild({ startImmediately: true }));
      const signal = yield* Effect.promise(() => initializeStarted.promise);
      const queued = yield* bridge
        .message({ connectionId, method: "tools/list" })
        .pipe(Effect.flip, Effect.forkChild({ startImmediately: true }));
      yield* TestClock.adjust("30 seconds");

      expect((yield* Fiber.join(initialize)).message).toBe(
        "GOAT MCP session handshake did not finish within 30s.",
      );
      expect((yield* Fiber.join(queued)).message).toBe(
        "GOAT MCP session handshake did not finish within 30s.",
      );
      expect(signal?.aborted).toBe(true);
    }).pipe(Effect.scoped),
  );

  it.effect("closes the session issued to an initialize that was in flight at disconnect", () =>
    Effect.gen(function* () {
      const initializeStarted = Promise.withResolvers<void>();
      const initializeResponse = Promise.withResolvers<void>();
      const deletedSessions: Array<string | null> = [];
      const bridge = yield* makeAcpMcpOverAcpBridge({
        endpoint,
        authorization,
        allocateConnectionId: Effect.succeed("connection-1"),
        fetchImplementation: async (_url, init) => {
          if (init?.method === "DELETE") {
            deletedSessions.push(new Headers(init.headers).get("mcp-session-id"));
            return new Response(null, { status: 204 });
          }
          const request = JSON.parse(String(init?.body)) as { readonly id: number };
          initializeStarted.resolve();
          await initializeResponse.promise;
          return initializeReply(request.id, "test-session");
        },
      });
      const { connectionId } = yield* bridge.connect({ serverId: "goat" });
      const initialize = yield* bridge
        .message({ connectionId, method: "initialize" })
        .pipe(Effect.forkChild);
      yield* Effect.promise(() => initializeStarted.promise);
      const disconnect = yield* bridge
        .disconnect({ connectionId })
        .pipe(Effect.forkChild({ startImmediately: true }));
      initializeResponse.resolve();
      yield* Fiber.join(initialize);
      expect(yield* Fiber.join(disconnect)).toEqual({});
      expect(deletedSessions).toEqual(["test-session"]);
      yield* bridge.dispose;
      expect(deletedSessions).toEqual(["test-session"]);
    }).pipe(Effect.scoped),
  );
});
