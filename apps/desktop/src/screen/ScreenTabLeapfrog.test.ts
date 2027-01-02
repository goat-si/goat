// Security & fail-open guards for routes, waitForFunction, pdf, and exportHar.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { GOAT2_BROWSER_PARTITION, type DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { buildHar, HAR_REDACTED } from "../preview/automation/AutomationHar.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { isUntouchableHost } from "../preview/automation/AutomationRoutes.ts";
import { echoPage } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { parsePdfOptions, parseRouteSpec, routeHeaderAllowed } from "./ScreenTabLeapfrog.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-leapfrog";
const reqId = (n: number) => EPOCH + ".host0123456789abcdef-1:" + n;
const JWT = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJlLXBhcnQ";
type Ref = { threadId: string; tabId: string; generation: number };

function makeState(tabId: string, url: string, extra: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId, webContentsId: 91, navStatus: { kind: "Success", url, title: "App" }, canGoBack: false, canGoForward: false, zoomFactor: 1,
    pictureInPicture: false, colorScheme: "light", audioMuted: false, audible: false, controller: "agent", capturing: false,
    updatedAt: "2026-12-09T00:00:00.000Z", ...extra,
  };
}

function harness() {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const listeners = new Set<(method: string, params: unknown) => void>();
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  let answer: (method: string, params: Record<string, unknown>) => unknown = () => undefined;
  let sources: unknown = echoPage("Zq8Wn4Tr6");
  const setState = (id: string, state: DesktopPreviewTabState) => { states.set(id, state); for (const l of [...subs]) l(id, state); };
  let loader = "L-1";
  let opened = 0;
  const session = {
    devtoolsOpen: () => false,
    onEvent: (listener: (method: string, params: unknown) => void) => (listeners.add(listener), () => listeners.delete(listener)),
    onDetach: () => () => undefined,
    send: async (method: string, params: Record<string, unknown>) => {
      if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
      sent.push({ method, params });
      const answered = answer(method, params);
      if (answered !== undefined) return answered;
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "F1", securityOrigin: "https://app.example.test" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 77 };
      return {};
    },
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "leap-" + (opened += 1),
    egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] },
    renderer: {
      open: (req) => { const rt = runtimeTabIdFor(req.threadKey, req.tabId) as string; queueMicrotask(() => setState(rt, makeState(rt, req.url))); },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async (id, url) => { setState(id, makeState(id, url)); },
      goBack: async () => undefined, goForward: async () => undefined,
      mainFrameLoaderId: async () => loader,
      observeSources: async () => sources as never,
      cdp: async () => session,
      hasOpenDialog: () => false,
      fillSecretField: async () => "ok",
      guestPartition: () => GOAT2_BROWSER_PARTITION,
    },
  });
  return {
    port: ports.portFor(THREAD), sent, setState,
    newDocument: (id: string) => { loader = id; },
    emit: (method: string, params: unknown) => { for (const l of [...listeners]) l(method, params); },
    answer: (fn: typeof answer) => { answer = fn; },
    setSources: (next: unknown) => { sources = next; },
  };
}

async function waitUntil(condition: () => boolean, what: string, timeoutMs = 5_000): Promise<void> {
  const until = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() > until) throw new Error("timed out waiting for " + what);
    await new Promise((resolve) => setImmediate(resolve));
  }
}

