import { describe, expect, it } from "vitest";
import { createProtocolHandlers } from "../src/main.ts";
import { evaluateExpressionWithTermination } from "../src/pageAdapter.ts";
import { StdioProtocolServer, type ProtocolResponse } from "../src/protocol.ts";
import { runWithSubframeSettleRetry, ScreenshotRedactionError } from "../src/screenshotRedaction.ts";
import { createManager, OPEN_POLICY, type FakePage } from "./fakeBrowserFixture.ts";

function createWiredCancelServer() {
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

async function openTestTab(
  ctx: ReturnType<typeof createWiredCancelServer>,
  wireId: number,
  requestId: string,
  threadKey = "env:t1",
): Promise<{ tabRef: Record<string, unknown>; page: FakePage }> {
  ctx.send({
    id: wireId,
    method: "tab_request",
    params: {
      browserPolicy: OPEN_POLICY,
      id: requestId,
      threadKey,
      request: { op: "open", url: "https://example.test/" },
    },
  });
  await ctx.server.drain();
  const frame = ctx.frames.find((f) => f.id === wireId);
  if (!frame || !("result" in frame)) {
    throw new Error(`Expected open result for wireId=${wireId}`);
  }
  const tabRef = (frame.result as { outcome?: { tabRef?: Record<string, unknown> } }).outcome?.tabRef;
  if (!tabRef) {
    throw new Error("Expected tabRef in open outcome");
  }
  const page = ctx.harness.pages[ctx.harness.pages.length - 1];
  if (!page) {
    throw new Error("Expected FakePage instance");
  }
  return { tabRef, page };
}

describe("browser-helper cancel protocol", () => {
  it("cancelling a queued tab_request behind an active op returns refused(expired) without running it or latching unknownEffect", async () => {
    const ctx = createWiredCancelServer();
    try {
      const { tabRef, page } = await openTestTab(ctx, 1, "req-open");

      let clickStarted!: () => void;
      const clickStartedPromise = new Promise<void>((r) => {
        clickStarted = r;
      });
      let releaseFirstClick!: () => void;
      const firstClickGate = new Promise<void>((r) => {
        releaseFirstClick = r;
      });

      page.mouseClickHook = async () => {
        clickStarted();
        await firstClickGate;
      };

      // Op 1: active click holding tab.opChain
      ctx.send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-click-active",
          threadKey: "env:t1",
          request: { op: "click", tabRef, target: { kind: "point", point: { x: 10, y: 10 } } },
        },
      });
      await clickStartedPromise;

      // Op 2: queued behind Op 1 on the same tab
      ctx.send({
        id: 3,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-queued-press",
          threadKey: "env:t1",
          request: { op: "press_key", tabRef, key: "Enter" },
        },
      });

      // Cancel Op 2 via notification while Op 1 is still active.
      ctx.send({
        method: "cancel",
        params: { wireId: 3, requestId: "req-queued-press" },
      });

      // Release Op 1 and drain.
      releaseFirstClick();
      await ctx.server.drain();

      const queuedFrame = ctx.frames.find((f) => f.id === 3);
      expect(queuedFrame).toEqual({
        id: 3,
        result: { outcome: { kind: "refused", reason: "expired" } },
      });
      // Queued key press must NEVER have touched the page.
      expect(page.actions.some((a) => a.startsWith("key:"))).toBe(false);

      // Verify unknownEffect was NOT latched: another mutation succeeds immediately without needing observe/status.
      page.mouseClickHook = null;
      ctx.send({
        id: 4,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-after-queued-cancel",
          threadKey: "env:t1",
          request: { op: "press_key", tabRef, key: "Tab" },
        },
      });
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 4)).toEqual({
        id: 4,
        result: {
          outcome: {
            kind: "ok",
            receipt: { kind: "dispatched", requestId: "req-after-queued-cancel" },
          },
        },
      });
    } finally {
      await ctx.manager.shutdown();
    }
  });

  it("cancelling a long wait_for returns refused(expired) immediately instead of waiting for timeoutMs", async () => {
    const ctx = createWiredCancelServer();
    try {
      const { tabRef } = await openTestTab(ctx, 1, "req-open-wait");

      const startedAt = Date.now();
      ctx.send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-long-wait",
          threadKey: "env:t1",
          budgetMs: 25_000,
          request: {
            op: "wait_for",
            tabRef,
            timeoutMs: 20_000,
            condition: { text: "text-that-never-appears" },
          },
        },
      });

      // Let wait_for enter its poll sleep, then cancel by notification.
      await new Promise((r) => setTimeout(r, 30));
      ctx.send({
        method: "cancel",
        params: { wireId: 2, requestId: "req-long-wait" },
      });

      await ctx.server.drain();
      const elapsed = Date.now() - startedAt;

      expect(elapsed).toBeLessThan(2_000);
      expect(ctx.frames.find((f) => f.id === 2)).toEqual({
        id: 2,
        result: { outcome: { kind: "refused", reason: "expired" } },
      });
    } finally {
      await ctx.manager.shutdown();
    }
  });

  it("cancelling multi-step set_value after mouseClick stops remaining steps, returns unknown(lost_channel), latches unknownEffect, and records receipt", async () => {
    const ctx = createWiredCancelServer();
    try {
      const { tabRef, page } = await openTestTab(ctx, 1, "req-open-setval");

      let releaseClick!: () => void;
      const clickEntered = new Promise<void>((resolve) => {
        page.mouseClickHook = async () => {
          resolve();
          await new Promise<void>((r) => {
            releaseClick = r;
          });
        };
      });

      ctx.send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-setval-cancel",
          threadKey: "env:t1",
          request: {
            op: "set_value",
            tabRef,
            target: { kind: "point", point: { x: 40, y: 40 } },
            text: "should-never-be-typed",
          },
        },
      });

      await clickEntered;
      // Cancel while first side-effecting step (mouseClick) is in flight.
      ctx.send({
        method: "cancel",
        params: { wireId: 2, requestId: "req-setval-cancel" },
      });
      releaseClick();
      await ctx.server.drain();

      expect(ctx.frames.find((f) => f.id === 2)).toEqual({
        id: 2,
        result: { outcome: { kind: "unknown", reason: "lost_channel" } },
      });
      // Subsequent steps (select-all key, Backspace, insertText) MUST NOT run!
      expect(page.actions).toContain("click:40,40");
      expect(page.actions.some((a) => a.startsWith("key:"))).toBe(false);
      expect(page.actions.some((a) => a.startsWith("insert:"))).toBe(false);

      // Receipt ledger must record { kind: "unknown", reason: "lost_channel" }.
      ctx.send({
        id: 3,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-receipt-check",
          threadKey: "env:t1",
          request: { op: "receipt", requestId: "req-setval-cancel" },
        },
      });
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 3)).toEqual({
        id: 3,
        result: { outcome: { kind: "unknown", reason: "lost_channel" } },
      });

      // Tab guard must have latched unknownEffect (next mutation refused 'unavailable' until observe/status).
      page.mouseClickHook = null;
      ctx.send({
        id: 4,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-blocked-by-latch",
          threadKey: "env:t1",
          request: { op: "press_key", tabRef, key: "Enter" },
        },
      });
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 4)).toEqual({
        id: 4,
        result: { outcome: { kind: "refused", reason: "unavailable" } },
      });

      // Calling status clears the unknownEffect latch, allowing subsequent mutations to succeed.
      ctx.send({
        id: 5,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-clear-latch",
          threadKey: "env:t1",
          request: { op: "status", tabRef },
        },
      });
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 5)).toMatchObject({
        id: 5,
        result: { outcome: { kind: "ok" } },
      });

      ctx.send({
        id: 6,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-after-clear-latch",
          threadKey: "env:t1",
          request: { op: "press_key", tabRef, key: "Enter" },
        },
      });
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 6)).toEqual({
        id: 6,
        result: {
          outcome: {
            kind: "ok",
            receipt: { kind: "dispatched", requestId: "req-after-clear-latch" },
          },
        },
      });
    } finally {
      await ctx.manager.shutdown();
    }
  });

  it("cancelling multi-segment drag after segment 1 stops remaining segments and returns unknown(lost_channel)", async () => {
    const ctx = createWiredCancelServer();
    try {
      const { tabRef, page } = await openTestTab(ctx, 1, "req-open-drag");

      let segCount = 0;
      const origDrag = page.mouseDrag.bind(page);
      page.mouseDrag = async (from, to) => {
        segCount += 1;
        await origDrag(from, to);
        if (segCount === 1) {
          ctx.send({ method: "cancel", params: { requestId: "req-drag-cancel" } });
        }
      };

      ctx.send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-drag-cancel",
          threadKey: "env:t1",
          request: {
            op: "drag",
            tabRef,
            path: [
              { x: 10, y: 10 },
              { x: 50, y: 50 },
              { x: 90, y: 90 },
              { x: 130, y: 130 },
            ],
          },
        },
      });
      await ctx.server.drain();

      expect(segCount).toBe(1);
      expect(ctx.frames.find((f) => f.id === 2)).toEqual({
        id: 2,
        result: { outcome: { kind: "unknown", reason: "lost_channel" } },
      });
    } finally {
      await ctx.manager.shutdown();
    }
  });

  it("cancelling an in-flight evaluate triggers terminateExecution immediately and returns unknown(lost_channel)", async () => {
    // 1) Unit test of evaluateExpressionWithTermination with AbortSignal.
    const ac = new AbortController();
    let terminated = false;
    const startedAt = Date.now();
    const evalPromise = evaluateExpressionWithTermination({
      evaluate: () => new Promise(() => undefined), // never settles
      terminate: async () => {
        terminated = true;
      },
      timeoutMs: 25_000,
      signal: ac.signal,
    } as Parameters<typeof evaluateExpressionWithTermination>[0]);

    await new Promise((r) => setTimeout(r, 20));
    ac.abort();
    const evalRes = await evalPromise;
    expect(Date.now() - startedAt).toBeLessThan(2_000);
    expect(terminated).toBe(true);
    expect(evalRes).toEqual({ ok: false, reason: "expired" });

    // 2) End-to-end through StdioProtocolServer + TabManager.
    const ctx = createWiredCancelServer();
    try {
      const { tabRef, page } = await openTestTab(ctx, 1, "req-open-eval");

      let terminateCalled = false;
      let evalEntered!: () => void;
      const evalEnteredPromise = new Promise<void>((r) => {
        evalEntered = r;
      });

      page.evaluateExpression = (expression, timeoutMs, signal?: AbortSignal) => {
        page.actions.push(`eval:${expression}`);
        evalEntered();
        return evaluateExpressionWithTermination({
          evaluate: () => new Promise(() => undefined),
          terminate: async () => {
            terminateCalled = true;
          },
          timeoutMs,
          ...(signal ? { signal } : {}),
        } as Parameters<typeof evaluateExpressionWithTermination>[0]);
      };

      const start = Date.now();
      ctx.send({
        id: 2,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "req-eval-cancel",
          threadKey: "env:t1",
          budgetMs: 25_000,
          request: { op: "evaluate", tabRef, expression: "while (true) {}" },
        },
      });
      await evalEnteredPromise;
      ctx.send({
        method: "cancel",
        params: { wireId: 2, requestId: "req-eval-cancel" },
      });
      await ctx.server.drain();

      expect(Date.now() - start).toBeLessThan(2_000);
      expect(terminateCalled).toBe(true);
      expect(ctx.frames.find((f) => f.id === 2)).toEqual({
        id: 2,
        result: { outcome: { kind: "unknown", reason: "lost_channel" } },
      });
    } finally {
      await ctx.manager.shutdown();
    }
  });

  it("cancelling open before goto cleans up half-created page and returns refused(expired)", async () => {
    const { TabManager } = await import("../src/tabManager.ts");
    const { createFakeBrowserHarness } = await import("./fakeBrowserFixture.ts");
    const harness = createFakeBrowserHarness();
    let newPageEntered!: () => void;
    const newPageEnteredPromise = new Promise<void>((r) => {
      newPageEntered = r;
    });
    let releaseNewPage!: () => void;
    const newPageGate = new Promise<void>((r) => {
      releaseNewPage = r;
    });

    const mgr = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: async (opts) => {
        const browser = await harness.launcher(opts);
        return {
          ...browser,
          async newContext(ctxOpts) {
            const bctx = await browser.newContext(ctxOpts);
            return {
              ...bctx,
              async newPage() {
                const p = await bctx.newPage();
                newPageEntered();
                await newPageGate;
                return p;
              },
            };
          },
        };
      },
    });
    const frames: ProtocolResponse[] = [];
    const server = new StdioProtocolServer({
      handlers: createProtocolHandlers(mgr),
      writeFrame: (line) => frames.push(JSON.parse(line) as ProtocolResponse),
    });

    try {
      server.pushChunk(
        Buffer.from(
          `${JSON.stringify({
            id: 9,
            method: "tab_request",
            params: {
              browserPolicy: OPEN_POLICY,
              id: "req-open-before-goto",
              threadKey: "env:t1",
              budgetMs: 25_000,
              request: { op: "open", url: "https://example.test/" },
            },
          })}\n`,
          "utf8",
        ),
      );
      await newPageEnteredPromise;
      server.pushChunk(
        Buffer.from(
          `${JSON.stringify({
            method: "cancel",
            params: { wireId: 9, requestId: "req-open-before-goto" },
          })}\n`,
          "utf8",
        ),
      );
      releaseNewPage();
      await server.drain();

      expect(frames).toEqual([
        { id: 9, result: { outcome: { kind: "refused", reason: "expired" } } },
      ]);
      expect(mgr.openTabCount).toBe(0);
      expect(harness.pages[0]?.closed).toBe(true);
      expect(harness.pages[0]?.actions).toEqual([]);
    } finally {
      await mgr.shutdown();
    }
  });

  it("cancelling open during goto sends Page.stopLoading, closes half-opened tab, and returns unknown(lost_channel)", async () => {
    let gotoEntered!: () => void;
    const gotoEnteredPromise = new Promise<void>((r) => {
      gotoEntered = r;
    });

    const { TabManager } = await import("../src/tabManager.ts");
    const { createFakeBrowserHarness } = await import("./fakeBrowserFixture.ts");
    const h2 = createFakeBrowserHarness();
    const mgr2 = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: async (opts) => {
        const browser = await h2.launcher(opts);
        return {
          ...browser,
          async newContext(ctxOpts) {
            const bctx = await browser.newContext(ctxOpts);
            return {
              ...bctx,
              async newPage() {
                const p = await bctx.newPage();
                p.goto = async () => {
                  gotoEntered();
                  await new Promise<void>(() => undefined); // hang forever unless aborted
                };
                return p;
              },
            };
          },
        };
      },
    });
    const frames2: ProtocolResponse[] = [];
    const server2 = new StdioProtocolServer({
      handlers: createProtocolHandlers(mgr2),
      writeFrame: (line) => frames2.push(JSON.parse(line) as ProtocolResponse),
    });

    try {
      const start = Date.now();
      server2.pushChunk(
        Buffer.from(
          `${JSON.stringify({
            id: 10,
            method: "tab_request",
            params: {
              browserPolicy: OPEN_POLICY,
              id: "req-open-hang-goto",
              threadKey: "env:t1",
              budgetMs: 25_000,
              request: { op: "open", url: "https://slow.example.test/" },
            },
          })}\n`,
          "utf8",
        ),
      );
      await gotoEnteredPromise;
      server2.pushChunk(
        Buffer.from(
          `${JSON.stringify({
            method: "cancel",
            params: { wireId: 10, requestId: "req-open-hang-goto" },
          })}\n`,
          "utf8",
        ),
      );
      await server2.drain();

      expect(Date.now() - start).toBeLessThan(2_000);
      expect(frames2).toEqual([
        { id: 10, result: { outcome: { kind: "unknown", reason: "lost_channel" } } },
      ]);
      expect(mgr2.openTabCount).toBe(0);
      expect(h2.pages[0]?.closed).toBe(true);
      expect(h2.pages[0]?.cdpCalls.some((c) => c.method === "Page.stopLoading")).toBe(true);
    } finally {
      await mgr2.shutdown();
    }
  });

  it("runWithSubframeSettleRetry aborts settle sleep immediately when signal aborts", async () => {
    const ac = new AbortController();
    let attempts = 0;
    const start = Date.now();
    const promise = runWithSubframeSettleRetry(
      async () => {
        attempts += 1;
        throw new ScreenshotRedactionError("verification-mismatch", "subframe moved", {
          subreason: "subframe-navigated",
          navigatedFrameIds: ["f1"],
        });
      },
      {
        timeoutMs: 10_000,
        settleDelayMs: 5_000,
        allowRetry: true,
        signal: ac.signal,
      } as Parameters<typeof runWithSubframeSettleRetry>[1],
    );
    await new Promise((r) => setTimeout(r, 20));
    ac.abort();
    await expect(promise).rejects.toThrow();
    expect(Date.now() - start).toBeLessThan(1_000);
    expect(attempts).toBe(1);
  });

  it("wireId and thread-scoped requestId cancels never abort another thread sharing the same requestId", async () => {
    const ctx = createWiredCancelServer();
    try {
      // Open one tab for env:t1 and one tab for env:t2.
      const open1 = await openTestTab(ctx, 1, "req-open-t1", "env:t1");
      const open2 = await openTestTab(ctx, 2, "req-open-t2", "env:t2");

      // Launch concurrent long wait_for calls on BOTH threads using the SAME requestId string.
      ctx.send({
        id: 10,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "shared-req-id",
          threadKey: "env:t1",
          budgetMs: 25_000,
          request: { op: "wait_for", tabRef: open1.tabRef, timeoutMs: 20_000, condition: { text: "never-t1" } },
        },
      });
      ctx.send({
        id: 11,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "shared-req-id",
          threadKey: "env:t2",
          budgetMs: 25_000,
          request: { op: "wait_for", tabRef: open2.tabRef, timeoutMs: 20_000, condition: { urlIncludes: "t2-ready" } },
        },
      });

      await new Promise((r) => setTimeout(r, 30));

      // Cancel ONLY thread 1 via wireId: 10 (even though requestId is "shared-req-id").
      ctx.send({
        method: "cancel",
        params: { wireId: 10, requestId: "shared-req-id" },
      });

      await new Promise((r) => setTimeout(r, 40));
      // Thread 1 must already have settled as expired, while thread 2 is still running.
      expect(ctx.frames.find((f) => f.id === 10)).toEqual({
        id: 10,
        result: { outcome: { kind: "refused", reason: "expired" } },
      });
      expect(ctx.frames.find((f) => f.id === 11)).toBeUndefined();

      // Now satisfy thread 2's condition and verify it completes cleanly without being cancelled.
      open2.page.currentUrl = "https://example.test/t2-ready";
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 11)).toEqual({
        id: 11,
        result: {
          outcome: expect.objectContaining({
            kind: "ok",
            value: expect.objectContaining({ met: true }),
          }),
        },
      });

      // Also verify thread-scoped requestId cancellation (without wireId) only cancels the targeted thread.
      ctx.send({
        id: 12,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "shared-req-id-2",
          threadKey: "env:t1",
          budgetMs: 25_000,
          request: { op: "wait_for", tabRef: open1.tabRef, timeoutMs: 20_000, condition: { text: "never-t1-2" } },
        },
      });
      ctx.send({
        id: 13,
        method: "tab_request",
        params: {
          browserPolicy: OPEN_POLICY,
          id: "shared-req-id-2",
          threadKey: "env:t2",
          budgetMs: 25_000,
          request: { op: "wait_for", tabRef: open2.tabRef, timeoutMs: 20_000, condition: { urlIncludes: "t2-second" } },
        },
      });
      await new Promise((r) => setTimeout(r, 30));

      ctx.send({
        method: "cancel",
        params: { requestId: "shared-req-id-2", threadKey: "env:t1" },
      });
      await new Promise((r) => setTimeout(r, 40));
      expect(ctx.frames.find((f) => f.id === 12)).toEqual({
        id: 12,
        result: { outcome: { kind: "refused", reason: "expired" } },
      });
      expect(ctx.frames.find((f) => f.id === 13)).toBeUndefined();

      open2.page.currentUrl = "https://example.test/t2-second";
      await ctx.server.drain();
      expect(ctx.frames.find((f) => f.id === 13)).toEqual({
        id: 13,
        result: {
          outcome: expect.objectContaining({
            kind: "ok",
            value: expect.objectContaining({ met: true }),
          }),
        },
      });
    } finally {
      await ctx.manager.shutdown();
    }
  });
});
