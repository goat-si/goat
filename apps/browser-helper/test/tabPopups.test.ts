import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { describe, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import type { BrowserContextLike, BrowserLike, PageLike } from "../src/pageAdapter.ts";
import { TabManager } from "../src/tabManager.ts";
import { scrubPopupUrl } from "../src/tabPopups.ts";

function makeMockPage(overrides?: Partial<PageLike>): PageLike {
  let currentUrl = "https://example.com/";
  let closed = false;
  const closeHandlers: Array<() => void> = [];
  return {
    url: () => currentUrl,
    title: async () => "Example",
    goto: async (url) => { currentUrl = url; },
    goBack: async () => false,
    goForward: async () => false,
    reload: async () => undefined,
    close: async () => {
      closed = true;
      for (const fn of closeHandlers) fn();
    },
    isClosed: () => closed,
    viewportSize: () => ({ width: 1280, height: 800 }),
    onConsole: () => undefined,
    onPageError: () => undefined,
    onRequestFailed: () => undefined,
    onDialog: () => undefined,
    onMainFrameNavigated: () => undefined,
    onClose: (fn) => closeHandlers.push(fn),
    collectObservationDraft: async () => ({
      ref: { threadId: "t", tabId: "tab-1", generation: 1 },
      surfaceGeneration: 1,
      url: currentUrl,
      title: "Example",
      elements: [],
      frames: [],
      text: "",
    }),
    querySelectorBackendId: async () => null,
    getElementCenterByBackendId: async () => null,
    getElementCenterBySelector: async () => null,
    mouseMove: async () => undefined,
    mouseClick: async () => undefined,
    mouseWheel: async () => undefined,
    mouseDrag: async () => undefined,
    insertText: async () => undefined,
    pressKey: async () => undefined,
    setValueByBackendId: async () => "ok",
    selectOptionByBackendId: async () => "ok",
    selectTextByBackendId: async () => "ok",
    uploadFilesByBackendId: async () => "ok",
    screenshotPng: async () => ({ png: Buffer.alloc(8), width: 100, height: 100 }),
    evaluateExpression: async () => ({ ok: true, value: null }),
    ...overrides,
  };
}

describe("R3-A-P1-1: browser-helper list_popups and adopt_popup parity", () => {
  it("scrubs credentials, query, and fragment from popup URLs", () => {
    assert.equal(
      scrubPopupUrl("https://user:pass@oauth.example.com/callback?code=SECRET_123&state=xyz#access_token=abc"),
      "https://oauth.example.com/callback",
    );
    assert.equal(scrubPopupUrl("about:blank"), "about:blank");
    assert.equal(scrubPopupUrl(""), "");
  });

  it("supports list_popups (with openerTabId filter + URL scrubbing), adopt_popup, and strict thread isolation", async () => {
    const popupHandlers: Array<(popup: PageLike, opener?: PageLike | null) => void> = [];
    const createdPages: PageLike[] = [];
    const fakeBrowser: BrowserLike = {
      newContext: async (): Promise<BrowserContextLike> => ({
        newPage: async () => {
          const p = makeMockPage();
          createdPages.push(p);
          return p;
        },
        onPopup: (handler) => {
          popupHandlers.push(handler);
        },
        close: async () => undefined,
      }),
      close: async () => undefined,
      isConnected: () => true,
      onDisconnected: () => undefined,
    };

    const manager = new TabManager({
      executablePath: "/usr/bin/chromium",
      maxTabsPerThread: 8,
      browserLauncher: async () => fakeBrowser,
      egressProxyFactory: async () => ({ port: 1080, proxyUrl: "socks5://127.0.0.1:1080", close: async () => undefined }),
      discoveryOptions: { env: {}, platform: "darwin", existsSync: () => true },
    });

    // Thread A opens two regular tabs; Thread B opens one tab.
    const openA1 = await manager.handleTabRequest({
      id: `${manager.epoch}.a:1`,
      threadKey: "local:thread-a",
      request: { op: "open", url: "https://app.example.com/one" },
    });
    const openA2 = await manager.handleTabRequest({
      id: `${manager.epoch}.a:2`,
      threadKey: "local:thread-a",
      request: { op: "open", url: "https://app.example.com/two" },
    });
    const openB1 = await manager.handleTabRequest({
      id: `${manager.epoch}.b:1`,
      threadKey: "local:thread-b",
      request: { op: "open", url: "https://other.example.com/" },
    });
    assert.equal(openA1.outcome.kind, "ok");
    assert.equal(openA2.outcome.kind, "ok");
    assert.equal(openB1.outcome.kind, "ok");
    const tabA1Id = openA1.outcome.tabRef!.tabId;
    const tabA2Id = openA2.outcome.tabRef!.tabId;
    const pageA1 = createdPages[0]!;
    const pageA2 = createdPages[1]!;

    // Emit two popups in thread A (one from pageA1, one from pageA2) with OAuth query/hash/credentials.
    const popupA1 = makeMockPage({
      url: () => "https://user:pw@accounts.example.com/oauth?code=SECRET_OAUTH_CODE#frag",
      title: async () => "Sign In A1",
    });
    const popupA2 = makeMockPage({
      url: () => "https://pay.example.com/checkout?token=SECRET_TOK",
      title: async () => "Checkout A2",
    });
    popupHandlers[0]!(popupA1, pageA1);
    popupHandlers[0]!(popupA2, pageA2);

    // 1. list_popups on thread A returns both popups with scrubbed URLs, isPopup=true, adopted=false, exact openerTabId.
    const listedAll = await manager.handleTabRequest({
      id: `${manager.epoch}.a:3`,
      threadKey: "local:thread-a",
      request: { op: "list_popups" },
    });
    assert.equal(listedAll.outcome.kind, "ok");
    const allPopups = (listedAll.outcome.value as { popups: ReadonlyArray<Record<string, unknown>> }).popups;
    assert.equal(allPopups.length, 2);
    const p1 = allPopups.find((p) => p["openerTabId"] === tabA1Id);
    const p2 = allPopups.find((p) => p["openerTabId"] === tabA2Id);
    assert.ok(p1 && p2);
    assert.equal(p1["url"], "https://accounts.example.com/oauth");
    assert.equal(p1["isPopup"], true);
    assert.equal(p1["adopted"], false);
    assert.equal(p2["url"], "https://pay.example.com/checkout");

    // 2. list_popups with openerTabId filter returns only matching opener's popup.
    const filtered = await manager.handleTabRequest({
      id: `${manager.epoch}.a:4`,
      threadKey: "local:thread-a",
      request: { op: "list_popups", openerTabId: tabA1Id },
    });
    assert.equal(filtered.outcome.kind, "ok");
    const filteredPopups = (filtered.outcome.value as { popups: ReadonlyArray<Record<string, unknown>> }).popups;
    assert.equal(filteredPopups.length, 1);
    assert.equal(filteredPopups[0]?.["tabId"], p1["tabId"]);

    // 3. Cross-thread isolation: thread B sees zero popups and cannot adopt thread A's popup!
    const listedB = await manager.handleTabRequest({
      id: `${manager.epoch}.b:2`,
      threadKey: "local:thread-b",
      request: { op: "list_popups" },
    });
    assert.deepEqual(listedB.outcome, { kind: "ok", value: { popups: [] } });

    const crossAdopt = await manager.handleTabRequest({
      id: `${manager.epoch}.b:3`,
      threadKey: "local:thread-b",
      request: { op: "adopt_popup", popupTabId: p1["tabId"] },
    });
    assert.deepEqual(crossAdopt.outcome, { kind: "refused", reason: "tab_closed" });

    // 4. adopt_popup on a regular non-popup tab is refused tab_closed; invalid params refused params_not_allowed.
    const adoptNonPopup = await manager.handleTabRequest({
      id: `${manager.epoch}.a:5`,
      threadKey: "local:thread-a",
      request: { op: "adopt_popup", popupTabId: tabA1Id },
    });
    assert.deepEqual(adoptNonPopup.outcome, { kind: "refused", reason: "tab_closed" });

    const badParams = await manager.handleTabRequest({
      id: `${manager.epoch}.a:6`,
      threadKey: "local:thread-a",
      request: { op: "adopt_popup", popupTabId: "" },
    });
    assert.deepEqual(badParams.outcome, { kind: "refused", reason: "params_not_allowed" });

    // 5. adopt_popup by owner thread succeeds with Desktop ScreenRelay parity shape and marks adopted=true.
    const adopted = await manager.handleTabRequest({
      id: `${manager.epoch}.a:7`,
      threadKey: "local:thread-a",
      request: { op: "adopt_popup", popupTabId: p1["tabId"] },
    });
    assert.equal(adopted.outcome.kind, "ok");
    assert.deepEqual(adopted.outcome.tabRef, {
      threadId: "local:thread-a",
      tabId: p1["tabId"],
      generation: 1,
    });
    assert.deepEqual(adopted.outcome.value, {
      owner: "local:thread-a",
      openerTabId: tabA1Id,
      url: "https://accounts.example.com/oauth",
      title: "Sign In A1",
      adopted: true,
    });

    // list_popups and list_tabs now reflect adopted: true on p1!
    const listedAfter = await manager.handleTabRequest({
      id: `${manager.epoch}.a:8`,
      threadKey: "local:thread-a",
      request: { op: "list_popups", openerTabId: tabA1Id },
    });
    assert.equal(listedAfter.outcome.kind, "ok");
    const afterPopups = (listedAfter.outcome.value as { popups: ReadonlyArray<Record<string, unknown>> }).popups;
    assert.equal(afterPopups[0]?.["adopted"], true);

    await manager.shutdown();
  });

  const chromiumDiscovery = discoverBrowserExecutable();
  it.skipIf(!chromiumDiscovery.available)(
    "real headless Chromium: window.open popup is discoverable via list_popups with openerTabId and adoptable via adopt_popup",
    async () => {
      const server = NodeHttp.createServer((req, res) => {
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        if (req.url?.startsWith("/oauth")) {
          res.end("<!doctype html><html><head><title>OAuth Popup</title></head><body><h1 id='p'>Approve</h1></body></html>");
          return;
        }
        res.end(`<!doctype html><html><head><title>Opener</title></head><body>
          <button id="open-btn" type="button" onclick="window.open('/oauth?code=SECRET_999#tok', 'oauth', 'width=400,height=400')">Open</button>
        </body></html>`);
      });
      await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
      const { port } = server.address() as AddressInfo;
      const origin = `http://127.0.0.1:${port}`;
      const manager = new TabManager({ allowLoopbackEgress: true });
      try {
        const opened = await manager.handleTabRequest({
          id: "hc-pop-1",
          threadKey: "env:hc-popup",
          request: { op: "open", url: `${origin}/` },
        });
        assert.equal(opened.outcome.kind, "ok");
        const openerRef = opened.outcome.tabRef!;

        const clicked = await manager.handleTabRequest({
          id: "hc-pop-2",
          threadKey: "env:hc-popup",
          request: { op: "click", tabRef: openerRef, target: { kind: "selector", selector: "#open-btn" } },
        });
        assert.equal(clicked.outcome.kind, "ok");

        // Poll briefly for Chromium's async page/guard event to register the popup.
        let popups: ReadonlyArray<Record<string, unknown>> = [];
        for (let i = 0; i < 40; i += 1) {
          const res = await manager.handleTabRequest({
            id: `hc-pop-list-${i}`,
            threadKey: "env:hc-popup",
            request: { op: "list_popups", openerTabId: openerRef.tabId },
          });
          assert.equal(res.outcome.kind, "ok");
          popups = (res.outcome.value as { popups: ReadonlyArray<Record<string, unknown>> }).popups;
          if (popups.length > 0 && String(popups[0]?.["url"] ?? "").includes("/oauth")) break;
          await new Promise((r) => setTimeout(r, 50));
        }
        assert.equal(popups.length, 1);
        assert.equal(popups[0]?.["openerTabId"], openerRef.tabId);
        assert.equal(popups[0]?.["url"], `${origin}/oauth`);
        assert.equal(String(popups[0]?.["url"]).includes("SECRET_999"), false);

        const adopted = await manager.handleTabRequest({
          id: "hc-pop-adopt",
          threadKey: "env:hc-popup",
          request: { op: "adopt_popup", popupTabId: popups[0]?.["tabId"] },
        });
        assert.equal(adopted.outcome.kind, "ok");
        assert.equal((adopted.outcome.value as { adopted?: boolean }).adopted, true);
        const popupRef = adopted.outcome.tabRef!;

        // Adopted popup tabRef works with observe/evaluate!
        const evalRes = await manager.handleTabRequest({
          id: "hc-pop-eval",
          threadKey: "env:hc-popup",
          request: { op: "evaluate", tabRef: popupRef, expression: "document.getElementById('p').textContent" },
        });
        assert.equal(evalRes.outcome.kind, "ok");
        assert.deepEqual(evalRes.outcome.value, { result: "Approve" });
      } finally {
        await manager.shutdown();
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    },
  );
});
