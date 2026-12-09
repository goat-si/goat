import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import { describe, expect, it } from "vitest";
import { createProtocolHandlers } from "../src/main.ts";
import {
  PROTOCOL_VERSION,
  ProtocolError,
  StdioProtocolServer,
  type ProtocolHandlers,
  type ProtocolResponse,
} from "../src/protocol.ts";
import { createManager, OPEN_POLICY } from "./fakeBrowserFixture.ts";

function createTestServer(overrides?: Partial<ProtocolHandlers>, opts?: { maxFrameBytes?: number; maxInFlight?: number }) {
  const frames: ProtocolResponse[] = [];
  const diagnostics: string[] = [];
  let shutdownHookCalls = 0;

  const handlers: ProtocolHandlers = {
    initialize: (params) => ({ protocol: PROTOCOL_VERSION, params }),
    probe: () => ({ protocol: PROTOCOL_VERSION, available: true }),
    tab_request: (params) => ({ outcome: { kind: "ok", value: params } }),
    set_policy: () => ({ installed: true, closedTabs: 0 }),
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

  it("handles cancel notification (no id) even when maxInFlight slots are saturated, and validates cancel schema", async () => {
    const abortedTags: number[] = [];
    const seenCancelParams: Array<Record<string, unknown>> = [];
    const resolvers = new Map<number, () => void>();

    const { server, frames, diagnostics } = createTestServer(
      {
        tab_request: (params, context?: { readonly signal?: AbortSignal }) =>
          new Promise((resolve) => {
            const tag = typeof params["tag"] === "number" ? params["tag"] : 0;
            const finish = () => resolve({ tag, aborted: context?.signal?.aborted === true });
            resolvers.set(tag, finish);
            context?.signal?.addEventListener(
              "abort",
              () => {
                abortedTags.push(tag);
                finish();
              },
              { once: true },
            );
          }),
        cancel: (params: Record<string, unknown>) => {
          seenCancelParams.push(params);
          return true;
        },
      } as Partial<ProtocolHandlers>,
      { maxInFlight: 2 },
    );

    // Fill all 2 in-flight slots.
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 1, method: "tab_request", params: { tag: 1 } })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 2, method: "tab_request", params: { tag: 2 } })}\n`, "utf8"));
    expect(server.activeRequestCount).toBe(2);

    // Invalid cancel notifications must be dropped silently (diagnostic only, no stdout frame).
    server.pushChunk(Buffer.from(`${JSON.stringify({ method: "cancel", params: {} })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ method: "cancel", params: { wireId: 1, extra: true } })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ method: "cancel", params: { wireId: 1 }, extraTop: 1 })}\n`, "utf8"));
    expect(frames).toHaveLength(0);
    expect(diagnostics.length).toBeGreaterThanOrEqual(3);

    // Invalid cancel request WITH numeric id must return bad_request error even when slots are saturated.
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 50, method: "cancel", params: {} })}\n`, "utf8"));
    expect(frames).toContainEqual({
      id: 50,
      error: expect.objectContaining({ code: "bad_request" }),
    });

    // Valid cancel notification (no id) with wireId MUST bypass maxInFlight cap, abort ONLY that
    // wireId's controller (without falling through to unscoped requestId handler), and emit NO stdout frame.
    server.pushChunk(Buffer.from(`${JSON.stringify({ method: "cancel", params: { wireId: 1, requestId: "req-1" } })}\n`, "utf8"));
    expect(abortedTags).toEqual([1]);
    expect(seenCancelParams).toEqual([]);

    // Cancel notification without wireId forwards requestId/threadKey to handlers.cancel.
    server.pushChunk(
      Buffer.from(`${JSON.stringify({ method: "cancel", params: { requestId: "req-only", threadKey: "env:t1" } })}\n`, "utf8"),
    );
    expect(seenCancelParams).toEqual([{ requestId: "req-only", threadKey: "env:t1" }]);

    // Valid cancel request WITH numeric id returns { ok: true, cancelled: true }.
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 51, method: "cancel", params: { wireId: 2 } })}\n`, "utf8"));
    expect(abortedTags).toEqual([1, 2]);
    expect(frames).toContainEqual({ id: 51, result: { ok: true, cancelled: true } });

    await server.drain();

    // Only frames for id 50, 51, 1, 2 (zero frame for the id-less cancel notification).
    expect(frames.map((f) => f.id).sort((a, b) => a - b)).toEqual([1, 2, 50, 51]);
    expect(frames).toContainEqual({ id: 1, result: { tag: 1, aborted: true } });
    expect(frames).toContainEqual({ id: 2, result: { tag: 2, aborted: true } });

    // Cancel also bypasses shuttingDown so an in-flight request blocking shutdown can be aborted.
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 3, method: "tab_request", params: { tag: 3 } })}\n`, "utf8"));
    server.pushChunk(Buffer.from(`${JSON.stringify({ id: 4, method: "shutdown" })}\n`, "utf8"));
    expect(server.isShuttingDown).toBe(true);
    server.pushChunk(Buffer.from(`${JSON.stringify({ method: "cancel", params: { wireId: 3 } })}\n`, "utf8"));
    await server.drain();
    expect(abortedTags).toEqual([1, 2, 3]);
    expect(frames).toContainEqual({ id: 3, result: { tag: 3, aborted: true } });
    expect(frames).toContainEqual({ id: 4, result: { ok: true } });
  });
});

