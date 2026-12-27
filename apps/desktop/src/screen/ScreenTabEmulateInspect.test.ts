// tab.emulate / tab.network / tab.wsFrames / tab.analyze (2026-12-09): the emulation plan, its reset when a person
// takes the tab, the network record's redaction and caps, and the secret-fill refusal, through the real relay
// (serveRequest) and automation ports with a fake debugger session.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { mediaFeaturesFor } from "../preview/automation/AutomationEmulation.ts";
import { createNetworkRecorder, HTTP_RING, redactPreview, WS_RING } from "../preview/automation/AutomationNetworkRecorder.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { composeMediaFeatures, emulationPlan, mergeEmulation, parseEmulateRequest } from "./ScreenTabEmulate.ts";
import { buildSiteAnalysis, endpointPath } from "./ScreenTabInspect.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-emulate";
const reqId = (n: number) => EPOCH + ".host0123456789abcdef-1:" + n;
const JWT = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlLXBhcnQ";

test("emulate requests are checked, merged and planned so a reset clears exactly what was set", () => {
  assert.deepEqual(parseEmulateRequest({ viewport: { width: 390, height: 844, isMobile: true, hasTouch: true }, colorScheme: "dark" }), {
    viewport: { width: 390, height: 844, isMobile: true, hasTouch: true },
    colorScheme: "dark",
  });
  for (const bad of [{}, { reset: false }, { reset: true, offline: true }, { viewport: { width: 99, height: 800 } }, { latencyMs: 10_001 }, { colorScheme: "sepia" }, { zoom: 2 }, null, []]) {
    assert.equal(parseEmulateRequest(bad), null, JSON.stringify(bad));
  }
  const first = mergeEmulation(null, { viewport: { width: 390, height: 844, hasTouch: true }, colorScheme: "dark" });
  const second = mergeEmulation(first, { offline: true, latencyMs: 200 });
  assert.deepEqual(second, { viewport: { width: 390, height: 844, hasTouch: true }, colorScheme: "dark", offline: true, latencyMs: 200 });
  assert.equal(mergeEmulation(second, { reset: true }), null);
  // Only the network changed: the viewport and media are not touched again.
  assert.deepEqual(emulationPlan(first, second, "light").map((s) => s.method), ["Network.emulateNetworkConditions"]);
  const reset = emulationPlan(second, null, "light");
  assert.deepEqual(reset, [
    { method: "Emulation.clearDeviceMetricsOverride", params: {} },
    { method: "Emulation.setTouchEmulationEnabled", params: { enabled: false } },
    { method: "Emulation.setEmulatedMedia", params: { media: "", features: [{ name: "prefers-color-scheme", value: "light" }] } },
    { method: "Network.emulateNetworkConditions", params: { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 } },
  ]);
  assert.deepEqual(composeMediaFeatures({ reducedMotion: "reduce" }, "dark"), [
    { name: "prefers-color-scheme", value: "dark" },
    { name: "prefers-reduced-motion", value: "reduce" },
  ]);
  assert.deepEqual(emulationPlan(null, null, "system"), []);
});

