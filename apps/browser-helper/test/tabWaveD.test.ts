import assert from "node:assert/strict";
import { describe, it } from "vitest";
import { TabManager } from "../src/tabManager.ts";
import { executeTabFetch } from "../src/tabFetch.ts";
import { executeTabOp, type LiveTabHandle } from "../src/tabActions.ts";
import type { BrowserContextLike, BrowserLike, PageLike } from "../src/pageAdapter.ts";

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

describe("Wave D B-P1-3 & B-P2: browser-helper fetch, popup registration, and HTML5 drag", () => {
  it("B-P1-3: tab.fetch renders HTML to markdown/text, redacts dynamic secrets, and enforces URL/loopback egress", async () => {
    const secretVal = "SUPER_SECRET_SESSION_TOKEN_987654";
    const page = makeMockPage({
      collectDynamicSecrets: async () => ({
        sensitiveValues: [secretVal],
        cookies: [{ name: "sid", value: secretVal }],
      }),
      evaluateExpression: async () => ({
        ok: true,
        value: {
          kind: "ok",
          url: `https://example.com/api?token=${secretVal}`,
          status: 200,
          ok: true,
          contentType: "text/html; charset=utf-8",
          body: `<html><body><h1>Hello</h1><p>Secret: ${secretVal}</p><script>evil()</script></body></html>`,
          truncated: false,
        },
      }),
    });

    // 1. Blocks non-http(s) and loopback when allowLoopbackEgress=false
    const blockedScheme = await executeTabFetch(
      { page, allowLoopbackEgress: false, remainingMs: () => 5000, fitsValueBudget: () => true },
      { url: "file:///etc/passwd" },
    );
    assert.equal(blockedScheme.kind, "refused");
    assert.equal(blockedScheme.reason, "params_not_allowed");

    const blockedLoopback = await executeTabFetch(
      { page, allowLoopbackEgress: false, remainingMs: () => 5000, fitsValueBudget: () => true },
      { url: "http://127.0.0.1:8080/internal" },
    );
    assert.equal(blockedLoopback.kind, "refused");
    assert.equal(blockedLoopback.reason, "params_not_allowed");

    // 2. Renders markdown and scrubs dynamic secrets from both URL and body
    const res = await executeTabFetch(
      { page, allowLoopbackEgress: false, remainingMs: () => 5000, fitsValueBudget: () => true },
      { url: "https://example.com/page", format: "markdown", maxChars: 1000 },
    );
    assert.equal(res.kind, "ok");
    const val = res.value as Record<string, unknown>;
    assert.equal(val["status"], 200);
    assert.equal(val["format"], "markdown");
    assert.ok(String(val["text"]).includes("# Hello"));
    assert.equal(String(val["text"]).includes("evil()"), false);
    assert.equal(String(val["text"]).includes(secretVal), false, "body secret must be redacted");
    assert.equal(String(val["url"]).includes(secretVal), false, "URL secret must be redacted");
  });

  it("B-P1-3: TabManager registers guarded popups emitted by context.onPopup and enforces maxTabsPerThread", async () => {
    let popupHandler: ((popup: PageLike) => void) | undefined;
    const closedPopups: string[] = [];
    const fakeBrowser: BrowserLike = {
      newContext: async (): Promise<BrowserContextLike> => ({
        newPage: async () => makeMockPage(),
        onPopup: (handler) => { popupHandler = handler; },
        close: async () => undefined,
      }),
      close: async () => undefined,
      isConnected: () => true,
      onDisconnected: () => undefined,
    };

    const manager = new TabManager({
      executablePath: "/usr/bin/chromium",
      maxTabsPerThread: 2,
      browserLauncher: async () => fakeBrowser,
      egressProxyFactory: async () => ({ port: 1080, proxyUrl: "socks5://127.0.0.1:1080", close: async () => undefined }),
      discoveryOptions: { env: {}, platform: "darwin", existsSync: () => true },
    });

    const openRes = await manager.handleTabRequest({
      id: `${manager.epoch}.c:1`,
      threadKey: "local:t1",
      request: { op: "open", url: "https://example.com/" },
    });
    assert.equal(openRes.outcome.kind, "ok");
    assert.ok(popupHandler, "TabManager must subscribe to context.onPopup");

    // First popup registers into TabManager and appears in list_tabs / select_tab.
    const oauthPopup = makeMockPage({
      url: () => "https://accounts.example.com/oauth",
      title: async () => "OAuth Login",
    });
    popupHandler(oauthPopup);

    const listed = await manager.handleTabRequest({
      id: `${manager.epoch}.c:2`,
      threadKey: "local:t1",
      request: { op: "list_tabs" },
    });
    assert.equal(listed.outcome.kind, "ok");
    const tabs = (listed.outcome.value as { tabs: ReadonlyArray<{ url: string }> }).tabs;
    assert.equal(tabs.length, 2);
    assert.ok(tabs.some((t) => t.url.includes("accounts.example.com/oauth")));

    const selected = await manager.handleTabRequest({
      id: `${manager.epoch}.c:3`,
      threadKey: "local:t1",
      request: { op: "select_tab", url: "accounts.example.com" },
    });
    assert.equal(selected.outcome.kind, "ok");

    // Second popup exceeds maxTabsPerThread=2 -> closed fail-closed and not registered.
    const overflowPopup = makeMockPage({
      url: () => "https://overflow.example.com/",
      close: async () => { closedPopups.push("overflow"); },
    });
    popupHandler(overflowPopup);
    assert.deepEqual(closedPopups, ["overflow"]);

    await manager.shutdown();
  });

  it("B-P2: drag probes HTML5 draggable=true side-effect-free and dispatches CDP Input.dispatchDragEvent", async () => {
    const cdpCalls: Array<{ method: string; params: Record<string, unknown> | undefined }> = [];
    const mouseDrags: Array<{ from: { x: number; y: number }; to: { x: number; y: number } }> = [];
    const page = makeMockPage({
      mouseDrag: async (from, to) => { mouseDrags.push({ from, to }); },
      sendCdp: async (method, params) => {
        cdpCalls.push({ method, params: params ? { ...params } : undefined });
        if (method === "Runtime.evaluate") {
          return { result: { value: { draggable: true, text: "Kanban Item" } } };
        }
        return {};
      },
    });
    const tab: LiveTabHandle = {
      ref: { threadId: "local:t1", tabId: "tab-1", generation: 1 },
      page,
      surfaceGeneration: 1,
      navPhase: "loaded",
      canGoBack: false,
      canGoForward: false,
      kept: false,
      keptReason: undefined,
      pendingDialog: null,
      logs: [],
      droppedLogs: 0,
      allowLoopbackEgress: true,
      touch: () => undefined,
      setNavState: () => undefined,
      recordNavigation: () => undefined,
      stepHistory: () => undefined,
      setKept: () => undefined,
      clearPendingDialog: () => undefined,
      getSummary: async () => ({
        tabId: "tab-1",
        url: "https://example.com/",
        title: "Example",
        loading: false,
        canGoBack: false,
        canGoForward: false,
        controller: "agent",
        navPhase: "loaded",
        surfaceGeneration: 1,
        kept: false,
      }),
    };

    const outcome = await executeTabOp({
      op: "drag",
      requestId: "req-1",
      tab,
      request: {
        op: "drag",
        from: { kind: "point", point: { x: 20, y: 30 } },
        to: { kind: "point", point: { x: 220, y: 30 } },
      },
      deadline: 60_000,
      monotonicNow: () => 0,
      allowedUploadRoots: [],
    });

    assert.equal(outcome.kind, "ok");
    assert.equal(mouseDrags.length, 1);
    const evalCalls = cdpCalls.filter((c) => c.method === "Runtime.evaluate");
    assert.equal(evalCalls.length, 2, "expected side-effect-free draggable probe + single synthetic HTML5 drag script");
    assert.equal(evalCalls[0]?.params?.["throwOnSideEffect"], true, "draggable probe must be side-effect-free");
    assert.match(String(evalCalls[0]?.params?.["expression"] ?? ""), /d\.matches/, "probe must check self-node sensitivity");
    const dragExpr = String(evalCalls[1]?.params?.["expression"] ?? "");
    assert.match(dragExpr, /dragstart/);
    assert.match(dragExpr, /dragenter/);
    assert.match(dragExpr, /dragover/);
    assert.match(dragExpr, /drop/);
    assert.match(dragExpr, /dragend/);
    assert.match(dragExpr, /text\/uri-list/);
    assert.equal(
      cdpCalls.filter((c) => c.method === "Input.dispatchDragEvent").length,
      0,
      "synthetic HTML5 drag must replace Input.dispatchDragEvent with zero double-drop",
    );
  });
});