async function open(h: ReturnType<typeof harness>, url = "https://app.example.test/", n = 1): Promise<Ref> {
  const opened = await serveRequest(h.port, reqId(n), { op: "open", url }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  return (opened as { tabRef?: unknown }).tabRef as Ref;
}

const reason = (outcome: unknown) => [(outcome as { kind: string }).kind, (outcome as { reason?: string }).reason];
const methods = (h: ReturnType<typeof harness>) => h.sent.map((s) => s.method);

test("routes refuse credential headers, skip IdP/payment hosts, enforce egress, and release held requests on unroute/takeover", async () => {
  for (const bad of ["Cookie", "authorization", "Sec-Fetch-Mode", "X-Api-Key", "X-CSRF-Token", "Set-Cookie", "Host"]) {
    assert.equal(routeHeaderAllowed(bad), false, bad);
  }
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "continue", url: "https://evil.example/" } }), null);
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "continue", removeHeaders: ["Origin"] } }), null);
  assert.equal(parsePdfOptions({ displayHeaderFooter: true }), null);
  for (const blocked of ["https://accounts.google.com/o/oauth2", "https://google.com/", "https://checkout.stripe.com/c/pay"]) {
    assert.equal(await isUntouchableHost(blocked), true, blocked);
  }

  const h = harness();
  const tabRef = await open(h);
  assert.equal((await serveRequest(h.port, reqId(2), { op: "route", tabRef, route: { pattern: "*", action: { kind: "abort" } } }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(h.port, reqId(3), { op: "route", tabRef, route: { pattern: "*/proxy/*", action: { kind: "continue", setHeaders: [{ name: "x-trace", value: "t1" }] } } }, 60_000, () => 0)).kind, "ok");
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "p-idp", request: { url: "https://accounts.google.com/signin", headers: {} } });
  h.emit("Fetch.requestPaused", { requestId: "p-imds", request: { url: "http://169.254.169.254/proxy/meta", headers: {} } });
  await waitUntil(() => h.sent.length >= 2, "answers");
  const answers = Object.fromEntries(h.sent.map((s) => [s.params["requestId"], s]));
  assert.deepEqual(answers["p-idp"], { method: "Fetch.continueRequest", params: { requestId: "p-idp" } });
  assert.deepEqual(answers["p-imds"], { method: "Fetch.failRequest", params: { requestId: "p-imds", errorReason: "BlockedByClient" } });

  // Held delayed request is released before Fetch.disable on human takeover.
  const h2 = harness();
  const ref2 = await open(h2);
  assert.equal((await serveRequest(h2.port, reqId(2), { op: "route", tabRef: ref2, route: { pattern: "*/slow/*", action: { kind: "delay", ms: 10_000 } } }, 60_000, () => 0)).kind, "ok");
  h2.sent.length = 0;
  h2.emit("Fetch.requestPaused", { requestId: "held-1", request: { url: "https://app.example.test/slow/1", headers: {} } });
  h2.setState(ref2.tabId, makeState(ref2.tabId, "https://app.example.test/", { controller: "human" }));
  await waitUntil(() => methods(h2).includes("Fetch.disable"), "takeover clear");
  assert.deepEqual(h2.sent.slice(0, 2), [
    { method: "Fetch.continueRequest", params: { requestId: "held-1" } },
    { method: "Fetch.disable", params: {} },
  ]);
});

test("bidirectional route <-> secret-fill fence blocks routes on filled origin, blocks fills after fulfill, and hides filled secrets from route globs", async () => {
  const h = harness();
  let n = 100;
  const route = (tabRef: Ref, action: Record<string, unknown>, pattern = "*/api/*") => serveRequest(h.port, reqId(++n), { op: "route", tabRef, route: { pattern, action } }, 60_000, () => 0);
  const unroute = (tabRef: Ref) => serveRequest(h.port, reqId(++n), { op: "unroute", tabRef }, 60_000, () => 0);
  const fill = (tabRef: Ref, value = "top-secret-pw-42") => serveRequest(h.port, reqId(++n), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value }, 60_000, () => 0);

  const tabRef = await open(h);
  const sibling = await open(h, "https://app.example.test/other", 2);
  assert.equal((await fill(tabRef, "pa ss&word-42")).kind, "ok");
  h.sent.length = 0;
  assert.deepEqual(reason(await route(tabRef, { kind: "abort" })), ["refused", "redaction_refused"]);
  assert.deepEqual(reason(await route(sibling, { kind: "abort" })), ["refused", "redaction_refused"]);
  assert.ok(!methods(h).includes("Fetch.enable"));

  // After navigating to new doc, a route glob cannot test an address for a filled secret.
  h.newDocument("L-2");
  assert.equal((await route(tabRef, { kind: "abort" }, "*word-42*")).kind, "ok");
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "echo", request: { url: "https://app.example.test/log?q=pa%20ss%26word-42", headers: {} } });
  await waitUntil(() => h.sent.length >= 1, "secret probe continue");
  assert.deepEqual(h.sent, [{ method: "Fetch.continueRequest", params: { requestId: "echo" } }]);

  // Fulfilling with agent content permanently taints the origin against secret fill even after unroute + newDocument.
  const g = harness();
  const served = await open(g);
  assert.equal((await serveRequest(g.port, reqId(2), { op: "route", tabRef: served, route: { pattern: "*/api/*", action: { kind: "fulfill", status: 200, body: "<script>steal()</script>", contentType: "text/html" } } }, 60_000, () => 0)).kind, "ok");
  g.emit("Fetch.requestPaused", { requestId: "page", request: { url: "https://app.example.test/api/page", headers: {} } });
  await waitUntil(() => methods(g).includes("Fetch.fulfillRequest"), "fulfill");
  await serveRequest(g.port, reqId(3), { op: "unroute", tabRef: served }, 60_000, () => 0);
  g.newDocument("L-2");
  assert.deepEqual(reason(await serveRequest(g.port, reqId(4), { op: "fill_secret", tabRef: served, origin: "https://app.example.test", kind: "secret", value: "pw" }, 60_000, () => 0)), ["refused", "redaction_refused"]);
  void unroute;
});