test("the network record keeps no credentials, query values, unsafe header values or tokens, and stays bounded", () => {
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
  recorder.feed("Network.loadingFinished", { requestId: "r1", timestamp: 10.25, encodedDataLength: 321 }, 1002);
  recorder.feed("Network.requestWillBeSent", { requestId: "r2", type: "Image", request: { url: "data:image/png;base64,AAAA", method: "GET" } }, 1003);
  const { entries } = recorder.http();
  const serialized = JSON.stringify(entries);
  for (const leak of ["user:pw", "abc123", "xyz", "frag", JWT, "s3cr3t", "k-999", "sid=new", "sig=zz", "AAAA"]) assert.ok(!serialized.includes(leak), leak);
  assert.equal(entries[0]?.url, "https://api.example.test/v1/users/42?token=&code=");
  assert.equal(entries[0]?.method, "POST");
  assert.deepEqual(entries[0]?.requestHeaders, { values: { "content-type": "application/json" }, names: ["authorization", "cookie", "x-api-key"] });
  assert.deepEqual(entries[0]?.responseHeaders, { values: { "content-type": "application/json" }, names: ["location", "set-cookie"] });
  assert.equal(entries[0]?.status, 401);
  assert.equal(entries[0]?.durationMs, 250);
  assert.equal(entries[1]?.url, "data:");
  assert.deepEqual(recorder.http({ failedOnly: true }).entries.map((e) => e.seq), [entries[0]?.seq]);
  assert.deepEqual(recorder.http({ url: "token=abc" }).entries, [], "the url filter sees only the scrubbed url");

  recorder.feed("Network.webSocketCreated", { requestId: "w1", url: "wss://rt.example.test/socket?auth=t0k3n" }, 2000);
  recorder.feed("Network.webSocketFrameReceived", { requestId: "w1", response: { opcode: 1, payloadData: JSON.stringify({ token: "abc123", msg: "hello", nested: { Authorization: "Bearer " + JWT } }) } }, 2001);
  recorder.feed("Network.webSocketFrameSent", { requestId: "w1", response: { opcode: 2, payloadData: "AAECAwQF" } }, 2002);
  const frames = recorder.ws().entries;
  const wsText = JSON.stringify(frames);
  for (const leak of ["t0k3n", "abc123", JWT]) assert.ok(!wsText.includes(leak), leak);
  assert.ok(wsText.includes("hello"));
  assert.equal(frames.find((f) => f.direction === "sent")?.preview, undefined, "binary frames carry no preview");
  assert.equal(frames.find((f) => f.direction === "sent")?.size, 6);
  assert.deepEqual(recorder.ws({ direction: "received" }).entries.length, 1);
  assert.ok(redactPreview("x".repeat(5000)).length <= 256);
  // C-Gate P1: nested objects and arrays under a sensitive key, and sensitive keys in text that is not JSON.
  for (const [payload, leaks, keeps] of [
    ['{"credentials": {"password": "hunter2"}}', ["hunter2"], ["credentials"]],
    ['{"tokens":["secretone","secrettwo"]}', ["secretone", "secrettwo"], ["tokens"]],
    ['{"data":{"user":{"apiKey":"k-1","name":"Ada"}},"list":[{"session_id":"s-9"}]}', ["k-1", "s-9"], ["Ada"]],
    ['42["auth",{"token":"zzz-1","room":"lobby"}]', ["zzz-1"], ["42"]],
    ["hello password: hunter2, next sig=abc", ["hunter2", "abc"], ["hello"]],
    ['{"msg":"Authorization: Bearer abc.def.ghi"}', ["abc.def.ghi"], ["msg"]],
  ] as const) {
    const preview = redactPreview(payload);
    for (const leak of leaks) assert.ok(!preview.includes(leak), payload + " -> " + preview);
    for (const keep of keeps) assert.ok(preview.includes(keep), payload + " -> " + preview);
  }

  for (let i = 0; i < HTTP_RING + 25; i++) recorder.feed("Network.requestWillBeSent", { requestId: "b" + i, request: { url: "https://cdn.example.test/a" + i + ".js" } }, 3000 + i);
  for (let i = 0; i < WS_RING + 5; i++) recorder.feed("Network.webSocketFrameReceived", { requestId: "w1", response: { opcode: 1, payloadData: "m" + i } }, 4000 + i);
  const http = recorder.http({ limit: 200 });
  assert.equal(http.entries.length, HTTP_RING);
  assert.equal(http.dropped, 27);
  assert.equal(http.entries.at(-1)?.url, "https://cdn.example.test/a224.js", "newest last");
  assert.equal(recorder.ws({ limit: 200 }).entries.length, WS_RING);
});

