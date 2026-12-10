// tab.reload({ ignoreCache: true }) on the headless server browser bypasses the HTTP cache, as the desktop's
// Page.reload { ignoreCache } and the live view's reload input already do; ignoreCache false or absent is a normal reload.
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import { TabManager } from "../src/tabManager.ts";
import { createManager } from "./fakeBrowserFixture.ts";

describe("reload ignoreCache", () => {
  it("passes ignoreCache to the page and keeps a plain reload plain", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({ id: "r-open", threadKey: "t", request: { op: "open", url: "https://example.test/" } });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    if (!tabRef || !page) throw new Error("missing tab");
    for (const [id, extra] of [
      ["r-hard", { ignoreCache: true }],
      ["r-plain", {}],
      ["r-false", { ignoreCache: false }],
    ] as const) {
      const reloaded = await manager.handleTabRequest({ id, threadKey: "t", request: { op: "reload", tabRef, ...extra } });
      expect(reloaded.outcome.kind).toBe("ok");
    }
    expect(page.actions.filter((action) => action.startsWith("reload"))).toEqual(["reload:ignoreCache", "reload", "reload"]);
    const refused = await manager.handleTabRequest({ id: "r-bad", threadKey: "t", request: { op: "reload", tabRef, ignoreCache: "yes" } });
    expect(refused.outcome).toMatchObject({ kind: "refused", reason: "params_not_allowed" });
    await manager.shutdown();
  });
});

const browserAvailable = discoverBrowserExecutable().available;

describe.skipIf(!browserAvailable)("reload ignoreCache in headless Chromium", () => {
  let server: NodeHttp.Server | null = null;
  let baseUrl = "";
  let manager: TabManager | null = null;
  const documentCacheControl: string[] = [];

  beforeAll(async () => {
    server = NodeHttp.createServer((req, res) => {
      if (req.url === "/") documentCacheControl.push(String(req.headers["cache-control"] ?? ""));
      res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "max-age=3600" });
      res.end("<!doctype html><title>Cached page</title><p>cached</p>");
    });
    await new Promise<void>((resolve) => server?.listen(0, "127.0.0.1", () => resolve()));
    baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    manager = new TabManager({ sweepIntervalMs: 0 });
  }, 30_000);

  afterAll(async () => {
    await manager?.shutdown();
    manager = null;
    await new Promise<void>((resolve) => (server ? server.close(() => resolve()) : resolve()));
    server = null;
  }, 30_000);

  it("revalidates the page on a plain reload and fetches it past the cache on ignoreCache", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:reload-ignore-cache";
    const opened = await manager.handleTabRequest({ id: "hc-open", threadKey, request: { op: "open", url: `${baseUrl}/` } });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (!tabRef) throw new Error(`open failed: ${JSON.stringify(opened.outcome)}`);
    expect(documentCacheControl).toHaveLength(1);

    const plain = await manager.handleTabRequest({ id: "hc-reload", threadKey, request: { op: "reload", tabRef } });
    expect(plain.outcome.kind).toBe("ok");
    expect(documentCacheControl).toHaveLength(2);
    expect(documentCacheControl[1]).toBe("max-age=0");

    const hard = await manager.handleTabRequest({ id: "hc-hard", threadKey, request: { op: "reload", tabRef, ignoreCache: true } });
    expect(hard.outcome.kind).toBe("ok");
    expect(documentCacheControl).toHaveLength(3);
    expect(documentCacheControl[2]).toBe("no-cache");

    const status = await manager.handleTabRequest({ id: "hc-status", threadKey, request: { op: "status", tabRef } });
    expect(JSON.stringify(status.outcome)).toContain("Cached page");
  }, 60_000);
});
