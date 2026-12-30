// tab.emulate / tab.network / tab.wsFrames / tab.analyze: redaction, secret-fill fence, deferred reset, rollback & serialization.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { mediaFeaturesFor } from "../preview/automation/AutomationEmulation.ts";
import { createNetworkRecorder, HTTP_RING, redactPreview, WS_RING } from "../preview/automation/AutomationNetworkRecorder.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-emulate";
const reqId = (n: number) => EPOCH + ".host0123456789abcdef-1:" + n;
const JWT = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlLXBhcnQ";

test("network record keeps no credentials, query values, unsafe headers or tokens, and stays ring-bounded", () => {
  const recorder = createNetworkRecorder();
  recorder.feed("Network.requestWillBeSent", {
    requestId: "r1",
    type: "Fetch",
    timestamp: 10,
    request: {
      url: "https://user:pw@api.example.test/v1/users/42?token=abc123&code=xyz#frag",
      method: "post",
      headers: { Authorization: "Bearer " + JWT, Cookie: "sid=s3cr3t", "X-Api-Key": "k-999", "Content-Type": "application/json" },
    },
  }, 1000);
  recorder.feed("Network.responseReceived", {
    requestId: "r1",
    type: "Fetch",
    response: { status: 401, mimeType: "application/json", headers: { "Set-Cookie": "sid=new", Location: "https://x.test/?sig=zz", "Content-Type": "application/json" } },
  }, 1001);
  recorder.feed("Network.requestWillBeSent", { requestId: "r2", type: "Image", request: { url: "data:image/png;base64,AAAA", method: "GET" } }, 1003);
  const { entries } = recorder.http();
  const serialized = JSON.stringify(entries);
  for (const leak of ["user:pw", "abc123", "xyz", "frag", JWT, "s3cr3t", "k-999", "sid=new", "sig=zz", "AAAA"]) assert.ok(!serialized.includes(leak), leak);
  assert.equal(entries[0]?.url, "https://api.example.test/v1/users/42?token=&code=");
  assert.equal(entries[1]?.url, "data:");
  assert.deepEqual(recorder.http({ url: "token=abc" }).entries, []);

  recorder.feed("Network.webSocketCreated", { requestId: "w1", url: "wss://rt.example.test/socket?auth=t0k3n" }, 2000);
  recorder.feed("Network.webSocketFrameReceived", { requestId: "w1", response: { opcode: 1, payloadData: JSON.stringify({ token: "abc123", msg: "hello", nested: { Authorization: "Bearer " + JWT } }) } }, 2001);
  recorder.feed("Network.webSocketFrameSent", { requestId: "w1", response: { opcode: 2, payloadData: "AAECAwQF" } }, 2002);
  const frames = recorder.ws().entries;
  const wsText = JSON.stringify(frames);
  for (const leak of ["t0k3n", "abc123", JWT]) assert.ok(!wsText.includes(leak), leak);
  assert.equal(frames.find((f) => f.direction === "sent")?.preview, undefined);
  assert.ok(redactPreview("x".repeat(5000)).length <= 256);
  for (const [payload, leaks] of [
    ['{"credentials": {"password": "hunter2"}}', ["hunter2"]],
    ['{"tokens":["secretone","secrettwo"]}', ["secretone", "secrettwo"]],
    ['42["auth",{"token":"zzz-1","room":"lobby"}]', ["zzz-1"]],
    ["hello password: hunter2, next sig=abc", ["hunter2", "abc"]],
    ['{"msg":"Authorization: Bearer abc.def.ghi"}', ["abc.def.ghi"]],
  ] as const) {
    const preview = redactPreview(payload);
    for (const leak of leaks) assert.ok(!preview.includes(leak), payload + " -> " + preview);
  }
  for (let i = 0; i < HTTP_RING + 25; i++) recorder.feed("Network.requestWillBeSent", { requestId: "b" + i, request: { url: "https://cdn.example.test/a" + i + ".js" } }, 3000 + i);
  for (let i = 0; i < WS_RING + 5; i++) recorder.feed("Network.webSocketFrameReceived", { requestId: "w1", response: { opcode: 1, payloadData: "m" + i } }, 4000 + i);
  assert.equal(recorder.http({ limit: 200 }).entries.length, HTTP_RING);
  assert.equal(recorder.ws({ limit: 200 }).entries.length, WS_RING);
});