test("site analysis groups endpoints by host and folded path and counts failures", () => {
  assert.equal(endpointPath("/v1/users/42/orders/3f2a9c1e-0b1d-4c5e-9f00-1234567890ab"), "/v1/users/:id/orders/:id");
  const http = [
    { seq: 1, url: "https://api.example.test/v1/users/42", method: "GET", resourceType: "fetch", startedAt: 0, status: 200, requestHeaders: { values: {}, names: [] } },
    { seq: 2, url: "https://api.example.test/v1/users/43", method: "PUT", resourceType: "xhr", startedAt: 0, status: 500, requestHeaders: { values: {}, names: [] } },
    { seq: 3, url: "https://api.example.test/graphql", method: "POST", resourceType: "fetch", startedAt: 0, status: 200, requestHeaders: { values: {}, names: [] } },
    { seq: 4, url: "https://cdn.example.test/app.js", method: "GET", resourceType: "script", startedAt: 0, failed: "net::ERR_BLOCKED_BY_CLIENT", requestHeaders: { values: {}, names: [] } },
  ];
  const analysis = buildSiteAnalysis({
    page: { url: "https://app.example.test/", origin: "https://app.example.test", title: "App" },
    probe: { timing: { ttfbMs: 12 }, dom: { elements: 100 }, storage: { local: { keys: ["theme"], total: 1 } } },
    http,
    httpDropped: 0,
    ws: [{ seq: 5, url: "wss://rt.example.test/socket", kind: "open", at: 0 }, { seq: 6, url: "wss://rt.example.test/socket", kind: "frame", at: 1, direction: "received", size: 3 }],
    consoleErrors: 2,
    emulation: { colorScheme: "dark" },
  }) as Record<string, any>;
  assert.deepEqual(analysis["endpoints"].rest, [
    { host: "api.example.test", paths: [{ path: "/v1/users/:id", methods: ["GET", "PUT"], statuses: [200, 500], count: 2, failed: 1 }] },
  ]);
  assert.deepEqual(analysis["endpoints"].graphql, [{ host: "api.example.test", paths: [{ path: "/graphql", methods: ["POST"], statuses: [200], count: 1 }] }]);
  assert.deepEqual(analysis["endpoints"].websocket, [{ url: "wss://rt.example.test/socket", sent: 0, received: 1, open: true }]);
  assert.equal(analysis["failures"].count, 2);
  assert.equal(analysis["consoleErrors"], 2);
  assert.deepEqual(analysis["storageKeys"], { local: { keys: ["theme"], total: 1 } });
  assert.deepEqual(analysis["emulation"], { colorScheme: "dark" });
});

function makeState(tabId: string, url: string, extra: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 91,
    navStatus: { kind: "Success", url, title: "App" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "light",
    audioMuted: false,
    audible: false,
    controller: "agent",
    capturing: false,
    updatedAt: "2026-12-09T00:00:00.000Z",
    ...extra,
  };
}

function harness(failFirstEnable = false) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const listeners = new Set<(method: string, params: unknown) => void>();
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  let dialogOpen = false;
  let incidental = false;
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
      if (failFirstEnable && method === "Emulation.setScriptExecutionDisabled" && params["value"] === false) {
        failFirstEnable = false;
        throw new Error("re-enable interrupted");
      }
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "F1" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 77 };
      if (method === "Runtime.evaluate") {
        return { result: { value: { title: "App", timing: { ttfbMs: 5 }, dom: { elements: 10 }, storage: { local: { keys: ["theme", "draft"], total: 2 }, session: null } } } };
      }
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
      isIncidentalHumanInput: () => incidental,
      fillSecretField: async () => "ok",
      zoomControl: () => ({ getZoomFactor: () => zoom, setZoomFactor: (factor) => { zoom = factor; } }),
    },
  });
  return {
    port: ports.portFor(THREAD),
    sent,
    states,
    setState,
    zoom: () => zoom,
    setZoom: (factor: number) => { zoom = factor; },
    emit: (method: string, params: unknown) => { for (const l of [...listeners]) l(method, params); },
    setDialog: (open: boolean) => { dialogOpen = open; },
    setIncidental: (value: boolean) => { incidental = value; },
    setCdp: (available: boolean) => { cdpAvailable = available; },
    /** The next command of this name fails. */
    failNext: (method: string) => { failing = method; },
    /** The next command of this name is answered only once the returned function is called. */
    holdNext: (method: string): (() => void) => {
      let release = (): void => undefined;
      holding = { method, until: new Promise((resolve) => { release = resolve; }) };
      return release;
    },
  };
}

