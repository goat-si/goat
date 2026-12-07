import * as NodeEvents from "node:events";
import type { Browser, BrowserContext, CDPSession, Frame, Page } from "playwright-core";
import { describe, expect, it, vi } from "vitest";
import { createGuardedPlaywrightContext, isSameProcessFrameCdpError } from "../src/contextEgressGuard.ts";
import { ScreenshotRedactionError, prepareScreenshotRedaction } from "../src/screenshotRedaction.ts";

describe("contextEgressGuard and screenshotRedaction regressions", () => {
  it("forgets a detached frame's URL before checking subsequent requests", async () => {
    const browser = new NodeEvents.EventEmitter();
    const context = new NodeEvents.EventEmitter();
    const cdp = new NodeEvents.EventEmitter();
    const calls: string[] = [];
    const page = Object.assign(new NodeEvents.EventEmitter(), { mainFrame: () => ({}), isClosed: () => false, url: () => "about:blank", close: async () => undefined });
    const session = Object.assign(cdp, { send: async (method: string) => {
      calls.push(method);
      return method === "Page.getFrameTree" ? { frameTree: { frame: { id: "main", url: "https://example.test" }, childFrames: [{ frame: { id: "child", url: "http://127.0.0.1:3000/" } }] } } : {};
    } });
    Object.assign(context, { addInitScript: async () => undefined, routeWebSocket: async () => undefined, pages: () => [page], close: async () => undefined, newCDPSession: async () => session });
    Object.assign(browser, { newContext: async () => context });
    const guard = await createGuardedPlaywrightContext(browser as unknown as Browser, { viewport: { width: 800, height: 600 }, allowLoopback: true });
    await guard.attachPageGuard(page as unknown as Page);
    cdp.emit("Page.frameDetached", { frameId: "child" });
    cdp.emit("Fetch.requestPaused", { requestId: "after-detach", frameId: "child", request: { url: "http://127.0.0.1:3000/secret" }, resourceType: "Fetch" });
    expect(calls).toContain("Fetch.failRequest");
    await guard.close();
  });
  it("detaches OOPIF sessions on navigation, frame detach and guard close", async () => {
    const browser = new NodeEvents.EventEmitter();
    const context = new NodeEvents.EventEmitter();
    const events = new NodeEvents.EventEmitter();
    const main = { url: () => "https://main.test/" };
    let frameUrl = "https://a.test/";
    const frame = { url: () => frameUrl };
    const page = Object.assign(events, { mainFrame: () => main, isClosed: () => false, close: async () => undefined });
    const sessions: Array<{ emitter: NodeEvents.EventEmitter; detached: boolean }> = [];
    const makeCdp = (id: string) => {
      const state = { emitter: new NodeEvents.EventEmitter(), detached: false };
      if (id !== "main") sessions.push(state);
      return {
        on: state.emitter.on.bind(state.emitter),
        detach: async () => { state.detached = true; },
        send: async (method: string) => method === "Page.getFrameTree" ? { frameTree: { frame: { id, url: frameUrl } } } : {},
      };
    };
    const mainCdp = makeCdp("main");
    Object.assign(context, {
      addInitScript: async () => undefined, routeWebSocket: async () => undefined,
      pages: () => [page], close: async () => undefined,
      newCDPSession: async (target: unknown) => target === page ? mainCdp : makeCdp("child"),
    });
    Object.assign(browser, { newContext: async () => context });
    const guard = await createGuardedPlaywrightContext(browser as unknown as Browser, { viewport: { width: 800, height: 600 }, allowLoopback: false });
    await guard.attachPageGuard(page as unknown as Page);
    events.emit("framenavigated", frame);
    await vi.waitFor(() => expect(sessions).toHaveLength(1));
    frameUrl = "https://b.test/";
    await vi.waitFor(() => { events.emit("framenavigated", frame); expect(sessions).toHaveLength(2); });
    expect(sessions[0]?.detached).toBe(true);
    sessions[1]?.emitter.emit("Page.frameDetached", { frameId: "child" });
    expect(sessions[1]?.detached).toBe(true);
    const another = { url: () => "https://c.test/" };
    events.emit("framenavigated", another);
    await vi.waitFor(() => expect(sessions).toHaveLength(3));
    await guard.close();
    expect(sessions[2]?.detached).toBe(true);
  });
  it("removes browser disconnect listeners when contexts close", async () => {
    const browser = new NodeEvents.EventEmitter();
    const fake = Object.assign(browser, { newContext: async () => Object.assign(new NodeEvents.EventEmitter(), {
      addInitScript: async () => undefined, routeWebSocket: async () => undefined,
      pages: () => [], close: async () => undefined,
    }) });
    for (let i = 0; i < 12; i++) {
      const guard = await createGuardedPlaywrightContext(fake as unknown as Browser, {
        viewport: { width: 800, height: 600 }, allowLoopback: false,
      });
      await guard.close();
    }
    expect(browser.listenerCount("disconnected")).toBe(0);
  });
  it("attachPageGuard awaits Fetch.enable even when context page event fires first, intercepts immediate nav, and propagates setup failure", async () => {
    const contextEmitter = new NodeEvents.EventEmitter();
    const browserEmitter = new NodeEvents.EventEmitter();
    const cdpEmitter = new NodeEvents.EventEmitter();
    const releaseGate: { fn: (() => void) | null } = { fn: null };
    let fetchEnabled = false;
    const failedRequests: Array<{ readonly requestId: string; readonly errorReason: string }> = [];
    let failNextFetchEnable = false;

    const fakeCdp = {
      on: (ev: string, fn: (...args: unknown[]) => void) => cdpEmitter.on(ev, fn),
      send: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.enable") return {};
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "main-f", url: "about:blank" }, childFrames: [] } };
        }
        if (method === "Fetch.enable") {
          if (failNextFetchEnable) throw new Error("fetch_enable_boom");
          await new Promise<void>((resolve) => {
            releaseGate.fn = resolve;
          });
          fetchEnabled = true;
          return {};
        }
        if (method === "Fetch.failRequest") {
          failedRequests.push({
            requestId: String(params?.["requestId"] ?? ""),
            errorReason: String(params?.["errorReason"] ?? ""),
          });
          return {};
        }
        return {};
      },
    };

    const makeMockPage = () => {
      const pageEmitter = new NodeEvents.EventEmitter();
      let closed = false;
      const mainFrame = { url: () => "about:blank" };
      return {
        on: (ev: string, fn: (...args: unknown[]) => void) => pageEmitter.on(ev, fn),
        url: () => "about:blank",
        mainFrame: () => mainFrame,
        isClosed: () => closed,
        close: async () => {
          closed = true;
        },
      };
    };

    const pages: Array<ReturnType<typeof makeMockPage>> = [];
    const fakeContext = {
      on: (ev: string, fn: (...args: unknown[]) => void) => contextEmitter.on(ev, fn),
      addInitScript: async () => undefined,
      routeWebSocket: async () => undefined,
      pages: () => pages,
      newPage: async () => {
        const p = makeMockPage();
        pages.push(p);
        // Mirror Playwright: emits context 'page' synchronously before newPage resolves!
        contextEmitter.emit("page", p);
        return p;
      },
      newCDPSession: async () => fakeCdp,
      close: async () => undefined,
    };
    const fakeBrowser = {
      on: (ev: string, fn: (...args: unknown[]) => void) => browserEmitter.on(ev, fn),
      off: (ev: string, fn: (...args: unknown[]) => void) => browserEmitter.off(ev, fn),
      newContext: async () => fakeContext,
    };

    const guarded = await createGuardedPlaywrightContext(fakeBrowser as unknown as Browser, {
      viewport: { width: 1280, height: 800 },
      allowLoopback: true,
    });
    try {
      // 1. Even though context 'page' fired inside newPage(), attachPageGuard MUST await Fetch.enable
      const page = await guarded.context.newPage();
      let guardSettled = false;
      const guardPromise = guarded.attachPageGuard(page).then(() => {
        guardSettled = true;
      });
      await new Promise((r) => setTimeout(r, 20));
      expect(fetchEnabled).toBe(false);
      expect(guardSettled).toBe(false);

      expect(releaseGate.fn).not.toBeNull();
      releaseGate.fn?.();
      await guardPromise;
      expect(fetchEnabled).toBe(true);
      expect(guardSettled).toBe(true);

      // Navigation started immediately after attachPageGuard resolves is intercepted by Fetch.requestPaused
      const endNav = guarded.beginAgentNavigation(page, "http://169.254.169.254/latest/meta-data/");
      cdpEmitter.emit("Fetch.requestPaused", {
        requestId: "req-meta-1",
        request: { url: "http://169.254.169.254/latest/meta-data/" },
        frameId: "main-f",
        resourceType: "Document",
      });
      endNav();
      expect(failedRequests).toEqual([{ requestId: "req-meta-1", errorReason: "BlockedByClient" }]);

      // 2. If Fetch.enable fails during setup, page is closed AND attachPageGuard rejects to caller
      failNextFetchEnable = true;
      const badPage = await guarded.context.newPage();
      await expect(guarded.attachPageGuard(badPage)).rejects.toThrow("fetch_enable_boom");
      expect(badPage.isClosed()).toBe(true);
    } finally {
      await guarded.close();
    }
  });

  it("keeps tab open on same-process cross-origin frame CDP error and re-attaches Fetch.enable when the same Frame transitions to an OOPIF", async () => {
    expect(isSameProcessFrameCdpError(new Error("Frame does not have a separate CDP session"))).toBe(true);
    expect(isSameProcessFrameCdpError(new Error("CDP target crashed"))).toBe(false);

    const contextEmitter = new NodeEvents.EventEmitter();
    const browserEmitter = new NodeEvents.EventEmitter();
    const pageEmitter = new NodeEvents.EventEmitter();
    const oopifCdpEmitter = new NodeEvents.EventEmitter();
    let pageClosed = false;
    let oopifFetchEnabled = false;
    let oopifDetached = 0;
    const oopifFailedRequests: Array<{ readonly requestId: string; readonly errorReason: string }> = [];

    const mainFrame = { url: () => "http://127.0.0.1:3000/" };
    // Reuse ONE single Frame object across overlapping same-process -> OOPIF -> broken-OOPIF transitions!
    let reusableFrameUrl = "http://127.0.0.1:4000/";
    const reusableFrame = { url: () => reusableFrameUrl };
    const releaseSameProcessLookup: { fn: (() => void) | null } = { fn: null };

    const mockPage = {
      on: (ev: string, fn: (...args: unknown[]) => void) => pageEmitter.on(ev, fn),
      url: () => "http://127.0.0.1:3000/",
      mainFrame: () => mainFrame,
      isClosed: () => pageClosed,
      close: async () => {
        pageClosed = true;
      },
    };
    const fakePageCdp = {
      on: () => undefined,
      send: async (method: string) => {
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "main-f", url: "http://127.0.0.1:3000/" }, childFrames: [] } };
        }
        return {};
      },
    };
    const fakeOopifCdp = {
      detach: async () => { oopifDetached += 1; },
      on: (ev: string, fn: (...args: unknown[]) => void) => oopifCdpEmitter.on(ev, fn),
      send: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "oopif-f", url: "https://oopif.example/" }, childFrames: [] } };
        }
        if (method === "Fetch.enable") {
          oopifFetchEnabled = true;
          return {};
        }
        if (method === "Fetch.failRequest") {
          oopifFailedRequests.push({
            requestId: String(params?.["requestId"] ?? ""),
            errorReason: String(params?.["errorReason"] ?? ""),
          });
          return {};
        }
        return {};
      },
    };
    let sameProcessLookups = 0;
    const fakeContext = {
      on: (ev: string, fn: (...args: unknown[]) => void) => contextEmitter.on(ev, fn),
      addInitScript: async () => undefined,
      routeWebSocket: async () => undefined,
      pages: () => [mockPage],
      newCDPSession: async (target: unknown) => {
        if (target === mockPage) return fakePageCdp;
        if (target === reusableFrame) {
          if (sameProcessLookups === 0) {
            sameProcessLookups += 1;
            await new Promise<void>((resolve) => {
              releaseSameProcessLookup.fn = resolve;
            });
            throw new Error("Protocol error: Frame does not have a separate CDP session");
          }
          if (reusableFrameUrl === "https://oopif.example/") {
            return fakeOopifCdp;
          }
          throw new Error("CDP target crashed");
        }
        throw new Error("unexpected target");
      },
      close: async () => undefined,
    };
    const fakeBrowser = {
      on: (ev: string, fn: (...args: unknown[]) => void) => browserEmitter.on(ev, fn),
      off: (ev: string, fn: (...args: unknown[]) => void) => browserEmitter.off(ev, fn),
      newContext: async () => fakeContext,
    };

    const guarded = await createGuardedPlaywrightContext(fakeBrowser as unknown as Browser, {
      viewport: { width: 1280, height: 800 },
      allowLoopback: true,
    });
    try {
      await guarded.attachPageGuard(mockPage as unknown as Page);

      // 1. Start same-process cross-origin lookup (held pending in flight).
      pageEmitter.emit("framenavigated", reusableFrame);
      await new Promise((r) => setTimeout(r, 10));
      expect(releaseSameProcessLookup.fn).not.toBeNull();
      expect(pageClosed).toBe(false);
      expect(oopifFetchEnabled).toBe(false);

      // 2. WHILE that lookup is still pending, the EXACT SAME Frame object transitions out of
      //    process to https://oopif.example/ -> overlapping event must be preserved in recheckFrames.
      reusableFrameUrl = "https://oopif.example/";
      pageEmitter.emit("framenavigated", reusableFrame);

      // 3. Now release the earlier same-process rejection; reconciliation MUST run Fetch.enable on
      //    the new OOPIF session without closing the tab and block loopback requests from it!
      releaseSameProcessLookup.fn?.();
      await new Promise((r) => setTimeout(r, 25));
      expect(pageClosed).toBe(false);
      expect(oopifFetchEnabled).toBe(true);

      oopifCdpEmitter.emit("Fetch.requestPaused", {
        requestId: "req-oopif-loopback",
        request: { url: "http://127.0.0.1:3000/secret" },
        frameId: "oopif-f",
        resourceType: "Fetch",
      });
      expect(oopifFailedRequests).toEqual([{ requestId: "req-oopif-loopback", errorReason: "BlockedByClient" }]);

      // 4. If that Frame later moves to another origin whose CDP attach genuinely fails -> fails closed
      reusableFrameUrl = "https://broken.example/";
      pageEmitter.emit("framenavigated", reusableFrame);
      await new Promise((r) => setTimeout(r, 20));
      expect(pageClosed).toBe(true);
      expect(oopifDetached).toBe(1);
    } finally {
      await guarded.close();
    }
  });

  it("freeze-script failure leaves frame state=failed: refuses top-frame screenshot and never installs/reveals an unfrozen child frame", async () => {
    // 1. Top-frame freeze failure -> prepareScreenshotRedaction rejects fail-closed (never takes unredacted screenshot)
    const mainFrameObj = { url: () => "https://example.test/" };
    const topFailSession = {
      send: async (method: string) => {
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "top-1" }, childFrames: [] } };
        }
        if (method === "Emulation.setScriptExecutionDisabled") {
          throw new Error("freeze_denied");
        }
        return {};
      },
      detach: async () => undefined,
    };
    const topFailPage = {
      mainFrame: () => mainFrameObj,
      frames: () => [mainFrameObj],
    };
    const topFailContext = {
      newCDPSession: async () => {
        throw new Error("unused");
      },
    };
    await expect(
      prepareScreenshotRedaction({
        page: topFailPage as unknown as Page,
        context: topFailContext as unknown as BrowserContext,
        mainSession: topFailSession as unknown as CDPSession,
      }),
    ).rejects.toBeInstanceOf(ScreenshotRedactionError);

    // 2. Child OOPIF freeze failure -> child frame stays failed, Step 2 skips Page.createIsolatedWorld,
    //    and Step 5 NEVER calls DOM.getFrameOwner / showOwner (child iframe stays hidden!)
    const childFrameObj = { url: () => "https://child.example/" };
    const childCalls: string[] = [];
    const mainOwnerCalls: string[] = [];
    const mainOkSession = {
      send: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.getFrameTree") {
          return {
            frameTree: {
              frame: { id: "top-1" },
              childFrames: [{ frame: { id: "oop-child-1", parentId: "top-1" }, childFrames: [] }],
            },
          };
        }
        if (method === "Emulation.setScriptExecutionDisabled") return {};
        if (method === "Page.createIsolatedWorld") return { executionContextId: 11 };
        if (method === "DOM.getDocument") return { root: { backendNodeId: 1, children: [] } };
        if (method === "DOM.getFrameOwner") {
          mainOwnerCalls.push(String(params?.["frameId"] ?? ""));
          return { backendNodeId: 99 };
        }
        if (method === "Runtime.evaluate") {
          const expr = String(params?.["expression"] ?? "");
          if (expr.includes(".collect(")) {
            return { result: { value: { fields: [], texts: [], used: 0, overflow: false } } };
          }
          if (expr.includes(".verify(")) {
            return { result: { value: { ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 } } };
          }
          return { result: { value: true } };
        }
        return {};
      },
      detach: async () => undefined,
    };
    const childFailFreezeSession = {
      send: async (method: string) => {
        childCalls.push(method);
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "oop-child-1", parentId: "top-1" }, childFrames: [] } };
        }
        if (method === "Emulation.setScriptExecutionDisabled") {
          throw new Error("child_freeze_failed");
        }
        return {};
      },
      detach: async () => undefined,
    };
    const childPage = {
      mainFrame: () => mainFrameObj,
      frames: () => [mainFrameObj, childFrameObj as unknown as Frame],
    };
    const childContext = {
      newCDPSession: async (target: unknown) => {
        if (target === childFrameObj) return childFailFreezeSession;
        throw new Error("unexpected target");
      },
    };
    const handle = await prepareScreenshotRedaction({
      page: childPage as unknown as Page,
      context: childContext as unknown as BrowserContext,
      mainSession: mainOkSession as unknown as CDPSession,
    });
    try {
      await handle.verify();
      // Child OOPIF whose freeze failed MUST never have isolated world installed or its owner revealed!
      expect(childCalls).not.toContain("Page.createIsolatedWorld");
      expect(mainOwnerCalls).not.toContain("oop-child-1");
    } finally {
      await handle.cleanup();
    }
  });

  it("B1-B3 & postCapture: tolerates unshown subframe verify failure, genuinely removed shown subframe, user-agent/removed shadow roots; fails closed on postCapture forced>0, swap, navigated-then-removed, and persistent shadow root", async () => {
    const mainFrameObj = { url: () => "https://example.test/" };
    const emitter = new NodeEvents.EventEmitter();
    let docCalls = 0;
    const adoptedShadowIds: number[] = [];
    const shownOwnerIds: string[] = [];
    const verifyQueue: Record<string, Array<Record<string, unknown> | Error>> = {
      "top-1": [
        { ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 },
        // Clean post-capture verify with forced=0 succeeds
        { ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 },
        // P0-1: post-capture verify with forced > 0 MUST refuse fail-closed (mask did not hold during capture!)
        { ok: true, forced: 1, failures: 0, unshown: 0, mutations: 0 },
      ],
      "unshown-1": [{ ok: false, forced: 1, failures: 1, unshown: 0, mutations: 0 }],
      "removed-1": [
        { ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 },
        new Error("Cannot find context with specified id"),
      ],
    };
    const contexts = new Map<number, string>();
    let nextCtx = 20;
    const session = {
      on: emitter.on.bind(emitter),
      off: emitter.off.bind(emitter),
      detach: async () => undefined,
      send: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.getFrameTree") {
          return {
            frameTree: {
              frame: { id: "top-1" },
              childFrames: [
                { frame: { id: "unshown-1", parentId: "top-1" }, childFrames: [] },
                { frame: { id: "removed-1", parentId: "top-1" }, childFrames: [] },
              ],
            },
          };
        }
        if (method === "Emulation.setScriptExecutionDisabled") return {};
        if (method === "Page.createIsolatedWorld") {
          const ctx = nextCtx++;
          contexts.set(ctx, String(params?.["frameId"]));
          return { executionContextId: ctx };
        }
        if (method === "DOM.getDocument") {
          docCalls += 1;
          return {
            root: {
              backendNodeId: 1,
              shadowRoots: [
                { backendNodeId: 801, shadowRootType: "user-agent" },
                { backendNodeId: 802, shadowRootType: "open" },
                ...(docCalls === 1 ? [{ backendNodeId: 803, shadowRootType: "closed" }] : []),
              ],
              children: [
                {
                  backendNodeId: 900,
                  contentDocument: {
                    backendNodeId: 901,
                    shadowRoots: [{ backendNodeId: 902, shadowRootType: "open" }],
                  },
                },
              ],
            },
          };
        }
        if (method === "DOM.resolveNode") {
          const id = Number(params?.["backendNodeId"]);
          if (id === 803) throw new Error("No node with given id found");
          return { object: { objectId: `obj-${id}` } };
        }
        if (method === "Runtime.callFunctionOn") {
          const id = Number(String(params?.["objectId"]).replace("obj-", ""));
          const decl = String(params?.["functionDeclaration"] ?? "");
          if (decl.includes(".addRoot(")) {
            adoptedShadowIds.push(id);
            return { result: { value: "kept" } };
          }
          if (decl.includes(".showOwner(")) {
            return { result: { value: true } };
          }
          return { result: { value: true } };
        }
        if (method === "DOM.getFrameOwner") {
          const fid = String(params?.["frameId"]);
          shownOwnerIds.push(fid);
          return { backendNodeId: fid === "removed-1" ? 701 : 702 };
        }
        if (method === "Runtime.evaluate") {
          const expr = String(params?.["expression"] ?? "");
          const fid = contexts.get(Number(params?.["contextId"])) ?? "top-1";
          if (expr.includes(".collect(")) {
            return { result: { value: { fields: [], texts: [], used: 0, overflow: false } } };
          }
          if (expr.includes(".verify(")) {
            const q = verifyQueue[fid] ?? [{ ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 }];
            const next = q.length > 1 ? q.shift()! : q[0]!;
            if (next instanceof Error) throw next;
            return { result: { value: next } };
          }
          return { result: { value: true } };
        }
        return {};
      },
    };
    const fakePage = { mainFrame: () => mainFrameObj, frames: () => [mainFrameObj] };
    const fakeContext = { newCDPSession: async () => { throw new Error("unused"); } };
    const handle = await prepareScreenshotRedaction({
      page: fakePage as unknown as Page,
      context: fakeContext as unknown as BrowserContext,
      mainSession: session as unknown as CDPSession,
    });
    try {
      expect(adoptedShadowIds).toContain(802);
      expect(adoptedShadowIds).not.toContain(801);
      expect(adoptedShadowIds).not.toContain(902);
      // unshown-1 failed verify during prepare -> MUST stay hidden (never shown)
      expect(shownOwnerIds).toEqual(["removed-1"]);

      // Genuinely detach removed-1 with reason "remove" -> clean postCapture verify succeeds
      emitter.emit("Page.frameDetached", { frameId: "removed-1", reason: "remove" });
      await handle.verify({ postCapture: true });
      // P0-1: postCapture verify with forced > 0 MUST refuse with verification-mismatch!
      await expect(handle.verify({ postCapture: true })).rejects.toMatchObject({
        name: "ScreenshotRedactionError",
        reason: "verification-mismatch",
      });
    } finally {
      await handle.cleanup();
      expect(emitter.listenerCount("Page.frameDetached")).toBe(0);
      expect(emitter.listenerCount("Page.frameAttached")).toBe(0);
      expect(emitter.listenerCount("Page.frameNavigated")).toBe(0);
    }

    // Negative security test: reason "swap" on a revealed child frame MUST still refuse with verification-mismatch!
    const swapEmitter = new NodeEvents.EventEmitter();
    const swapContexts = new Map<number, string>();
    let swapVerifyCount = 0;
    const swapSession = {
      on: swapEmitter.on.bind(swapEmitter),
      off: swapEmitter.off.bind(swapEmitter),
      detach: async () => undefined,
      send: async (method: string, params?: Record<string, unknown>) => {
        if (method === "Page.getFrameTree") {
          return {
            frameTree: {
              frame: { id: "top-1" },
              childFrames: [{ frame: { id: "swap-1", parentId: "top-1" }, childFrames: [] }],
            },
          };
        }
        if (method === "Emulation.setScriptExecutionDisabled") return {};
        if (method === "Page.createIsolatedWorld") {
          const ctx = nextCtx++;
          swapContexts.set(ctx, String(params?.["frameId"]));
          return { executionContextId: ctx };
        }
        if (method === "DOM.getDocument") return { root: { backendNodeId: 1, children: [] } };
        if (method === "DOM.getFrameOwner") return { backendNodeId: 777 };
        if (method === "DOM.resolveNode") return { object: { objectId: "obj-777" } };
        if (method === "Runtime.callFunctionOn") return { result: { value: true } };
        if (method === "Runtime.evaluate") {
          const expr = String(params?.["expression"] ?? "");
          const fid = swapContexts.get(Number(params?.["contextId"])) ?? "top-1";
          if (expr.includes(".collect(")) return { result: { value: { fields: [], texts: [], used: 0, overflow: false } } };
          if (expr.includes(".verify(")) {
            if (fid === "swap-1") {
              swapVerifyCount += 1;
              if (swapVerifyCount > 1) throw new Error("Cannot find context with specified id");
            }
            return { result: { value: { ok: true, forced: 0, failures: 0, unshown: 0, mutations: 0 } } };
          }
          return { result: { value: true } };
        }
        return {};
      },
    };
    const swapHandle = await prepareScreenshotRedaction({
      page: fakePage as unknown as Page,
      context: fakeContext as unknown as BrowserContext,
      mainSession: swapSession as unknown as CDPSession,
    });
    try {
      swapEmitter.emit("Page.frameDetached", { frameId: "swap-1", reason: "swap" });
      await expect(swapHandle.verify({ postCapture: true })).rejects.toMatchObject({
        name: "ScreenshotRedactionError",
        reason: "verification-mismatch",
      });
    } finally {
      await swapHandle.cleanup();
    }

    // P0-3 negative security test: shown frame that navigates then detaches (reason: "remove") MUST still fail closed!
    swapVerifyCount = 0;
    const navThenRemoveHandle = await prepareScreenshotRedaction({
      page: fakePage as unknown as Page,
      context: fakeContext as unknown as BrowserContext,
      mainSession: swapSession as unknown as CDPSession,
    });
    try {
      swapEmitter.emit("Page.frameNavigated", { frame: { id: "swap-1" } });
      swapEmitter.emit("Page.frameDetached", { frameId: "swap-1", reason: "remove" });
      await expect(navThenRemoveHandle.verify({ postCapture: true })).rejects.toMatchObject({
        name: "ScreenshotRedactionError",
        reason: "verification-mismatch",
      });
    } finally {
      await navThenRemoveHandle.cleanup();
    }
  });
});
