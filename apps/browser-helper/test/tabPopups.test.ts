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

describe("6A-4: browser-helper popups are automatic <openerTabId>:popup:<n> tabs (Electron parity)", () => {
  it("scrubs credentials, query, and fragment from popup URLs", () => {
    assert.equal(
      scrubPopupUrl("https://user:pass@oauth.example.com/callback?code=SECRET_123&state=xyz#access_token=abc"),
      "https://oauth.example.com/callback",
    );
    assert.equal(scrubPopupUrl("about:blank"), "about:blank");
    assert.equal(scrubPopupUrl(""), "");
  });

  it("names popups per opener, lists them in list_tabs, adopts on select_tab, isolates threads, and refuses the removed popup ops", async () => {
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
    let seq = 0;
    const call = (threadKey: string, request: Record<string, unknown>) =>
      manager.handleTabRequest({ id: `${manager.epoch}.t:${++seq}`, threadKey, request });
    const tabsOf = async (threadKey: string) => {
      const res = await call(threadKey, { op: "list_tabs" });
      assert.equal(res.outcome.kind, "ok");
      return (res.outcome.value as { tabs: ReadonlyArray<Record<string, unknown>> }).tabs;
    };

    try {
      const openA1 = await call("local:thread-a", { op: "open", url: "https://app.example.com/one" });
      const openA2 = await call("local:thread-a", { op: "open", url: "https://app.example.com/two" });
      const openB1 = await call("local:thread-b", { op: "open", url: "https://other.example.com/" });
      assert.equal(openA1.outcome.kind, "ok");
      assert.equal(openA2.outcome.kind, "ok");
      assert.equal(openB1.outcome.kind, "ok");
      const tabA1Id = openA1.outcome.tabRef!.tabId;
      const tabA2Id = openA2.outcome.tabRef!.tabId;
      const pageA1 = createdPages[0]!;
      const pageA2 = createdPages[1]!;

      const popupA1 = makeMockPage({
        url: () => "https://user:pw@accounts.example.com/oauth?code=SECRET_OAUTH_CODE#frag",
        title: async () => "Sign In A1",
      });
      const popupA1b = makeMockPage({ url: () => "https://help.example.com/", title: async () => "Help" });
      const popupA2 = makeMockPage({
        url: () => "https://pay.example.com/checkout?token=SECRET_TOK",
        title: async () => "Checkout A2",
      });
      const nested = makeMockPage({ url: () => "https://accounts.example.com/2fa", title: async () => "2FA" });
      popupHandlers[0]!(popupA1, pageA1);
      popupHandlers[0]!(popupA2, pageA2);
      popupHandlers[0]!(popupA1b, pageA1);
      // A popup opened by a popup counts against its root opener, as Electron's per-opener popup lifecycle does.
      popupHandlers[0]!(nested, popupA1);

      // 1. Each opener numbers its own popups from 1; nested popups never stack a second :popup: suffix.
      const tabsA = await tabsOf("local:thread-a");
      const popups = tabsA.filter((t) => t["isPopup"] === true);
      assert.deepEqual(
        popups.map((p) => [p["tabId"], p["openerTabId"], p["adopted"]]).sort(),
        [
          [`${tabA1Id}:popup:1`, tabA1Id, false],
          [`${tabA1Id}:popup:2`, tabA1Id, false],
          [`${tabA1Id}:popup:3`, tabA1Id, false],
          [`${tabA2Id}:popup:1`, tabA2Id, false],
        ].sort(),
      );
      for (const p of popups) assert.match(String(p["tabId"]), /^[^:]+:popup:[0-9]+$/);
      const p1 = popups.find((p) => p["tabId"] === `${tabA1Id}:popup:1`)!;
      assert.equal(p1["url"], "https://accounts.example.com/oauth");
      assert.equal(popups.find((p) => p["tabId"] === `${tabA2Id}:popup:1`)?.["url"], "https://pay.example.com/checkout");

      // 2. Thread B sees none of thread A's popups and cannot bind one.
      assert.equal((await tabsOf("local:thread-b")).some((t) => t["isPopup"] === true), false);
      const crossSelect = await call("local:thread-b", { op: "select_tab", tabId: `${tabA1Id}:popup:1` });
      assert.deepEqual(crossSelect.outcome, { kind: "refused", reason: "tab_closed" });

      // 3. The removed popup RPCs are unsupported ops, for every thread and argument shape.
      for (const request of [
        { op: "list_popups" },
        { op: "list_popups", openerTabId: tabA1Id },
        { op: "adopt_popup", popupTabId: `${tabA1Id}:popup:1` },
      ]) {
        const res = await call("local:thread-a", request);
        assert.deepEqual(res.outcome, { kind: "refused", reason: "unsupported_op" });
      }

      // 4. select_tab by the popup tabId adopts it, and the tabRef drives normal tab ops.
      const selected = await call("local:thread-a", { op: "select_tab", tabId: `${tabA1Id}:popup:1` });
      assert.equal(selected.outcome.kind, "ok");
      assert.deepEqual(selected.outcome.tabRef, { threadId: "local:thread-a", tabId: `${tabA1Id}:popup:1`, generation: 1 });
      assert.deepEqual(selected.outcome.value, {
        owner: "local:thread-a",
        url: "https://accounts.example.com/oauth",
        title: "Sign In A1",
      });
      const status = await call("local:thread-a", { op: "status", tabRef: selected.outcome.tabRef });
      assert.equal(status.outcome.kind, "ok");
      const after = (await tabsOf("local:thread-a")).find((t) => t["tabId"] === `${tabA1Id}:popup:1`);
      assert.equal(after?.["adopted"], true);

      // 5. Numbers are never reused after a popup closes.
      await popupA1b.close();
      const late = makeMockPage({ url: () => "https://late.example.com/", title: async () => "Late" });
      popupHandlers[0]!(late, pageA1);
      const ids = (await tabsOf("local:thread-a")).map((t) => t["tabId"]);
      assert.equal(ids.includes(`${tabA1Id}:popup:2`), false);
      assert.equal(ids.includes(`${tabA1Id}:popup:4`), true);
    } finally {
      await manager.shutdown();
    }
  });

  const chromiumDiscovery = discoverBrowserExecutable();
  it.skipIf(!chromiumDiscovery.available)(
    "real headless Chromium: window.open popup appears in list_tabs as <opener>:popup:1 and binds via select_tab",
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

        // Chromium registers the popup asynchronously; poll list_tabs (bounded) until it shows up with its URL.
        let popups: ReadonlyArray<Record<string, unknown>> = [];
        for (let i = 0; i < 40; i += 1) {
          const res = await manager.handleTabRequest({
            id: `hc-pop-list-${i}`,
            threadKey: "env:hc-popup",
            request: { op: "list_tabs" },
          });
          assert.equal(res.outcome.kind, "ok");
          popups = (res.outcome.value as { tabs: ReadonlyArray<Record<string, unknown>> }).tabs.filter((t) => t["isPopup"] === true);
          if (popups.length > 0 && String(popups[0]?.["url"] ?? "").includes("/oauth")) break;
          await new Promise((r) => setTimeout(r, 50));
        }
        assert.equal(popups.length, 1);
        assert.equal(popups[0]?.["tabId"], `${openerRef.tabId}:popup:1`);
        assert.equal(popups[0]?.["openerTabId"], openerRef.tabId);
        assert.equal(popups[0]?.["url"], `${origin}/oauth`);
        assert.equal(String(popups[0]?.["url"]).includes("SECRET_999"), false);

        const selected = await manager.handleTabRequest({
          id: "hc-pop-select",
          threadKey: "env:hc-popup",
          request: { op: "select_tab", tabId: `${openerRef.tabId}:popup:1` },
        });
        assert.equal(selected.outcome.kind, "ok");
        const popupRef = selected.outcome.tabRef!;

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