/** Polls (bounded) until the condition holds; the async reset and recorder hooks settle on their own schedule. */
async function waitUntil(condition: () => boolean, what: string, timeoutMs = 5_000): Promise<void> {
  const until = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() > until) throw new Error("timed out waiting for " + what);
    await new Promise((resolve) => setImmediate(resolve));
  }
}

test("emulate applies through the tab's session, composes with the preview theme, and a person taking the tab clears it", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const tabRef = (opened as { tabRef?: unknown }).tabRef as { threadId: string; tabId: string; generation: number };
  h.sent.length = 0;

  h.setDialog(true);
  const blocked = await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { colorScheme: "dark" } }, 60_000, () => 0);
  assert.deepEqual([blocked.kind, (blocked as { reason?: string }).reason], ["refused", "unavailable"]);
  assert.equal(h.sent.length, 0, "nothing is sent while a JS dialog holds the renderer");
  h.setDialog(false);

  const bad = await serveRequest(h.port, reqId(3), { op: "emulate", tabRef, emulation: { reset: true, offline: true } }, 60_000, () => 0);
  assert.deepEqual([bad.kind, (bad as { reason?: string }).reason], ["refused", "params_not_allowed"]);

  const applied = await serveRequest(h.port, reqId(4), {
    op: "emulate",
    tabRef,
    emulation: { viewport: { width: 390, height: 844, deviceScaleFactor: 3, isMobile: true, hasTouch: true }, colorScheme: "dark", reducedMotion: "reduce", offline: true },
  }, 60_000, () => 0);
  assert.equal(applied.kind, "ok", JSON.stringify(applied));
  assert.deepEqual((applied as { value?: unknown }).value, {
    emulation: { viewport: { width: 390, height: 844, deviceScaleFactor: 3, isMobile: true, hasTouch: true }, colorScheme: "dark", reducedMotion: "reduce", offline: true },
  });
  assert.deepEqual(h.sent.map((s) => s.method), [
    "Emulation.setDeviceMetricsOverride",
    "Emulation.setTouchEmulationEnabled",
    "Emulation.setEmulatedMedia",
    "Network.emulateNetworkConditions",
  ]);
  // The page reads its screen as the emulated device's, never the machine's.
  assert.deepEqual(h.sent[0]?.params, { width: 390, height: 844, deviceScaleFactor: 3, mobile: true, screenWidth: 390, screenHeight: 844 });
  // The preview pane re-sending its theme keeps the agent's media while it lasts.
  assert.deepEqual(mediaFeaturesFor(91, "light"), [
    { name: "prefers-color-scheme", value: "dark" },
    { name: "prefers-reduced-motion", value: "reduce" },
  ]);

  // An incidental click hands the tab back at once: the emulation stays. Any clear it caused would land before the
  // marker below; every clear must come after it, from the real takeover.
  const rt = tabRef.tabId;
  h.sent.length = 0;
  h.setIncidental(true);
  h.setState(rt, makeState(rt, "https://app.example.test/", { controller: "human" }));
  h.setState(rt, makeState(rt, "https://app.example.test/", { controller: "none" }));
  h.sent.push({ method: "MARK", params: {} });

  // A person really takes the tab: everything the agent set is cleared and the preview theme is restored.
  h.setIncidental(false);
  h.setState(rt, makeState(rt, "https://app.example.test/", { controller: "human" }));
  await waitUntil(() => h.sent.length >= 5, "the takeover reset");
  assert.equal(h.sent[0]?.method, "MARK", "no reset for an incidental gesture");
  h.sent.shift();
  assert.deepEqual(h.sent.map((s) => s.method), [
    "Emulation.clearDeviceMetricsOverride",
    "Emulation.setTouchEmulationEnabled",
    "Emulation.setEmulatedMedia",
    "Network.emulateNetworkConditions",
  ]);
  assert.deepEqual(h.sent[2]?.params, { media: "", features: [{ name: "prefers-color-scheme", value: "light" }] });
  assert.deepEqual(h.sent[3]?.params, { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
  assert.deepEqual(mediaFeaturesFor(91, "light"), [{ name: "prefers-color-scheme", value: "light" }]);
  assert.deepEqual(mediaFeaturesFor(91, "system"), [{ name: "prefers-color-scheme", value: "" }], "the preview's own send is unchanged once the agent is gone");
});

