import { describe, expect, it } from "vitest";
import {
  PROTOCOL_VERSION,
  ProtocolError,
  StdioProtocolServer,
  type ProtocolHandlers,
  type ProtocolResponse,
} from "../src/protocol.ts";

function createTestServer(overrides?: Partial<ProtocolHandlers>, opts?: { maxFrameBytes?: number; maxInFlight?: number }) {
  const frames: ProtocolResponse[] = [];
  const diagnostics: string[] = [];
  let shutdownHookCalls = 0;

  const handlers: ProtocolHandlers = {
    initialize: (params) => ({ protocol: PROTOCOL_VERSION, params }),
    probe: () => ({ protocol: PROTOCOL_VERSION, available: true }),
    tab_request: (params) => ({ outcome: { kind: "ok", value: params } }),
    shutdown: () => ({ ok: true }),
    ...overrides,
  };

  const server = new StdioProtocolServer({
    handlers,
    writeFrame: (line) => {
      frames.push(JSON.parse(line) as ProtocolResponse);
    },
    writeDiagnostic: (msg) => {
      diagnostics.push(msg);
    },
    onShutdownComplete: () => {
      shutdownHookCalls += 1;
    },
    ...(opts?.maxFrameBytes !== undefined ? { maxFrameBytes: opts.maxFrameBytes } : {}),
    ...(opts?.maxInFlight !== undefined ? { maxInFlight: opts.maxInFlight } : {}),
  });

  return {
    server,
    frames,
    diagnostics,
    get shutdownHookCalls() {
      return shutdownHookCalls;
    },
  };
}

describe("StdioProtocolServer", () => {
  it("handles split multibyte UTF-8 chunks, CRLF, and preserves U+2028/U+2029", async () => {
    const { server, frames } = createTestServer();
    const specialText = "hello\u2028world\u2029emoji-🚀-한국어";
    const line1 = `${JSON.stringify({ id: 1, method: "initialize", params: { note: specialText } })}\r\n`;
    const line2 = `${JSON.stringify({ id: 2, method: "probe" })}\n`;
    const bytes = Buffer.from(line1 + line2, "utf8");

    // Feed 3 bytes at a time so multibyte UTF-8 sequences and CRLF are split across chunks.
    for (let i = 0; i < bytes.length; i += 3) {
      server.pushChunk(bytes.subarray(i, i + 3));
    }
    await server.drain();

    expect(frames).toHaveLength(2);
    expect(frames[0]).toEqual({
      id: 1,
      result: { protocol: PROTOCOL_VERSION, params: { note: specialText } },
    });
    expect(frames[1]).toEqual({
      id: 2,
      result: { protocol: PROTOCOL_VERSION, available: true },
    });
  });

  it("discards oversized frames cleanly and continues parsing subsequent valid frames", async () => {
    const { server, frames, diagnostics } = createTestServer(undefined, { maxFrameBytes: 64 });
    const oversized = Buffer.from(`${JSON.stringify({ id: 1, method: "probe", params: { pad: "x".repeat(200) } })}\n`, "utf8");
    const valid = Buffer.from(`${JSON.stringify({ id: 2, method: "probe" })}\n`, "utf8");

    server.pushChunk(oversized.subarray(0, 40));
    server.pushChunk(oversized.subarray(40));
    server.pushChunk(valid);
    await server.drain();

    expect(diagnostics.some((d) => d.includes("oversized"))).toBe(true);
    expect(frames).toEqual([{ id: 2, result: { protocol: PROTOCOL_VERSION, available: true } }]);
  });

  it("drops malformed UTF-8 and invalid JSON without crashing and validates closed envelope", async () => {
    const { server, frames, diagnostics } = createTestServer();
    server.pushChunk(Buffer.from([0xff, 0xfe, 0x0a]));
    server.pushChunk(Buffer.from("{not-json\n", "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 1, method: "probe", extra: true })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 2, method: "unknown_method" })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 3, method: "probe", params: "bad" })}\n`, "utf8"));
    await server.drain();

    expect(diagnostics.length).toBeGreaterThanOrEqual(2);
    expect(frames).toEqual([
      { id: 1, error: { code: "bad_request", message: "Unknown top-level request key 'extra'." } },
      { id: 2, error: { code: "unsupported", message: "Unsupported method 'unknown_method'." } },
      { id: 3, error: { code: "bad_request", message: "Request 'params' must be a JSON object when provided." } },
    ]);
  });

  it("supports concurrent distinct ids, rejects duplicate in-flight id, and enforces concurrency cap", async () => {
    const resolvers = new Map<number, () => void>();
    const { server, frames } = createTestServer(
      {
        tab_request: (params) =>
          new Promise((resolve) => {
            const tag = typeof params["tag"] === "number" ? params["tag"] : 0;
            resolvers.set(tag, () => resolve({ tag }));
          }),
      },
      { maxInFlight: 2 },
    );

    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 10, method: "tab_request", params: { tag: 10 } })}\n`, "utf8"));
    // Duplicate in-flight id 10 -> bad_request
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 10, method: "tab_request", params: { tag: 10 } })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 11, method: "tab_request", params: { tag: 11 } })}\n`, "utf8"));
    // 3rd distinct request exceeds maxInFlight=2 -> busy
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 12, method: "tab_request", params: { tag: 12 } })}\n`, "utf8"));

    expect(server.activeRequestCount).toBe(2);
    resolvers.get(11)?.();
    resolvers.get(10)?.();
    await server.drain();

    expect(frames[0]).toEqual({
      id: 10,
      error: { code: "bad_request", message: "Request id 10 is already in flight." },
    });
    expect(frames[1]).toEqual({
      id: 12,
      error: { code: "busy", message: "Too many concurrent requests (limit 2)." },
    });
    const completedIds = frames.slice(2).map((f) => f.id).sort((a, b) => a - b);
    expect(completedIds).toEqual([10, 11]);
  });

  it("propagates ProtocolError with installHint and drains cleanly on shutdown and stdin EOF", async () => {
    let releaseWork: (() => void) | undefined;
    const ctx = createTestServer({
      probe: () => {
        throw new ProtocolError("browser_not_installed", "missing browser", "run playwright install");
      },
      tab_request: () =>
        new Promise((resolve) => {
          releaseWork = () => resolve({ done: true });
        }),
    });
    const { server, frames } = ctx;

    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 1, method: "probe" })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 2, method: "tab_request" })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 3, method: "shutdown" })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 4, method: "probe" })}\n`, "utf8"));

    releaseWork?.();
    await server.end();

    expect(frames).toContainEqual({
      id: 1,
      error: { code: "browser_not_installed", message: "missing browser", installHint: "run playwright install" },
    });
    expect(frames).toContainEqual({ id: 2, result: { done: true } });
    expect(frames).toContainEqual({ id: 3, result: { ok: true } });
    expect(frames).toContainEqual({
      id: 4,
      error: { code: "unavailable", message: "Browser helper is shutting down." },
    });
    expect(ctx.shutdownHookCalls).toBe(1);
  });
});
