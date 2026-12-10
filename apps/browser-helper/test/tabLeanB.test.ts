import assert from "node:assert/strict";
import { describe, it } from "vitest";
import type { BrowserContextLike, BrowserLike, PageLike } from "../src/pageAdapter.ts";
import { executeTabOp, type LiveTabHandle } from "../src/tabActions.ts";
import type { TabEmulationState } from "../src/tabExtraActions.ts";
import { TabManager } from "../src/tabManager.ts";

type Cdp = { method: string; params: Record<string, unknown> | undefined };

function mockPage(overrides: Partial<PageLike> = {}, url = "https://shop.example.com/cart?x=1"): PageLike {
  let closed = false;
  const closeHandlers: Array<() => void> = [];
  return {
    url: () => url,
    title: async () => "Example",
    goto: async () => undefined,
    goBack: async () => false,
    goForward: async () => false,
    reload: async () => undefined,
    close: async () => { closed = true; for (const fn of closeHandlers) fn(); },
    isClosed: () => closed,
    viewportSize: () => ({ width: 1440, height: 900 }),
    onConsole: () => undefined,
    onPageError: () => undefined,
    onRequestFailed: () => undefined,
    onDialog: () => undefined,
    onMainFrameNavigated: () => undefined,
    onClose: (fn) => closeHandlers.push(fn),
    collectObservationDraft: async () => ({ ref: { threadId: "t", tabId: "tab-1", generation: 1 }, surfaceGeneration: 1, url, title: "Example", elements: [], frames: [] }),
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
  } as PageLike;
}

function handle(page: PageLike, emulation?: { current: TabEmulationState | null }): LiveTabHandle {
  return {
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
    ...(emulation ? { emulation } : {}),
    touch: () => undefined,
    setNavState: () => undefined,
    recordNavigation: () => undefined,
    stepHistory: () => undefined,
    setKept: () => undefined,
    clearPendingDialog: () => undefined,
    getSummary: async () => ({ tabId: "tab-1", url: page.url(), title: "Example", loading: false, canGoBack: false, canGoForward: false, controller: "agent", navPhase: "loaded", surfaceGeneration: 1, kept: false }),
  };
}

const run = (tab: LiveTabHandle, request: Record<string, unknown>) =>
  executeTabOp({ tab, op: String(request["op"]), requestId: "req-1", request, deadline: 60_000, monotonicNow: () => 0, allowedUploadRoots: [] });

function cdpRecorder(answer: (call: Cdp) => unknown = () => ({})): { calls: Cdp[]; sendCdp: NonNullable<PageLike["sendCdp"]> } {
  const calls: Cdp[] = [];
  return { calls, sendCdp: async (method, params) => { const call = { method, params: params ? { ...params } : undefined }; calls.push(call); return answer(call); } };
}