test("network, wsFrames and analyze answer redacted records, read storage keys in an isolated world, and refuse after a secret fill", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef?: unknown }).tabRef as { threadId: string; tabId: string; generation: number };
  // Starts the collector (and recorder) before traffic arrives.
  const empty = await serveRequest(h.port, reqId(2), { op: "network", tabRef, query: {} }, 60_000, () => 0);
  assert.equal(empty.kind, "ok", JSON.stringify(empty));
  h.emit("Network.requestWillBeSent", { requestId: "r1", type: "XHR", timestamp: 1, request: { url: "https://api.example.test/v1/me?session=abc", method: "GET", headers: { Authorization: "Bearer " + JWT } } });
  h.emit("Network.responseReceived", { requestId: "r1", type: "XHR", response: { status: 503, mimeType: "application/json", headers: {} } });
  h.emit("Network.webSocketCreated", { requestId: "w1", url: "wss://rt.example.test/live" });
  h.emit("Network.webSocketFrameReceived", { requestId: "w1", response: { opcode: 1, payloadData: '{"password":"hunter2","text":"hi"}' } });

  const net = await serveRequest(h.port, reqId(3), { op: "network", tabRef, query: { failedOnly: true } }, 60_000, () => 0);
  assert.equal(net.kind, "ok", JSON.stringify(net));
  const netValue = (net as { value: { entries: Array<Record<string, unknown>>; truncated: boolean } }).value;
  assert.equal(netValue.entries.length, 1);
  assert.equal(netValue.entries[0]?.["url"], "https://api.example.test/v1/me?session=");
  assert.ok(!JSON.stringify(netValue).includes(JWT));
  const badQuery = await serveRequest(h.port, reqId(4), { op: "network", tabRef, query: { includeBody: true } }, 60_000, () => 0);
  assert.deepEqual([badQuery.kind, (badQuery as { reason?: string }).reason], ["refused", "params_not_allowed"]);

  const ws = await serveRequest(h.port, reqId(5), { op: "ws_frames", tabRef, query: { direction: "received" } }, 60_000, () => 0);
  assert.equal(ws.kind, "ok", JSON.stringify(ws));
  const wsText = JSON.stringify((ws as { value: unknown }).value);
  assert.ok(wsText.includes("hi") && !wsText.includes("hunter2"), wsText);

  h.sent.length = 0;
  const analyzed = await serveRequest(h.port, reqId(6), { op: "analyze", tabRef }, 60_000, () => 0);
  assert.equal(analyzed.kind, "ok", JSON.stringify(analyzed));
  const analysis = (analyzed as { value: Record<string, any> }).value;
  assert.deepEqual(analysis["page"], { url: "https://app.example.test/", origin: "https://app.example.test", title: "App" });
  assert.deepEqual(analysis["storageKeys"], { local: { keys: ["theme", "draft"], total: 2 }, session: null });
  assert.equal(analysis["failures"].count, 1);
  assert.deepEqual(analysis["endpoints"].rest[0].paths[0], { path: "/v1/me", methods: ["GET"], statuses: [503], count: 1, failed: 1 });
  const probe = h.sent.find((s) => s.method === "Runtime.evaluate");
  assert.equal(probe?.params["contextId"], 77, "the probe runs in the isolated world");
  assert.ok(!String(probe?.params["expression"]).includes("getItem"), "the probe reads key names only");

  const filled = await serveRequest(h.port, reqId(7), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0);
  assert.equal(filled.kind, "ok", JSON.stringify(filled));
  for (const [n, request] of [[8, { op: "network", tabRef, query: {} }], [9, { op: "ws_frames", tabRef, query: {} }], [10, { op: "analyze", tabRef }]] as const) {
    const refusedRead = await serveRequest(h.port, reqId(n), request, 60_000, () => 0);
    assert.deepEqual([refusedRead.kind, (refusedRead as { reason?: string }).reason], ["refused", "redaction_refused"], request.op);
  }
});