function makeState(tabId: string, url: string, extra: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId, webContentsId: 91, navStatus: { kind: "Success", url, title: "App" },
    canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "light", audioMuted: false, audible: false, controller: "agent", capturing: false,
    updatedAt: "2026-12-09T00:00:00.000Z", ...extra,
  };
}

function harness() {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const listeners = new Set<(method: string, params: unknown) => void>();
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  let dialogOpen = false;
  let cdpAvailable = true;
  let zoom = 1;
  let failing: string | undefined;
  let holding: { readonly method: string; readonly until: Promise<void> } | undefined;
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  const session = {
    devtoolsOpen: () => false,
    onEvent: (listener: (method: string, params: unknown) => void) => (listeners.add(listener), () => listeners.delete(listener)),
    onDetach: () => () => undefined,
    send: async (method: string, params: Record<string, unknown>) => {
      if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
      sent.push({ method, params });
      if (method === failing) { failing = undefined; throw new Error("interrupted"); }
      if (method === holding?.method) { const { until } = holding; holding = undefined; await until; }
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "F1" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 77 };
      if (method === "Runtime.evaluate") return { result: { value: { title: "App", timing: { ttfbMs: 5 }, dom: { elements: 10 }, storage: { local: { keys: ["theme"], total: 1 }, session: null } } } };
      return {};
    },
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "emu-1",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId) as string;
        queueMicrotask(() => setState(rt, makeState(rt, url)));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async () => "L-1",
      observeSources: async () => "unavailable",
      cdp: async () => (cdpAvailable ? session : "unavailable"),
      hasOpenDialog: () => dialogOpen,
      fillSecretField: async () => "ok",
      zoomControl: () => ({ getZoomFactor: () => zoom, setZoomFactor: (factor) => { zoom = factor; } }),
    },
  });
  return {
    port: ports.portFor(THREAD),
    sent,
    setState,
    zoom: () => zoom,
    setZoom: (factor: number) => { zoom = factor; },
    emit: (method: string, params: unknown) => { for (const l of [...listeners]) l(method, params); },
    setDialog: (open: boolean) => { dialogOpen = open; },
    setCdp: (available: boolean) => { cdpAvailable = available; },
    failNext: (method: string) => { failing = method; },
    holdNext: (method: string): (() => void) => {
      let release = (): void => undefined;
      holding = { method, until: new Promise((resolve) => { release = resolve; }) };
      return release;
    },
  };
}

async function waitUntil(condition: () => boolean, what: string, timeoutMs = 5_000): Promise<void> {
  const until = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() > until) throw new Error("timed out waiting for " + what);
    await new Promise((resolve) => setImmediate(resolve));
  }
}

test("network, wsFrames and analyze run key-only isolated-world probe and refuse after a secret fill", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef: { threadId: string; tabId: string; generation: number } }).tabRef;
  await serveRequest(h.port, reqId(2), { op: "network", tabRef, query: {} }, 60_000, () => 0);
  h.emit("Network.requestWillBeSent", { requestId: "r1", type: "XHR", timestamp: 1, request: { url: "https://api.example.test/v1/me?session=abc", method: "GET", headers: { Authorization: "Bearer " + JWT } } });
  h.emit("Network.webSocketCreated", { requestId: "w1", url: "wss://rt.example.test/live" });
  h.emit("Network.webSocketFrameReceived", { requestId: "w1", response: { opcode: 1, payloadData: '{"password":"hunter2","text":"hi"}' } });

  const badQuery = await serveRequest(h.port, reqId(4), { op: "network", tabRef, query: { includeBody: true } }, 60_000, () => 0);
  assert.deepEqual([badQuery.kind, (badQuery as { reason?: string }).reason], ["refused", "params_not_allowed"]);

  h.sent.length = 0;
  const analyzed = await serveRequest(h.port, reqId(6), { op: "analyze", tabRef }, 60_000, () => 0);
  assert.equal(analyzed.kind, "ok");
  const probe = h.sent.find((s) => s.method === "Runtime.evaluate");
  assert.equal(probe?.params["contextId"], 77);
  assert.ok(!String(probe?.params["expression"]).includes("getItem"));

  assert.equal((await serveRequest(h.port, reqId(7), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0)).kind, "ok");
  for (const [n, request] of [[8, { op: "network", tabRef, query: {} }], [9, { op: "ws_frames", tabRef, query: {} }], [10, { op: "analyze", tabRef }]] as const) {
    const refusedRead = await serveRequest(h.port, reqId(n), request, 60_000, () => 0);
    assert.deepEqual([refusedRead.kind, (refusedRead as { reason?: string }).reason], ["refused", "redaction_refused"], request.op);
  }
});

