// @effect-diagnostics nodeBuiltinImport:off - The bridge reads a native stdin stream.
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";
import * as NodeStream from "node:stream";

import { callAcpMcpTool, listAcpMcpTools, runAcpMcpStdioBridge } from "./AcpMcpStdioBridge.ts";

interface Sent {
  readonly method: string;
  readonly headers: Headers;
  readonly body: { readonly id?: unknown; readonly method?: string } | null;
  readonly signal: AbortSignal | undefined;
}

type Answer = (request: Sent) => Promise<Response> | Response;

const initializeReply = (id: unknown) =>
  Response.json(
    { jsonrpc: "2.0", id, result: { protocolVersion: "2025-06-18" } },
    { headers: { "mcp-session-id": "session-42" } },
  );

/** A fake GOAT /mcp endpoint that opens session-42 and records every request. */
function fakeEndpoint(answer: Answer) {
  const sent: Array<Sent> = [];
  const fetchImplementation = async (_url: string, init?: RequestInit) => {
    const request: Sent = {
      method: init?.method ?? "GET",
      headers: new Headers(init?.headers),
      body: typeof init?.body === "string" ? JSON.parse(init.body) : null,
      signal: init?.signal ?? undefined,
    };
    sent.push(request);
    return answer(request);
  };
  const deleted = () =>
    sent
      .filter((request) => request.method === "DELETE")
      .map((r) => r.headers.get("mcp-session-id"));
  const posts = () => sent.filter((request) => request.method === "POST");
  return { sent, fetchImplementation, deleted, posts };
}

/** Answers the handshake and DELETE; everything else goes to `call`. */
const session =
  (call: Answer): Answer =>
  (request) => {
    if (request.method === "DELETE") return new Response(null, { status: 204 });
    if (request.body?.method === "initialize") return initializeReply(request.body.id);
    if (request.body?.method === "notifications/initialized") {
      return new Response(null, { status: 202 });
    }
    return call(request);
  };

const never = () => new Promise<Response>(() => {});

function stdioBridge(answer: Answer, limits: { readonly maxConcurrentRequests?: number } = {}) {
  const endpoint = fakeEndpoint(answer);
  const input = new NodeStream.PassThrough();
  const written: Array<{
    readonly id?: unknown;
    readonly error?: { code: number; message: string };
  }> = [];
  const parseErrorWritten = Deferred.makeUnsafe<void>();
  const bridge = runAcpMcpStdioBridge({
    endpoint: "http://127.0.0.1:1/mcp",
    authorization: "Bearer bridge-test",
    input,
    output: {
      write: (chunk: string) => {
        const message = JSON.parse(chunk);
        written.push(message);
        if (message.error?.code === -32700) Deferred.doneUnsafe(parseErrorWritten, Effect.void);
      },
    },
    fetchImplementation: endpoint.fetchImplementation,
    ...limits,
  });
  const send = (message: unknown) => input.write(`${JSON.stringify(message)}\n`);
  // Lines dispatch in order, so the parse error's reply proves every earlier line was dispatched.
  const dispatched = Effect.suspend(() => {
    input.write("{not-json}\n");
    return Deferred.await(parseErrorWritten);
  });
  return { ...endpoint, input, written, bridge, send, dispatched };
}

const toolCall = { tool: "goat_thread_list", arguments: {} } as const;