test("a reset during a JS dialog is accepted as pending and lands when the dialog closes; a failed takeover clear is retried", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef?: unknown }).tabRef as { threadId: string; tabId: string; generation: number };
  const applied = await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { viewport: { width: 390, height: 844 }, offline: true } }, 60_000, () => 0);
  assert.equal(applied.kind, "ok", JSON.stringify(applied));

  // The host's end-of-cell reset arrives while a dialog holds the renderer: never refused, nothing sent yet.
  h.sent.length = 0;
  h.setDialog(true);
  const reset = await serveRequest(h.port, reqId(3), { op: "emulate", tabRef, emulation: { reset: true } }, 60_000, () => 0);
  assert.equal(reset.kind, "ok", JSON.stringify(reset));
  assert.deepEqual((reset as { value?: unknown }).value, { emulation: {}, clearPending: true });
  assert.equal(h.sent.length, 0, "nothing is sent into a renderer paused on a dialog");
  h.setDialog(false);
  h.emit("Page.javascriptDialogClosed", { result: true });
  await waitUntil(() => h.sent.length >= 2, "the deferred reset");
  assert.deepEqual(h.sent.map((s) => s.method), ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"]);

  // A takeover whose clear cannot reach the debugger keeps the record and retries on the next state event.
  const again = await serveRequest(h.port, reqId(4), { op: "emulate", tabRef, emulation: { colorScheme: "dark" } }, 60_000, () => 0);
  assert.equal(again.kind, "ok", JSON.stringify(again));
  h.sent.length = 0;
  h.setCdp(false);
  const rt = tabRef.tabId;
  h.setState(rt, makeState(rt, "https://app.example.test/", { controller: "human" }));
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(h.sent.length, 0, "nothing could be sent");
  h.setCdp(true);
  h.setState(rt, makeState(rt, "https://app.example.test/next", { controller: "human" }));
  await waitUntil(() => h.sent.length >= 1, "the retried clear");
  assert.deepEqual(h.sent, [{ method: "Emulation.setEmulatedMedia", params: { media: "", features: [{ name: "prefers-color-scheme", value: "light" }] } }]);
  assert.deepEqual(mediaFeaturesFor(91, "light"), [{ name: "prefers-color-scheme", value: "light" }]);
});

test("a reset puts back the page zoom a viewport emulation set to 1", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef?: unknown }).tabRef;
  const emulate = (n: number, emulation: Record<string, unknown>) => serveRequest(h.port, reqId(n), { op: "emulate", tabRef, emulation }, 60_000, () => 0);
  h.setZoom(1.25);
  await emulate(2, { colorScheme: "dark" });
  assert.equal(h.zoom(), 1.25, "only a viewport needs a zoom of 1");
  await emulate(3, { viewport: { width: 390, height: 844 } });
  await emulate(4, { viewport: { width: 800, height: 600 } });
  assert.equal(h.zoom(), 1);
  await emulate(5, { reset: true });
  assert.equal(h.zoom(), 1.25);
  h.setZoom(1);
  await emulate(6, { reset: true });
  assert.equal(h.zoom(), 1, "a zoom is put back once");
});

test("an emulation that stops halfway is taken back, with the page zoom", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef?: unknown }).tabRef;
  h.setZoom(1.25);
  h.failNext("Network.emulateNetworkConditions");
  const applied = await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { viewport: { width: 390, height: 844 }, offline: true } }, 60_000, () => 0);
  assert.notEqual(applied.kind, "ok");
  assert.equal(h.zoom(), 1.25);
  assert.deepEqual(h.sent.slice(-2).map((each) => each.method), ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"]);
  assert.deepEqual(h.sent.at(-1)?.params["offline"], false);
});

