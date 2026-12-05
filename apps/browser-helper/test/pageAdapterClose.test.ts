import * as NodeEvents from "node:events";
import { chromium, type Browser } from "playwright-core";
import { describe, expect, it, vi } from "vitest";
import { playwrightBrowserLauncher } from "../src/pageAdapter.ts";

describe("Playwright page adapter cleanup", () => {
  it("detaches its isolated-world CDP session when the page closes", async () => {
    const browser = new NodeEvents.EventEmitter();
    const context = new NodeEvents.EventEmitter();
    let closed = false;
    const page = Object.assign(new NodeEvents.EventEmitter(), {
      isClosed: () => closed,
      close: async () => { closed = true; },
    });
    let sessions = 0;
    let detached = 0;
    const session = (isGuard: boolean) => Object.assign(new NodeEvents.EventEmitter(), {
      detach: async () => { if (!isGuard) detached += 1; },
      send: async (method: string) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main", url: "about:blank" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "Runtime.evaluate") return { result: { value: 7 } };
        return {};
      },
    });
    Object.assign(context, { addInitScript: async () => undefined, routeWebSocket: async () => undefined,
      pages: () => [page], newPage: async () => page, close: async () => undefined,
      newCDPSession: async () => session(sessions++ === 0),
    });
    Object.assign(browser, { newContext: async () => context, close: async () => undefined, isConnected: () => true });
    const launch = vi.spyOn(chromium, "launch").mockResolvedValue(browser as unknown as Browser);
    try {
      const wrapped = await playwrightBrowserLauncher({ executablePath: "/fake/chromium", args: [], chromiumSandbox: true });
      const ctx = await wrapped.newContext({ viewport: { width: 800, height: 600 } });
      const wrappedPage = await ctx.newPage();
      expect(await wrappedPage.querySelectorBackendId("button")).toBe(7);
      await wrappedPage.close();
      expect(detached).toBe(1);
      expect(closed).toBe(true);
      await ctx.close();
      await wrapped.close();
    } finally { launch.mockRestore(); }
  });
});
