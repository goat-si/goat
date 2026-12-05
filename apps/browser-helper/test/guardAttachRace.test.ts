import * as NodeEvents from "node:events";
import type { Browser, Page } from "playwright-core";
import { describe, expect, it, vi } from "vitest";
import { createGuardedPlaywrightContext } from "../src/contextEgressGuard.ts";

describe("OOPIF attachment races", () => {
  it.each(["frameDetached", "close"])("detaches a session resolving after %s", async (event) => {
    const browser = new NodeEvents.EventEmitter();
    const context = new NodeEvents.EventEmitter();
    const page = Object.assign(new NodeEvents.EventEmitter(), { mainFrame: () => main, isClosed: () => false, url: () => "https://main.test/", close: async () => undefined });
    const main = { url: () => "https://main.test/" };
    const frame = { url: () => "https://child.test/" };
    const mainCdp = Object.assign(new NodeEvents.EventEmitter(), { send: async (method: string) => method === "Page.getFrameTree" ? { frameTree: { frame: { id: "main", url: main.url() } } } : {} });
    let detachCount = 0;
    const frameCdp = Object.assign(new NodeEvents.EventEmitter(), {
      detach: async () => { detachCount += 1; },
      send: async (method: string) => method === "Page.getFrameTree" ? { frameTree: { frame: { id: "child", url: frame.url() } } } : {},
    });
    let resolveSession: (value: typeof frameCdp) => void = () => undefined;
    let signal: () => void = () => undefined;
    const started = new Promise<void>((resolve) => { signal = resolve; });
    const pending = new Promise<typeof frameCdp>((resolve) => { resolveSession = resolve; });
    Object.assign(context, { addInitScript: async () => undefined, routeWebSocket: async () => undefined, pages: () => [page], close: async () => undefined,
      newCDPSession: async (target: unknown) => { if (target === page) return mainCdp; signal(); return pending; },
    });
    Object.assign(browser, { newContext: async () => context });
    const guard = await createGuardedPlaywrightContext(browser as unknown as Browser, { viewport: { width: 800, height: 600 }, allowLoopback: false });
    await guard.attachPageGuard(page as unknown as Page);
    page.emit("framenavigated", frame);
    await started;
    if (event === "frameDetached") mainCdp.emit("Page.frameDetached", { frameId: "child" });
    else await guard.close();
    resolveSession(frameCdp);
    await vi.waitFor(() => expect(detachCount).toBe(1));
    await guard.close();
  });
});