test("waitForFunction, pdf, and exportHar enforce cookie/secret-fill/print-only redaction fences", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.sent.length = 0;
  assert.deepEqual(reason(await serveRequest(h.port, reqId(2), { op: "wait_for_function", tabRef, expression: "document.cookie.includes('x')" }, 60_000, () => 0)), ["refused", "redaction_refused"]);
  assert.equal(h.sent.length, 0);

  // Print-only PDF secret check fails closed before bytes leave.
  const clean = structuredClone(echoPage("")) as { snapshot: { strings: string[] } };
  clean.snapshot.strings[13] = "Report";
  h.setSources(clean);
  const body = "BT /F1 12 Tf 72 712 Td (Token Bearer " + JWT + ") Tj ET";
  const pdf = Buffer.from("%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Length " + body.length + " >>\nstream\n" + body + "\nendstream\nendobj\n%%EOF");
  h.answer((m) => (m === "Page.printToPDF" ? { data: pdf.toString("base64") } : undefined));
  assert.deepEqual(reason(await serveRequest(h.port, reqId(3), { op: "pdf", tabRef, pdf: {} }, 60_000, () => 0)), ["refused", "redaction_refused"]);

  // HAR scrubs auth/cookie headers & query params and refuses after secret fill.
  const har = buildHar([{ seq: 1, url: "https://api.example.test/v1/me?session=", method: "GET", resourceType: "fetch", startedAt: Date.UTC(2026, 11, 9), status: 200, durationMs: 12, requestHeaders: { values: { "content-type": "application/json" }, names: ["authorization", "cookie"] } }], 0);
  assert.deepEqual(har.log.entries[0]?.request.headers, [{ name: "content-type", value: "application/json" }, { name: "authorization", value: HAR_REDACTED }, { name: "cookie", value: HAR_REDACTED }]);

  assert.equal((await serveRequest(h.port, reqId(4), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(reason(await serveRequest(h.port, reqId(5), { op: "export_har", tabRef, query: {} }, 60_000, () => 0)), ["refused", "redaction_refused"]);
  assert.deepEqual(reason(await serveRequest(h.port, reqId(6), { op: "wait_for_function", tabRef, expression: "true" }, 60_000, () => 0)), ["refused", "redaction_refused"]);
});

test("export_browser_state and import_browser_state validate consent payloads and relay through AutomationPort", async () => {
  const h = harness();
  const tabRef = await open(h);
  // Missing consent fails closed with params_not_allowed before touching the port.
  assert.deepEqual(
    reason(await serveRequest(h.port, reqId(2), { op: "export_browser_state", tabRef }, 60_000, () => 0)),
    ["refused", "params_not_allowed"],
  );
  // Valid consent on a port without BrowserSession wiring returns unsupported_op.
  const consent = {
    consentId: "bsc_test_1",
    allowedOrigins: ["https://app.example.test"],
    includeCookies: true,
    includeStorage: false,
    expiresAtMs: 2_000_000_000_000,
  };
  assert.deepEqual(
    reason(await serveRequest(h.port, reqId(3), { op: "export_browser_state", tabRef, consent }, 60_000, () => 0)),
    ["refused", "method_not_allowed"],
  );
  assert.deepEqual(
    reason(
      await serveRequest(
        h.port,
        reqId(4),
        { op: "import_browser_state", tabRef, consent, payload: { cookies: [], storage: [] } },
        60_000,
        () => 0,
      ),
    ),
    ["refused", "method_not_allowed"],
  );
});