describe("headless emulate", () => {
  it("applies only what changed, tracks state, and a reset restores 1440x900 and the media defaults", async () => {
    const cdp = cdpRecorder();
    const emulation = { current: null as TabEmulationState | null };
    const tab = handle(mockPage({ sendCdp: cdp.sendCdp }), emulation);
    const first = await run(tab, { op: "emulate", emulation: { viewport: { width: 390, height: 844, isMobile: true, hasTouch: true }, colorScheme: "dark" } });
    assert.equal(first.kind, "ok");
    assert.deepEqual(cdp.calls.map((c) => c.method), ["Emulation.setDeviceMetricsOverride", "Emulation.setTouchEmulationEnabled", "Emulation.setEmulatedMedia"]);
    assert.equal(cdp.calls[0]?.params?.["width"], 390);
    assert.equal(cdp.calls[0]?.params?.["mobile"], true);
    assert.deepEqual(emulation.current?.viewport, { width: 390, height: 844, isMobile: true, hasTouch: true });
    cdp.calls.length = 0;
    await run(tab, { op: "emulate", emulation: { offline: true, latencyMs: 200 } });
    assert.deepEqual(cdp.calls.map((c) => c.method), ["Network.emulateNetworkConditions"], "an unchanged viewport is not sent again");
    assert.equal(emulation.current?.colorScheme, "dark", "fields left out keep their value");
    cdp.calls.length = 0;
    const reset = await run(tab, { op: "emulate", emulation: { reset: true } });
    assert.equal(reset.kind, "ok");
    assert.equal(emulation.current, null);
    const metrics = cdp.calls.find((c) => c.method === "Emulation.setDeviceMetricsOverride");
    assert.deepEqual(metrics?.params, { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false, screenWidth: 1440, screenHeight: 900 });
    assert.deepEqual(cdp.calls.find((c) => c.method === "Emulation.setTouchEmulationEnabled")?.params, { enabled: false });
    assert.deepEqual(cdp.calls.find((c) => c.method === "Emulation.setEmulatedMedia")?.params?.["features"], [
      { name: "prefers-color-scheme", value: "light" },
      { name: "prefers-reduced-motion", value: "no-preference" },
    ]);
    assert.deepEqual(cdp.calls.find((c) => c.method === "Network.emulateNetworkConditions")?.params, { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  });

  it("refuses bad requests and pages without a debugger session before sending anything", async () => {
    const cdp = cdpRecorder();
    const tab = handle(mockPage({ sendCdp: cdp.sendCdp }), { current: null });
    for (const emulation of [{}, { reset: true, offline: true }, { viewport: { width: 50, height: 800 } }, { colorScheme: "sepia" }, { latencyMs: 10_001 }, { zoom: 2 }]) {
      const out = await run(tab, { op: "emulate", emulation });
      assert.deepEqual(out, { kind: "refused", reason: "params_not_allowed" }, JSON.stringify(emulation));
    }
    assert.equal(cdp.calls.length, 0);
    const bare = await run(handle(mockPage(), { current: null }), { op: "emulate", emulation: { offline: true } });
    assert.deepEqual(bare, { kind: "refused", reason: "unsupported_op" });
  });
});

describe("headless clear_storage", () => {
  it("clears only the tab's current origin with the mapped storage types and sessionStorage in the page", async () => {
    const cdp = cdpRecorder((call) => (call.method === "Runtime.evaluate" ? { result: { value: true } } : {}));
    const out = await run(handle(mockPage({ sendCdp: cdp.sendCdp })), { op: "clear_storage" });
    assert.equal(out.kind, "ok");
    assert.deepEqual(cdp.calls[0], { method: "Storage.clearDataForOrigin", params: { origin: "https://shop.example.com", storageTypes: "cookies,local_storage,indexeddb,cache_storage,service_workers" } });
    assert.match(String(cdp.calls[1]?.params?.["expression"]), /location\.origin!==o/);
    assert.match(String(cdp.calls[1]?.params?.["expression"]), /"https:\/\/shop\.example\.com"/);
    assert.deepEqual((out as { value?: unknown }).value, { cleared: ["cookies", "local_storage", "session_storage", "indexed_db", "cache_storage", "service_workers"], origin: "https://shop.example.com" });
  });

  it("clears just the kinds asked for", async () => {
    const cdp = cdpRecorder();
    const out = await run(handle(mockPage({ sendCdp: cdp.sendCdp })), { op: "clear_storage", storages: ["indexed_db", "cookies"] });
    assert.equal(out.kind, "ok");
    assert.deepEqual(cdp.calls, [{ method: "Storage.clearDataForOrigin", params: { origin: "https://shop.example.com", storageTypes: "indexeddb,cookies" } }]);
  });

  it("refuses bad kinds and non-web pages with nothing sent", async () => {
    const cdp = cdpRecorder();
    for (const storages of [[], ["cookies", "cookies"], ["passwords"], "cookies"]) {
      const out = await run(handle(mockPage({ sendCdp: cdp.sendCdp })), { op: "clear_storage", storages });
      assert.deepEqual(out, { kind: "refused", reason: "params_not_allowed" }, JSON.stringify(storages));
    }
    const blank = await run(handle(mockPage({ sendCdp: cdp.sendCdp }, "about:blank")), { op: "clear_storage" });
    assert.deepEqual(blank, { kind: "refused", reason: "params_not_allowed" });
    assert.equal(cdp.calls.length, 0);
  });
});

describe("headless drag steps and path", () => {
  it("presses once and moves through every path point with the asked steps", async () => {
    const paths: Array<{ points: ReadonlyArray<{ x: number; y: number }>; steps: number }> = [];
    const segments: unknown[] = [];
    const tab = handle(mockPage({
      mouseDrag: async (from, to) => { segments.push({ from, to }); },
      mouseDragPath: async (points, opts) => { paths.push({ points: [...points], steps: opts.steps }); return "done"; },
    }));
    const out = await run(tab, { op: "drag", from: { kind: "point", point: { x: 1, y: 1 } }, to: { kind: "point", point: { x: 9, y: 9 } }, steps: 12, path: [{ x: 1, y: 1 }, { x: 5, y: 2 }, { x: 9, y: 9 }] });
    assert.equal(out.kind, "ok");
    assert.deepEqual(paths, [{ points: [{ x: 1, y: 1 }, { x: 5, y: 2 }, { x: 9, y: 9 }], steps: 12 }]);
    assert.equal(segments.length, 0, "no per-segment press and release");
    const twoPoint = await run(tab, { op: "drag", from: { kind: "point", point: { x: 1, y: 1 } }, to: { kind: "point", point: { x: 9, y: 9 } }, steps: 30 });
    assert.equal(twoPoint.kind, "ok");
    assert.deepEqual(paths[1], { points: [{ x: 1, y: 1 }, { x: 9, y: 9 }], steps: 30 });
  });

  it("refuses steps out of range and reports a stopped path as an unknown outcome", async () => {
    const tab = handle(mockPage({ mouseDragPath: async () => "stopped" }));
    for (const steps of [0, 65, 1.5, "4"]) {
      const out = await run(tab, { op: "drag", from: { kind: "point", point: { x: 1, y: 1 } }, to: { kind: "point", point: { x: 2, y: 2 } }, steps });
      assert.deepEqual(out, { kind: "refused", reason: "params_not_allowed" }, String(steps));
    }
    const stopped = await run(tab, { op: "drag", from: { kind: "point", point: { x: 1, y: 1 } }, to: { kind: "point", point: { x: 2, y: 2 } }, path: [{ x: 1, y: 1 }, { x: 2, y: 2 }, { x: 3, y: 3 }] });
    assert.deepEqual(stopped, { kind: "unknown", reason: "lost_channel" });
  });
});

describe("headless observe query", () => {
  it("passes a checked query into the page and refuses a malformed one", async () => {
    const seen: unknown[] = [];
    const page = mockPage();
    const collect = page.collectObservationDraft.bind(page);
    const tab = handle(mockPage({ collectObservationDraft: async (input) => { seen.push(input.query); return collect(input); } }));
    assert.equal((await run(tab, { op: "observe", query: { text: "Sign in", role: "button" } })).kind, "ok");
    assert.equal((await run(tab, { op: "observe" })).kind, "ok");
    assert.deepEqual(seen, [{ text: "Sign in", role: "button" }, undefined]);
    for (const query of [{}, { text: "" }, { label: "x" }, "Sign in", { text: "x".repeat(257) }]) {
      assert.deepEqual(await run(tab, { op: "observe", query }), { kind: "refused", reason: "params_not_allowed" }, JSON.stringify(query));
    }
  });
});

describe("headless incognito tabs", () => {
  function manager() {
    const contexts: Array<{ id: number; closed: boolean }> = [];
    const browser: BrowserLike = {
      newContext: async (): Promise<BrowserContextLike> => {
        const record = { id: contexts.length, closed: false };
        contexts.push(record);
        return { newPage: async () => mockPage({}, "about:blank"), close: async () => { record.closed = true; } };
      },
      close: async () => undefined,
      isConnected: () => true,
      onDisconnected: () => undefined,
    };
    const tabs = new TabManager({
      executablePath: "/usr/bin/chromium",
      browserLauncher: async () => browser,
      egressProxyFactory: async () => ({ port: 1080, proxyUrl: "socks5://127.0.0.1:1080", close: async () => undefined }),
      discoveryOptions: { env: {}, platform: "darwin", existsSync: () => true },
    });
    let seq = 0;
    const send = (request: Record<string, unknown>) => tabs.handleTabRequest({ id: tabs.epoch + ".c:" + String(++seq), threadKey: "local:t1", request });
    return { tabs, contexts, send };
  }

  it("gives each incognito tab its own context and closes it with the tab", async () => {
    const { tabs, contexts, send } = manager();
    const a = await send({ op: "open_with_profile", url: "about:blank", profile: { incognito: true } });
    const b = await send({ op: "open_with_profile", url: "about:blank", profile: { incognito: true } });
    const plain = await send({ op: "open", url: "about:blank" });
    assert.equal(a.outcome.kind, "ok");
    assert.equal(b.outcome.kind, "ok");
    assert.equal(plain.outcome.kind, "ok");
    assert.equal(contexts.length, 3, "two incognito contexts plus the thread's shared one");
    const refOf = (r: typeof a) => (r.outcome as { tabRef?: unknown }).tabRef;
    const closed = await send({ op: "close", tabRef: refOf(a) });
    assert.equal(closed.outcome.kind, "ok");
    assert.deepEqual(contexts.map((c) => c.closed), [true, false, false], "only the closed tab's own context is gone");
    await tabs.shutdown();
  });

  it("refuses a named profile instead of opening it in another context", async () => {
    const { tabs, contexts, send } = manager();
    const named = await send({ op: "open_with_profile", url: "about:blank", profile: { profileId: "work" } });
    assert.deepEqual(named.outcome, { kind: "refused", reason: "unsupported_op" });
    const both = await send({ op: "open_with_profile", url: "about:blank", profile: { profileId: "work", incognito: true } });
    assert.deepEqual(both.outcome, { kind: "refused", reason: "params_not_allowed" });
    assert.equal(contexts.length, 0, "nothing was opened");
    await tabs.shutdown();
  });
});

describe("headless observe query after the delivery fence", () => {
  it("never finds an element by text that redaction withheld", async () => {
    const secret = "Zq9sessionTOKENvalue77";
    const url = "https://shop.example.com/";
    const page = mockPage({
      collectDynamicSecrets: async () => ({ cookies: [{ name: "sid", value: secret }], sensitiveValues: [] }),
      collectObservationDraft: async (input) => ({
        ref: input.ref, surfaceGeneration: 1, url, title: "Shop",
        frames: [{ frameId: "main", parentFrameId: null, url }],
        elements: [
          { frameId: "main", backendNodeId: 1, parentBackendNodeId: null, role: "generic", text: "your session " + secret + " is active", bounds: { x: 0, y: 0, width: 10, height: 10 } },
          { frameId: "main", backendNodeId: 2, parentBackendNodeId: null, role: "button", name: "Sign out", bounds: { x: 0, y: 20, width: 10, height: 10 } },
        ],
      }),
    }, url);
    const browser: BrowserLike = {
      newContext: async (): Promise<BrowserContextLike> => ({ newPage: async () => page, close: async () => undefined }),
      close: async () => undefined,
      isConnected: () => true,
      onDisconnected: () => undefined,
    };
    const tabs = new TabManager({
      executablePath: "/usr/bin/chromium",
      browserLauncher: async () => browser,
      egressProxyFactory: async () => ({ port: 1080, proxyUrl: "socks5://127.0.0.1:1080", close: async () => undefined }),
      discoveryOptions: { env: {}, platform: "darwin", existsSync: () => true },
    });
    let seq = 0;
    const send = (request: Record<string, unknown>) => tabs.handleTabRequest({ id: tabs.epoch + ".c:" + String(++seq), threadKey: "local:t1", request });
    const opened = await send({ op: "open", url });
    const tabRef = (opened.outcome as { tabRef?: unknown }).tabRef;
    const ids = async (query: Record<string, string>) => {
      const out = (await send({ op: "observe", tabRef, query })).outcome;
      assert.equal(out.kind, "ok", JSON.stringify(out));
      return ((out as { value?: { elements?: Array<{ backendNodeId: number }> } }).value?.elements ?? []).map((e) => e.backendNodeId);
    };
    assert.deepEqual(await ids({ text: "Zq9sess" }), [], "a guess at the redacted cookie finds nothing");
    assert.deepEqual(await ids({ text: secret }), []);
    assert.deepEqual(await ids({ text: "your session" }), [1], "the redacted element is still found by its visible text");
    assert.deepEqual(await ids({ role: "button", name: "sign" }), [2]);
    await tabs.shutdown();
  });
});


describe("headless incognito popups", () => {
  it("keeps the incognito context until its last page closes", async () => {
    let popupHandler: ((popup: PageLike, opener?: PageLike | null) => void) | undefined;
    const contexts: Array<{ closed: boolean }> = [];
    let rootPage: PageLike | undefined;
    const browser: BrowserLike = {
      newContext: async (): Promise<BrowserContextLike> => {
        const record = { closed: false };
        contexts.push(record);
        return {
          newPage: async () => { rootPage = mockPage({}, "about:blank"); return rootPage; },
          onPopup: (handler) => { popupHandler = handler; },
          close: async () => { record.closed = true; },
        };
      },
      close: async () => undefined,
      isConnected: () => true,
      onDisconnected: () => undefined,
    };
    const tabs = new TabManager({
      executablePath: "/usr/bin/chromium",
      browserLauncher: async () => browser,
      egressProxyFactory: async () => ({ port: 1080, proxyUrl: "socks5://127.0.0.1:1080", close: async () => undefined }),
      discoveryOptions: { env: {}, platform: "darwin", existsSync: () => true },
    });
    let seq = 0;
    const send = (request: Record<string, unknown>) => tabs.handleTabRequest({ id: tabs.epoch + ".c:" + String(++seq), threadKey: "local:t1", request });
    const opened = await send({ op: "open_with_profile", url: "about:blank", profile: { incognito: true } });
    assert.equal(opened.outcome.kind, "ok");
    const popup = mockPage({}, "https://shop.example.com/popup");
    popupHandler?.(popup, rootPage);
    const listed = await send({ op: "list_tabs" });
    const listedTabs = (listed.outcome as { value?: { tabs?: unknown[] } }).value?.tabs ?? [];
    assert.equal(listedTabs.length, 2, "the popup is a tab of the thread");
    await send({ op: "close", tabRef: (opened.outcome as { tabRef?: unknown }).tabRef });
    assert.equal(contexts[0]?.closed, false, "the popup still uses the incognito context");
    await popup.close();
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(contexts[0]?.closed, true, "the last page closing closes the context");
    await tabs.shutdown();
  });
});