describe("AcpMcpStdioBridge session lifecycle", () => {
  it.effect("a one-shot tool call ends its HTTP session when it succeeds", () =>
    Effect.gen(function* () {
      const endpoint = fakeEndpoint(
        session((request) => Response.json({ jsonrpc: "2.0", id: request.body?.id, result: {} })),
      );
      const result = yield* callAcpMcpTool({
        endpoint: "http://127.0.0.1:1/mcp",
        authorization: "Bearer bridge-test",
        ...toolCall,
        fetchImplementation: endpoint.fetchImplementation,
      });
      expect(result).toEqual({});
      expect(endpoint.deleted()).toEqual(["session-42"]);
    }),
  );

  it.effect("a one-shot tool call ends its HTTP session when the call fails", () =>
    Effect.gen(function* () {
      const endpoint = fakeEndpoint(session(() => new Response("broken", { status: 500 })));
      const error = yield* callAcpMcpTool({
        endpoint: "http://127.0.0.1:1/mcp",
        authorization: "Bearer bridge-test",
        ...toolCall,
        fetchImplementation: endpoint.fetchImplementation,
      }).pipe(Effect.asVoid, Effect.flip);
      expect(error).toMatchObject({ kind: "http", status: 500 });
      expect(endpoint.deleted()).toEqual(["session-42"]);
    }),
  );

  it.effect("a tool listing ends its HTTP session", () =>
    Effect.gen(function* () {
      const endpoint = fakeEndpoint(
        session((request) =>
          Response.json({ jsonrpc: "2.0", id: request.body?.id, result: { tools: [] } }),
        ),
      );
      const listed = yield* listAcpMcpTools({
        endpoint: "http://127.0.0.1:1/mcp",
        authorization: "Bearer bridge-test",
        fetchImplementation: endpoint.fetchImplementation,
      });
      expect(listed).toEqual([]);
      expect(endpoint.deleted()).toEqual(["session-42"]);
    }),
  );

  it.effect("a DELETE the endpoint never answers holds the call for at most 2 s", () =>
    Effect.gen(function* () {
      const deleteStarted = yield* Deferred.make<AbortSignal | undefined>();
      const endpoint = fakeEndpoint((request) => {
        if (request.method !== "DELETE") {
          return session((call) =>
            Response.json({ jsonrpc: "2.0", id: call.body?.id, result: {} }),
          )(request);
        }
        Deferred.doneUnsafe(deleteStarted, Effect.succeed(request.signal));
        return never();
      });
      const call = yield* callAcpMcpTool({
        endpoint: "http://127.0.0.1:1/mcp",
        authorization: "Bearer bridge-test",
        ...toolCall,
        fetchImplementation: endpoint.fetchImplementation,
      }).pipe(Effect.forkChild);
      const signal = yield* Deferred.await(deleteStarted);
      yield* TestClock.adjust(2_000);
      expect(yield* Fiber.join(call)).toEqual({});
      expect(signal?.aborted).toBe(true);
    }),
  );

  it.effect("the stdio bridge ends its HTTP session when stdin closes", () =>
    Effect.gen(function* () {
      const harness = stdioBridge(session(() => new Response(null, { status: 202 })));
      const fiber = yield* Effect.forkChild(harness.bridge);
      harness.send({ jsonrpc: "2.0", id: 1, method: "initialize" });
      harness.input.end();
      yield* Fiber.join(fiber);
      expect(harness.written.map((message) => message.id)).toEqual([1]);
      expect(harness.sent.at(-1)?.method).toBe("DELETE");
      expect(harness.deleted()).toEqual(["session-42"]);
      expect(harness.sent.at(-1)?.headers.get("authorization")).toBe("Bearer bridge-test");
    }),
  );
});