function createWiredProtocolServer() {
  const { manager, harness } = createManager();
  const frames: ProtocolResponse[] = [];
  const diagnostics: string[] = [];

  const server = new StdioProtocolServer({
    handlers: createProtocolHandlers(manager),
    writeFrame: (line) => {
      frames.push(JSON.parse(line) as ProtocolResponse);
    },
    writeDiagnostic: (msg) => {
      diagnostics.push(msg);
    },
    onShutdownComplete: async () => {
      await manager.shutdown();
    },
  });

  const send = (payload: Record<string, unknown>) => {
    server.pushChunk(Buffer.from(`${JSON.stringify(payload)}\n`, "utf8"));
  };

  return { server, manager, harness, frames, diagnostics, send };
}

describe("StdioProtocolServer + TabManager protocol security", () => {
  it("initialize accepts valid allowedUploadRoots (string[]) and rejects non-string-array with bad_request", async () => {
    const { server, manager, frames, send } = createWiredProtocolServer();
    try {
      send({ id: 1, method: "initialize", params: { protocol: PROTOCOL_VERSION, allowedUploadRoots: ["/tmp/uploads", "/var/tmp"] } });
      send({ id: 2, method: "initialize", params: { allowedUploadRoots: [] } });
      send({ id: 3, method: "initialize", params: { allowedUploadRoots: "/tmp/uploads" } });
      send({ id: 4, method: "initialize", params: { allowedUploadRoots: ["/tmp/uploads", 42] } });
      send({ id: 5, method: "initialize", params: { allowedUploadRoots: { root: "/tmp/uploads" } } });
      send({ id: 6, method: "initialize", params: { allowedUploadRoots: null } });
      await server.drain();

      const byId = new Map(frames.map((frame) => [frame.id, frame]));

      const ok1 = byId.get(1);
      expect(ok1 && "result" in ok1 ? ok1.result : undefined).toMatchObject({
        protocol: PROTOCOL_VERSION,
        browserAvailable: true,
      });

      const ok2 = byId.get(2);
      expect(ok2 && "result" in ok2 ? ok2.result : undefined).toMatchObject({
        protocol: PROTOCOL_VERSION,
        browserAvailable: true,
      });

      for (const badId of [3, 4, 5, 6]) {
        expect(byId.get(badId)).toEqual({
          id: badId,
          error: {
            code: "bad_request",
            message: "'allowedUploadRoots' must be an array of strings.",
          },
        });
      }
    } finally {
      await manager.shutdown();
    }
  });

  it("tab_request accepts valid allowedUploadRoots (string[]) and rejects non-string-array with bad_request", async () => {
    const { server, manager, frames, send } = createWiredProtocolServer();
    try {
      send({
        id: 1,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-valid-roots",
          threadKey: "env:t1",
          allowedUploadRoots: ["/tmp/uploads"],
          request: { op: "list_tabs" },
        },
      });
      send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-bad-string",
          threadKey: "env:t1",
          allowedUploadRoots: "/tmp/uploads",
          request: { op: "list_tabs" },
        },
      });
      send({
        id: 3,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-bad-mixed",
          threadKey: "env:t1",
          allowedUploadRoots: ["/tmp/uploads", 123],
          request: { op: "list_tabs" },
        },
      });
      send({
        id: 4,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-bad-obj",
          threadKey: "env:t1",
          allowedUploadRoots: {},
          request: { op: "list_tabs" },
        },
      });
      await server.drain();

      const byId = new Map(frames.map((frame) => [frame.id, frame]));

      expect(byId.get(1)).toEqual({
        id: 1,
        result: { outcome: { kind: "ok", value: { tabs: [] } } },
      });

      for (const badId of [2, 3, 4]) {
        expect(byId.get(badId)).toEqual({
          id: badId,
          error: {
            code: "bad_request",
            message: "'allowedUploadRoots' must be an array of strings.",
          },
        });
      }
    } finally {
      await manager.shutdown();
    }
  });

  it("tab_request upload fails closed when allowedUploadRoots is omitted and succeeds when authorized", async () => {
    const tmpRoot = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-proto-upload-"));
    const uploadFile = NodePath.join(tmpRoot, "doc.txt");
    NodeFs.writeFileSync(uploadFile, "hello upload");
    const canonicalFile = NodeFs.realpathSync(uploadFile);

    const { server, manager, harness, frames, send } = createWiredProtocolServer();
    try {
      send({
        id: 1,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-open",
          threadKey: "env:t1",
          request: { op: "open", url: "https://example.test/" },
        },
      });
      await server.drain();

      const openFrame = frames.find((f) => f.id === 1);
      expect(openFrame && "result" in openFrame).toBe(true);
      const tabRef =
        openFrame && "result" in openFrame
          ? (openFrame.result as { outcome?: { tabRef?: Record<string, unknown> } }).outcome?.tabRef
          : undefined;
      expect(tabRef).toBeDefined();

      // Upload without allowedUploadRoots (neither in initialize nor tab_request) -> fails closed
      send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-upload-omitted",
          threadKey: "env:t1",
          request: {
            op: "upload",
            tabRef,
            target: { kind: "selector", selector: "#file-input" },
            files: [uploadFile],
          },
        },
      });
      await server.drain();

      expect(frames.find((f) => f.id === 2)).toEqual({
        id: 2,
        result: {
          outcome: { kind: "refused", reason: "params_not_allowed" },
        },
      });
      expect(harness.pages[0]?.actions.some((a) => a.startsWith("upload:"))).toBe(false);

      // Upload with per-request allowedUploadRoots authorizing the file's root -> succeeds
      send({
        id: 3,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-upload-allowed",
          threadKey: "env:t1",
          allowedUploadRoots: [tmpRoot],
          request: {
            op: "upload",
            tabRef,
            target: { kind: "selector", selector: "#file-input" },
            files: [uploadFile],
          },
        },
      });
      await server.drain();

      expect(frames.find((f) => f.id === 3)).toEqual({
        id: 3,
        result: {
          outcome: {
            kind: "ok",
            receipt: { kind: "dispatched", requestId: "req-upload-allowed" },
          },
        },
      });
      const uploadAction = harness.pages[0]?.actions.find((a) => a.startsWith("upload:1:"));
      expect(uploadAction).toBeDefined();
      const stagedPath = uploadAction?.slice("upload:1:".length) ?? "";
      expect(NodePath.basename(stagedPath)).toBe(NodePath.basename(canonicalFile));
      expect(NodeFs.readFileSync(stagedPath, "utf8")).toBe("hello upload");

      // Configure default allowedUploadRoots via initialize, then upload omitting per-request roots -> succeeds
      send({
        id: 4,
        method: "initialize",
        params: { allowedUploadRoots: [tmpRoot] },
      });
      await server.drain();

      send({
        id: 5,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-upload-via-init",
          threadKey: "env:t1",
          request: {
            op: "upload",
            tabRef,
            target: { kind: "selector", selector: "#file-input" },
            files: [uploadFile],
          },
        },
      });
      await server.drain();

      expect(frames.find((f) => f.id === 5)).toEqual({
        id: 5,
        result: {
          outcome: {
            kind: "ok",
            receipt: { kind: "dispatched", requestId: "req-upload-via-init" },
          },
        },
      });

      // Per-request empty allowedUploadRoots overrides initialize default and fails closed
      send({
        id: 6,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-upload-override-empty",
          threadKey: "env:t1",
          allowedUploadRoots: [],
          request: {
            op: "upload",
            tabRef,
            target: { kind: "selector", selector: "#file-input" },
            files: [uploadFile],
          },
        },
      });
      await server.drain();

      expect(frames.find((f) => f.id === 6)).toEqual({
        id: 6,
        result: {
          outcome: { kind: "refused", reason: "params_not_allowed" },
        },
      });
    } finally {
      await manager.shutdown();
      NodeFs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  });

  it("tab_request open to http://169.254.169.254/latest/meta-data/ is refused params_not_allowed before browser launch", async () => {
    const { server, manager, harness, frames, send } = createWiredProtocolServer();
    try {
      expect(harness.launches).toBe(0);
      send({
        id: 1,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-imds-open",
          threadKey: "env:t1",
          request: { op: "open", url: "http://169.254.169.254/latest/meta-data/" },
        },
      });
      await server.drain();

      expect(frames).toEqual([
        {
          id: 1,
          result: {
            outcome: { kind: "refused", reason: "params_not_allowed" },
          },
        },
      ]);
      expect(harness.launches).toBe(0);
      expect(manager.isBrowserRunning).toBe(false);
      expect(manager.openTabCount).toBe(0);
    } finally {
      await manager.shutdown();
    }
  });
});