test("an emulation and a reset of the same tab never mix: each begins once the other is done", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  const tabRef = (opened as { tabRef?: unknown }).tabRef;
  let n = 1;
  const emulate = (emulation: Record<string, unknown>) => serveRequest(h.port, reqId((n += 1)), { op: "emulate", tabRef, emulation }, 60_000, () => 0);
  const phone = { viewport: { width: 390, height: 844 }, offline: true };
  const SET = "Emulation.setDeviceMetricsOverride", CLEAR = "Emulation.clearDeviceMetricsOverride", NETWORK = "Network.emulateNetworkConditions";
  assert.equal((await emulate(phone)).kind, "ok");

  // A new emulation while the reset is still being answered.
  h.sent.length = 0;
  const again = await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: phone }, 60_000, () => 0);
  assert.deepEqual([again.kind, JSON.stringify(again).includes("390"), h.sent.length], ["ok", true, 0], "a repeated request has the same answer");
  let release = h.holdNext(CLEAR);
  const reset = emulate({ reset: true });
  await waitUntil(() => h.sent.length === 1, "the clear");
  const next = emulate(phone);
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
  release();
  assert.deepEqual([(await reset).kind, (await next).kind], ["ok", "ok"]);
  assert.deepEqual(h.sent.map((each) => each.method).filter((method) => [SET, CLEAR, NETWORK].includes(method)), [CLEAR, NETWORK, SET, NETWORK]);
  assert.equal(h.sent.at(-1)?.params["offline"], true);

  // A reset while a new emulation is still being answered.
  h.sent.length = 0;
  release = h.holdNext(SET);
  const wider = emulate({ viewport: { width: 800, height: 600 }, offline: true, colorScheme: "dark" });
  await waitUntil(() => h.sent.some((each) => each.method === SET), "the emulation");
  const undo = emulate({ reset: true });
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(h.sent.some((each) => each.method === CLEAR), false);
  release();
  assert.deepEqual([(await wider).kind, (await undo).kind], ["ok", "ok"]);
  const last = (method: string) => h.sent.map((each) => each.method).lastIndexOf(method);
  assert.ok(last(CLEAR) > last(SET));
  assert.equal(h.sent[last("Emulation.setEmulatedMedia")]?.params["features"] instanceof Array && JSON.stringify(h.sent[last("Emulation.setEmulatedMedia")]?.params).includes("dark"), false);
  h.sent.length = 0;
  await emulate({ reset: true });
  assert.deepEqual(h.sent, [], "nothing is left to clear");
});

test("a thread that ends clears the emulation of its tabs", async () => {
  const h = harness();
  h.setZoom(1.5);
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  await serveRequest(h.port, reqId(2), { op: "emulate", tabRef: (opened as { tabRef?: unknown }).tabRef, emulation: { viewport: { width: 390, height: 844 }, offline: true } }, 60_000, () => 0);
  h.sent.length = 0;
  h.port.dispose();
  await waitUntil(() => h.zoom() === 1.5, "the clear");
  assert.deepEqual(h.sent.map((each) => each.method), ["Emulation.clearDeviceMetricsOverride", "Network.emulateNetworkConditions"]);
});

test("a script execution override survives unrelated changes and resets", () => {
  assert.equal(parseEmulateRequest({ javaScriptEnabled: 0 }), null);
  const request = parseEmulateRequest({ javaScriptEnabled: false });
  assert.ok(request);
  const off = mergeEmulation(null, request);
  assert.deepEqual(emulationPlan(null, off, "system"), [{ method: "Emulation.setScriptExecutionDisabled", params: { value: true } }]);
  const merged = mergeEmulation(off, { offline: true });
  assert.deepEqual(emulationPlan(merged, null, "system").find(s => s.method === "Emulation.setScriptExecutionDisabled")?.params, { value: false });
});

test("a failed script re-enable is retried when a person takes the tab", async () => {
  const h = harness(true);
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const tabRef = (opened as { tabRef: { tabId: string } }).tabRef;
  for (const javaScriptEnabled of [false, true]) {
    const result = await serveRequest(h.port, reqId(javaScriptEnabled ? 3 : 2), { op: "emulate", tabRef, emulation: { javaScriptEnabled } }, 60_000, () => 0);
    assert.equal(result.kind === "ok", !javaScriptEnabled);
  }
  const calls = () => h.sent.filter((step) => step.method === "Emulation.setScriptExecutionDisabled").map((step) => step.params["value"]);
  h.setState(tabRef.tabId, makeState(tabRef.tabId, "https://app.example.test/", { controller: "human" }));
  await waitUntil(() => calls().length >= 3, "script reset");
  assert.deepEqual(calls(), [true, false, false]);
});