test("dialog-deferred reset lands on dialog close; failed takeover clear retries on next state event", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef: { threadId: string; tabId: string; generation: number } }).tabRef;
  assert.equal((await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { viewport: { width: 390, height: 844 }, offline: true } }, 60_000, () => 0)).kind, "ok");

  h.sent.length = 0;
  h.setDialog(true);
  const reset = await serveRequest(h.port, reqId(3), { op: "emulate", tabRef, emulation: { reset: true } }, 60_000, () => 0);
  assert.deepEqual((reset as { value?: unknown }).value, { emulation: {}, clearPending: true });
  assert.equal(h.sent.length, 0);
  h.setDialog(false);
  h.emit("Page.javascriptDialogClosed", { result: true });
  await waitUntil(() => h.sent.length >= 2, "deferred reset");
  assert.deepEqual(h.sent.map((s) => s.method), ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"]);

  assert.equal((await serveRequest(h.port, reqId(4), { op: "emulate", tabRef, emulation: { colorScheme: "dark" } }, 60_000, () => 0)).kind, "ok");
  h.sent.length = 0;
  h.setCdp(false);
  h.setState(tabRef.tabId, makeState(tabRef.tabId, "https://app.example.test/", { controller: "human" }));
  for (let i = 0; i < 10; i++) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(h.sent.length, 0);
  h.setCdp(true);
  h.setState(tabRef.tabId, makeState(tabRef.tabId, "https://app.example.test/next", { controller: "human" }));
  await waitUntil(() => h.sent.length >= 1, "retried clear");
  assert.deepEqual(mediaFeaturesFor(91, "light"), [{ name: "prefers-color-scheme", value: "light" }]);
});

test("halfway emulation failure rolls back with zoom; concurrent emulate/reset serialize; thread dispose clears emulation", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef: unknown }).tabRef;
  let n = 1;
  const emulate = (emulation: Record<string, unknown>) => serveRequest(h.port, reqId((n += 1)), { op: "emulate", tabRef, emulation }, 60_000, () => 0);

  // Halfway rollback restores zoom and clears overrides.
  h.setZoom(1.25);
  h.failNext("Network.emulateNetworkConditions");
  assert.notEqual((await emulate({ viewport: { width: 390, height: 844 }, offline: true })).kind, "ok");
  assert.equal(h.zoom(), 1.25);
  assert.deepEqual(h.sent.slice(-2).map((each) => each.method), ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"]);

  // Concurrent reset & next emulate serialize strictly.
  const phone = { viewport: { width: 390, height: 844 }, offline: true };
  assert.equal((await emulate(phone)).kind, "ok");
  h.sent.length = 0;
  const release = h.holdNext("Emulation.clearDeviceMetricsOverride");
  const reset = emulate({ reset: true });
  await waitUntil(() => h.sent.length === 1, "clear start");
  const next = emulate(phone);
  for (let i = 0; i < 10; i++) await new Promise((resolve) => setImmediate(resolve));
  release();
  assert.deepEqual([(await reset).kind, (await next).kind], ["ok", "ok"]);
  assert.deepEqual(
    h.sent.map((e) => e.method).filter((m) => ["Emulation.setDeviceMetricsOverride", "Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"].includes(m)),
    ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions", "Emulation.setDeviceMetricsOverride", "Network.emulateNetworkConditions"],
  );

  // Thread dispose clears emulation and restores zoom.
  h.sent.length = 0;
  h.port.dispose();
  await waitUntil(() => h.zoom() === 1.25, "dispose clear");
  assert.deepEqual(h.sent.map((each) => each.method), ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"]);
});