describe("AcpMcpStdioBridge deadlines and limits", () => {
  it.effect("a stalled initialize fails, with the requests queued behind it, after 30 s", () =>
    Effect.gen(function* () {
      const initializeStarted = yield* Deferred.make<AbortSignal | undefined>();
      const harness = stdioBridge((request) => {
        Deferred.doneUnsafe(initializeStarted, Effect.succeed(request.signal));
        return never();
      });
      const fiber = yield* Effect.forkChild(harness.bridge);
      harness.send({ jsonrpc: "2.0", id: 1, method: "initialize" });
      harness.send({ jsonrpc: "2.0", id: 2, method: "tools/list" });
      const signal = yield* Deferred.await(initializeStarted);
      yield* harness.dispatched;
      yield* TestClock.adjust(30_000);
      harness.input.end();
      yield* Fiber.join(fiber);

      const replies = harness.written.filter((message) => message.id !== null);
      expect(replies).toEqual([
        {
          jsonrpc: "2.0",
          id: 1,
          error: {
            code: -32603,
            message: "GOAT MCP bridge request failed: GOAT MCP endpoint did not answer within 30s.",
          },
        },
        {
          jsonrpc: "2.0",
          id: 2,
          error: { code: -32603, message: "GOAT MCP session handshake did not complete." },
        },
      ]);
      expect(signal?.aborted).toBe(true);
      expect(harness.posts().map((request) => request.body?.method)).toEqual(["initialize"]);
    }),
  );

  it.effect("a request the endpoint never answers fails after 60 s; a tool call may run on", () =>
    Effect.gen(function* () {
      const started = new Map<string, AbortSignal | undefined>();
      const bothStarted = yield* Deferred.make<void>();
      const harness = stdioBridge((request) => {
        started.set(String(request.body?.method), request.signal);
        if (started.size === 2) Deferred.doneUnsafe(bothStarted, Effect.void);
        return never();
      });
      const fiber = yield* Effect.forkChild(harness.bridge);
      harness.send({ jsonrpc: "2.0", id: 2, method: "tools/list" });
      harness.send({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "wait" } });
      yield* Deferred.await(bothStarted);
      yield* TestClock.adjust(60_000);

      expect(harness.written).toEqual([
        {
          jsonrpc: "2.0",
          id: 2,
          error: {
            code: -32603,
            message: "GOAT MCP bridge request failed: GOAT MCP endpoint did not answer within 60s.",
          },
        },
      ]);
      expect(started.get("tools/list")?.aborted).toBe(true);
      expect(started.get("tools/call")?.aborted).toBe(false);
      yield* Fiber.interrupt(fiber);
    }),
  );

  it.effect.each([
    ["HTTP 503", () => new Response("unavailable", { status: 503 }), "HTTP 503"],
    [
      "a dropped connection",
      () => Promise.reject(new TypeError("fetch failed")),
      "GOAT MCP bridge request failed: fetch failed",
    ],
  ] as const)("answers a request at once when the endpoint returns %s", ([, answer, message]) =>
    Effect.gen(function* () {
      const harness = stdioBridge(answer);
      const fiber = yield* Effect.forkChild(harness.bridge);
      harness.send({ jsonrpc: "2.0", id: 5, method: "tools/call", params: { name: "x" } });
      harness.input.end();
      yield* Fiber.join(fiber);
      expect(harness.written).toHaveLength(1);
      expect(harness.written[0]).toMatchObject({ id: 5, error: { code: -32603 } });
      expect(harness.written[0]?.error?.message).toContain(message);
    }),
  );

  it.effect("refuses a request past the concurrency cap and still relays responses", () =>
    Effect.gen(function* () {
      const threePosts = yield* Deferred.make<void>();
      let posts = 0;
      const harness = stdioBridge(
        (request) => {
          if (++posts === 3) Deferred.doneUnsafe(threePosts, Effect.void);
          return request.body?.method === "tools/call"
            ? never()
            : new Response(null, { status: 202 });
        },
        { maxConcurrentRequests: 2 },
      );
      const fiber = yield* Effect.forkChild(harness.bridge);
      for (const id of [1, 2, 3]) {
        harness.send({ jsonrpc: "2.0", id, method: "tools/call", params: { name: "wait" } });
      }
      harness.send({ jsonrpc: "2.0", id: "server-1", result: { action: "accept" } });
      yield* harness.dispatched;
      yield* Deferred.await(threePosts);

      expect(harness.written.filter((message) => message.id !== null)).toEqual([
        {
          jsonrpc: "2.0",
          id: 3,
          error: { code: -32000, message: "GOAT MCP bridge already has 2 requests in flight." },
        },
      ]);
      expect(
        harness
          .posts()
          .map((request) => request.body?.id)
          .toSorted(),
      ).toEqual([1, 2, "server-1"].toSorted());
      yield* Fiber.interrupt(fiber);
    }),
  );
});
