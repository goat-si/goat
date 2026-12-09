// Browser 4.1 (2026-12-09) through the real relay (serveRequest) and automation ports with a fake debugger session:
// tab.route fail-open (unroute, takeover, cell deadline, IdP/payment hosts, egress), waitForFunction's read-only fence,
// tab.pdf's secret check, tab.exportHar's redaction, waitFor download matching and openTab profile readback.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { resolvePartitionScope } from "../preview/BrowserSession.ts";
import { GOAT2_BROWSER_PARTITION, type DesktopPreviewDownloadRecord, type DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { buildHar, HAR_REDACTED } from "../preview/automation/AutomationHar.ts";
import { cdpTruthy, partitionMatchesProfile } from "../preview/automation/AutomationLeapfrogActions.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { isUntouchableHost, mergeHeaders, pickRoute, routeGlob } from "../preview/automation/AutomationRoutes.ts";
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

function harness(options: { readonly partition?: () => string | null; readonly known?: ReadonlyArray<string> } = {}) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const listeners = new Set<(method: string, params: unknown) => void>();
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  const opens: Array<Record<string, unknown>> = [];
  const closes: string[] = [];
  const navigations: string[] = [];
  const downloads: DesktopPreviewDownloadRecord[] = [];
  let answer: (method: string, params: Record<string, unknown>) => unknown = () => ({});
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  const session = {
    devtoolsOpen: () => false,
    onEvent: (listener: (method: string, params: unknown) => void) => (listeners.add(listener), () => listeners.delete(listener)),
    onDetach: () => () => undefined,
    send: async (method: string, params: Record<string, unknown>) => {
      sent.push({ method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "F1" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 77 };
      return answer(method, params);
    },
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "leap-1",
    egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] },
    renderer: {
      open: (request) => {
        opens.push({ ...request });
        const rt = runtimeTabIdFor(request.threadKey, request.tabId) as string;
        queueMicrotask(() => setState(rt, makeState(rt, request.url)));
      },
      close: ({ tabId }) => { closes.push(tabId); },
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async (id, url) => { navigations.push(url); setState(id, makeState(id, url)); },
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async () => "L-1",
      observeSources: async () => echoPage("Zq8Wn4Tr6") as never,
      cdp: async () => session,
      hasOpenDialog: () => false,
      fillSecretField: async () => "ok",
      guestPartition: () => (options.partition ? options.partition() : GOAT2_BROWSER_PARTITION),
      hasPartition: (partition) => (options.known ?? []).includes(partition),
      downloadsFor: () => downloads,
    },
  });
  return {
    port: ports.portFor(THREAD), sent, opens, closes, navigations, downloads, states, setState,
    emit: (method: string, params: unknown) => { for (const l of [...listeners]) l(method, params); },
    answer: (fn: typeof answer) => { answer = fn; },
  };
}

async function waitUntil(condition: () => boolean, what: string, timeoutMs = 5_000): Promise<void> {
  const until = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() > until) throw new Error("timed out waiting for " + what);
    await new Promise((resolve) => setImmediate(resolve));
  }
}

async function open(h: ReturnType<typeof harness>, url = "https://app.example.test/"): Promise<Ref> {
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url }, 60_000, () => 0);
  assert.equal(opened.kind, "ok", JSON.stringify(opened));
  return (opened as { tabRef?: unknown }).tabRef as Ref;
}

const reason = (outcome: unknown) => [(outcome as { kind: string }).kind, (outcome as { reason?: string }).reason];
const methods = (h: ReturnType<typeof harness>) => h.sent.map((s) => s.method);

test("route checks: headers that carry credentials are refused, globs follow CDP, the newest route wins", async () => {
  for (const bad of ["Cookie", "authorization", "Proxy-Foo", "Sec-Fetch-Mode", "X-Api-Key", "X-CSRF-Token", "x-session-id", "Set-Cookie", "Host", "bad name"]) {
    assert.equal(routeHeaderAllowed(bad), false, bad);
  }
  assert.equal(routeHeaderAllowed("x-trace"), true);
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "continue", setHeaders: [{ name: "Cookie", value: "a" }] } }), null);
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "continue", url: "https://evil.example/" } }), null);
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "fulfill", status: 101 } }), null);
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "delay", ms: 10_001 } }), null);
  assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "abort", errorReason: "dns" } }), null);
  assert.deepEqual(parseRouteSpec({ pattern: "*/api/*", action: { kind: "abort" }, times: 2 }), { pattern: "*/api/*", action: { kind: "abort" }, times: 2 });
  assert.equal(parsePdfOptions({ displayHeaderFooter: true }), null);
  assert.equal(parsePdfOptions({ pageRanges: "1; 2" }), null);
  assert.ok(routeGlob("*/api/user?id=*").test("https://app.test/api/user?id=4"));
  assert.ok(routeGlob("https://a.test/\\*literal").test("https://a.test/*literal"));
  assert.ok(!routeGlob("https://a.test/\\*literal").test("https://a.test/xliteral"));
  const routes = [
    { spec: { pattern: "*", action: { kind: "abort" as const } }, match: routeGlob("*"), remaining: null },
    { spec: { pattern: "*/api/*", action: { kind: "delay" as const, ms: 1 } }, match: routeGlob("*/api/*"), remaining: 0 },
  ];
  assert.equal(pickRoute(routes, "https://a.test/api/x")?.spec.pattern, "*", "a spent route never matches");
  assert.deepEqual(mergeHeaders({ Accept: "a", "X-Debug": "1", "x-trace": "old" }, { kind: "continue", setHeaders: [{ name: "X-Trace", value: "new" }], removeHeaders: ["x-debug"] }), [
    { name: "Accept", value: "a" },
    { name: "X-Trace", value: "new" },
  ]);
  for (const blocked of ["https://accounts.google.com/o/oauth2", "https://www.paypal.com/checkout", "https://github.com/login", "https://checkout.stripe.com/c/pay"]) {
    assert.equal(await isUntouchableHost(blocked), true, blocked);
  }
  assert.equal(await isUntouchableHost("https://app.example.test/api"), false);
});

test("routes fulfill, abort and continue on the tab's own session, never touch IdP or payment hosts, and re-check egress", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.sent.length = 0;
  const add = async (n: number, route: unknown) => serveRequest(h.port, reqId(n), { op: "route", tabRef, route }, 60_000, () => 0);
  assert.equal((await add(2, { pattern: "*", action: { kind: "abort" } })).kind, "ok");
  const fulfilled = await add(3, { pattern: "*/api/user", action: { kind: "fulfill", status: 200, body: '{"name":"Ada"}', contentType: "application/json" }, times: 1 });
  assert.deepEqual((fulfilled as { value?: unknown }).value, { routes: 2 });
  assert.equal((await add(4, { pattern: "*/proxy/*", action: { kind: "continue", setHeaders: [{ name: "x-trace", value: "t1" }] } })).kind, "ok");
  assert.deepEqual(h.sent.at(-1), { method: "Fetch.enable", params: { patterns: [
    { urlPattern: "*", requestStage: "Request" }, { urlPattern: "*/api/user", requestStage: "Request" }, { urlPattern: "*/proxy/*", requestStage: "Request" },
  ] } });
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "p-idp", request: { url: "https://accounts.google.com/signin", headers: {} } });
  h.emit("Fetch.requestPaused", { requestId: "p-user", request: { url: "https://app.example.test/api/user", headers: {} } });
  await waitUntil(() => h.sent.length >= 2, "the first two answers");
  h.emit("Fetch.requestPaused", { requestId: "p-user-2", request: { url: "https://app.example.test/api/user", headers: {} } });
  h.emit("Fetch.requestPaused", { requestId: "p-proxy", request: { url: "https://app.example.test/proxy/a", headers: { Accept: "x" } } });
  h.emit("Fetch.requestPaused", { requestId: "p-imds", request: { url: "http://169.254.169.254/proxy/meta", headers: {} } });
  await waitUntil(() => h.sent.filter((s) => s.method.startsWith("Fetch.") && s.method !== "Fetch.enable").length >= 5, "every paused request answered");
  const answers = Object.fromEntries(h.sent.filter((s) => typeof s.params["requestId"] === "string").map((s) => [s.params["requestId"], s]));
  assert.deepEqual(answers["p-idp"], { method: "Fetch.continueRequest", params: { requestId: "p-idp" } }, "IdP hosts continue untouched even under a * abort");
  assert.equal(answers["p-user"]?.method, "Fetch.fulfillRequest");
  assert.equal(Buffer.from(String(answers["p-user"]?.params["body"]), "base64").toString(), '{"name":"Ada"}');
  assert.deepEqual(answers["p-user"]?.params["responseHeaders"], [{ name: "Content-Type", value: "application/json" }]);
  assert.deepEqual(answers["p-user-2"], { method: "Fetch.failRequest", params: { requestId: "p-user-2", errorReason: "Failed" } }, "times: 1 is spent; the * abort applies");
  assert.deepEqual(answers["p-proxy"], { method: "Fetch.continueRequest", params: { requestId: "p-proxy", headers: [{ name: "Accept", value: "x" }, { name: "x-trace", value: "t1" }] } });
  assert.deepEqual(answers["p-imds"], { method: "Fetch.failRequest", params: { requestId: "p-imds", errorReason: "BlockedByClient" } }, "a continued request still passes the egress guard");
});

test("unroute, a person taking the tab and the cell deadline each let every held request go before Fetch is disabled", async () => {
  for (const ending of ["unroute", "takeover", "deadline"] as const) {
    const h = harness();
    const tabRef = await open(h);
    const budget = ending === "deadline" ? 1_500 : 60_000;
    const added = await serveRequest(h.port, reqId(2), { op: "route", tabRef, route: { pattern: "*/slow/*", action: { kind: "delay", ms: 10_000 } } }, budget, () => 0);
    assert.equal(added.kind, "ok", ending + " " + JSON.stringify(added));
    h.sent.length = 0;
    h.emit("Fetch.requestPaused", { requestId: "held-1", request: { url: "https://app.example.test/slow/1", headers: {} } });
    for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(methods(h), [], ending + ": the delay holds the request");
    if (ending === "unroute") {
      const cleared = await serveRequest(h.port, reqId(3), { op: "unroute", tabRef }, 60_000, () => 0);
      assert.deepEqual((cleared as { value?: unknown }).value, { routes: 0 });
    } else if (ending === "takeover") {
      h.setState(tabRef.tabId, makeState(tabRef.tabId, "https://app.example.test/", { controller: "human" }));
    }
    await waitUntil(() => methods(h).includes("Fetch.disable"), ending + ": the clear", 5_000);
    const firstTwo = h.sent.slice(0, 2);
    assert.deepEqual(firstTwo, [
      { method: "Fetch.continueRequest", params: { requestId: "held-1" } },
      { method: "Fetch.disable", params: {} },
    ], ending);
    for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
    assert.equal(h.sent.filter((s) => s.params["requestId"] === "held-1").length, 1, ending + ": the held request is answered once");
  }
});

test("waitForFunction evaluates read-only, keeps the cookie and secret-fill fences, and masks what it returns", async () => {
  const h = harness();
  const tabRef = await open(h);
  let polls = 0;
  h.answer((method, params) => {
    if (method !== "Runtime.evaluate" || params["contextId"] !== undefined) return {};
    polls += 1;
    if (String(params["expression"]).includes("sideEffect")) return { exceptionDetails: { exception: { description: "EvalError: Possible side-effect in debug-evaluate" } } };
    return polls < 3 ? { result: { type: "boolean", value: false } } : { result: { type: "object", value: { ready: true, pw: "Zq8Wn4Tr6" } } };
  });
  const met = await serveRequest(h.port, reqId(2), { op: "wait_for_function", tabRef, expression: "window.app && window.app.state", timeoutMs: 5_000, pollingMs: 50 }, 60_000, () => 0);
  assert.equal(met.kind, "ok", JSON.stringify(met));
  const value = (met as { value: { status: string; met: boolean; value: { ready: boolean; pw: string }; polls: number } }).value;
  assert.deepEqual([value.status, value.met, value.polls, value.value.ready], ["met", true, 3, true]);
  assert.notEqual(value.value.pw, "Zq8Wn4Tr6", "a page secret in the value is masked");
  const evaluations = h.sent.filter((s) => s.method === "Runtime.evaluate" && s.params["contextId"] === undefined);
  assert.ok(evaluations.length === 3 && evaluations.every((s) => s.params["throwOnSideEffect"] === true && s.params["returnByValue"] === true));

  const sideEffect = await serveRequest(h.port, reqId(3), { op: "wait_for_function", tabRef, expression: "sideEffect()", timeoutMs: 1_000 }, 60_000, () => 0);
  assert.deepEqual(reason(sideEffect), ["refused", "evaluation_failed"]);
  h.sent.length = 0;
  const cookie = await serveRequest(h.port, reqId(4), { op: "wait_for_function", tabRef, expression: "document.cookie.includes('x')" }, 60_000, () => 0);
  assert.deepEqual(reason(cookie), ["refused", "redaction_refused"]);
  assert.equal(h.sent.length, 0, "a cookie read is refused before anything runs");
  // Like evaluate, the read taints the document: a secret fill on it is refused afterwards.
  const tainted = await serveRequest(h.port, reqId(5), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0);
  assert.deepEqual(reason(tainted), ["refused", "redaction_refused"]);
  // And a page fenced by a fill refuses the read before anything runs.
  const g = harness();
  const fresh = await open(g);
  const filled = await serveRequest(g.port, reqId(2), { op: "fill_secret", tabRef: fresh, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0);
  assert.equal(filled.kind, "ok", JSON.stringify(filled));
  g.sent.length = 0;
  const fenced = await serveRequest(g.port, reqId(3), { op: "wait_for_function", tabRef: fresh, expression: "true" }, 60_000, () => 0);
  assert.deepEqual(reason(fenced), ["refused", "redaction_refused"]);
  assert.ok(!methods(g).includes("Runtime.evaluate"), "nothing runs on a fenced page");
  assert.equal(cdpTruthy({ type: "number", unserializableValue: "NaN" }), false);
  assert.equal(cdpTruthy({ type: "object", value: null }), false);
  assert.equal(cdpTruthy({ type: "string", value: "x" }), true);
});

test("pdf prints only a page with no secret on it, without header or footer, and reports its pages", async () => {
  const h = harness();
  const tabRef = await open(h);
  let pageText = "Quarterly report";
  let cross: string[] = [];
  const pdf = Buffer.from("%PDF-1.7\n1 0 obj << /Type /Pages /Count 2 >> endobj 2 0 obj << /Type /Page >> endobj 3 0 obj << /Type /Page >> endobj\n%%EOF");
  h.answer((method, params) => {
    if (method === "Runtime.evaluate" && params["contextId"] === 77) return { result: { value: { text: pageText, over: false, cross } } };
    if (method === "Page.printToPDF") return { data: pdf.toString("base64") };
    return {};
  });
  const printed = await serveRequest(h.port, reqId(2), { op: "pdf", tabRef, pdf: { paper: "a4", landscape: true } }, 60_000, () => 0);
  assert.equal(printed.kind, "ok", JSON.stringify(printed));
  assert.deepEqual((printed as { value: { pages: number; bytes: number } }).value.pages, 2);
  const call = h.sent.find((s) => s.method === "Page.printToPDF");
  assert.equal(call?.params["displayHeaderFooter"], false);
  assert.equal(call?.params["paperWidth"], 8.27);
  assert.equal(call?.params["landscape"], true);
  for (const [text, frames, why] of [
    ["Your password is Zq8Wn4Tr6", [], "a page secret"],
    ["Token: Bearer " + JWT, [], "a bearer token"],
    ["Pay now", ["https://checkout.stripe.com/c/pay/cs_123"], "a payment frame"],
  ] as const) {
    pageText = text;
    cross = [...frames];
    h.sent.length = 0;
    const refused = await serveRequest(h.port, reqId(3), { op: "pdf", tabRef, pdf: {} }, 60_000, () => 0);
    assert.deepEqual(reason(refused), ["refused", "redaction_refused"], why);
    assert.ok(!methods(h).includes("Page.printToPDF"), why + ": nothing printed");
  }
});

test("exportHar builds HAR 1.2 from the scrubbed record and refuses after a secret fill", async () => {
  const har = buildHar([{ seq: 1, url: "https://api.example.test/v1/me?session=&page=", method: "GET", resourceType: "fetch", startedAt: Date.UTC(2026, 11, 9), status: 200, durationMs: 12, requestHeaders: { values: { "content-type": "application/json" }, names: ["authorization", "cookie"] } }], 0);
  const entry = har.log.entries[0];
  assert.equal(har.log.version, "1.2");
  assert.deepEqual(entry?.request.headers, [{ name: "content-type", value: "application/json" }, { name: "authorization", value: HAR_REDACTED }, { name: "cookie", value: HAR_REDACTED }]);
  assert.deepEqual(entry?.request.queryString, [{ name: "session", value: "" }, { name: "page", value: "" }]);
  assert.deepEqual(entry?.request.cookies, []);
  assert.equal(entry?.startedDateTime, "2026-12-09T00:00:00.000Z");

  const h = harness();
  const tabRef = await open(h);
  const first = await serveRequest(h.port, reqId(2), { op: "export_har", tabRef, query: {} }, 60_000, () => 0);
  assert.equal(first.kind, "ok", JSON.stringify(first));
  h.emit("Network.requestWillBeSent", { requestId: "r1", type: "XHR", request: { url: "https://api.example.test/v1/me?token=abc123", method: "GET", headers: { Authorization: "Bearer " + JWT, Accept: "application/json" } } });
  h.emit("Network.responseReceived", { requestId: "r1", type: "XHR", response: { status: 200, mimeType: "application/json", headers: { "Set-Cookie": "sid=s3cr3t" } } });
  const out = await serveRequest(h.port, reqId(3), { op: "export_har", tabRef, query: { url: "/v1/" } }, 60_000, () => 0);
  assert.equal(out.kind, "ok", JSON.stringify(out));
  const text = JSON.stringify((out as { value: unknown }).value);
  for (const leak of [JWT, "abc123", "s3cr3t"]) assert.ok(!text.includes(leak), leak);
  assert.ok(text.includes('"name":"authorization","value":"[redacted]"'), text);
  const filled = await serveRequest(h.port, reqId(4), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0);
  assert.equal(filled.kind, "ok");
  assert.deepEqual(reason(await serveRequest(h.port, reqId(5), { op: "export_har", tabRef, query: {} }, 60_000, () => 0)), ["refused", "redaction_refused"]);
});

test("waitFor download answers a download the tab started after the agent's latest action, each one once", async () => {
  const h = harness();
  const tabRef = await open(h);
  const record = (id: string, filename: string, startedAt: number, state: DesktopPreviewDownloadRecord["state"] = "completed"): DesktopPreviewDownloadRecord =>
    ({ id, url: "https://app.example.test/export?token=t0k3n", filename, mimeType: "text/csv", savePath: "/tmp/goat2-downloads/" + filename, totalBytes: 10, receivedBytes: 10, state, startedAt, completedAt: startedAt, webContentsId: 91 });
  h.downloads.push(record("old", "old.csv", Date.now() - 60_000));
  // An agent action (emulate is an effect) marks the start of the window.
  assert.equal((await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { colorScheme: "dark" } }, 60_000, () => 0)).kind, "ok");
  h.downloads.push(record("new", "report.csv", Date.now()));
  h.downloads.push(record("pdf", "report.pdf", Date.now()));
  const got = await serveRequest(h.port, reqId(3), { op: "wait_for_download", tabRef, filename: ".csv", timeoutMs: 1_000 }, 60_000, () => 0);
  assert.equal(got.kind, "ok", JSON.stringify(got));
  const download = (got as { value: { met: boolean; download: Record<string, unknown> } }).value;
  assert.equal(download.met, true);
  assert.equal(download.download["filename"], "report.csv");
  assert.equal(download.download["url"], "https://app.example.test/export?token=", "the url is scrubbed");
  const again = await serveRequest(h.port, reqId(4), { op: "wait_for_download", tabRef, filename: ".csv", timeoutMs: 200 }, 60_000, () => 0);
  assert.deepEqual((again as { value: unknown }).value, { status: "timeout", met: false }, "consumed once; the older one predates the action");
});

test("openTab in a profile opens on about:blank, reads the partition back and only then loads the page", async () => {
  const work = resolvePartitionScope("goat2-local", "work").partition;
  const good = harness({ partition: () => work, known: [work] });
  const opened = await serveRequest(good.port, reqId(1), { op: "open_with_profile", url: "https://app.example.test/", profile: { profileId: "work" } }, 60_000, () => 0);
  assert.equal(opened.kind, "ok", JSON.stringify(opened));
  assert.deepEqual([good.opens[0]?.["url"], good.opens[0]?.["profileId"]], ["about:blank", "work"]);
  assert.deepEqual(good.navigations, ["https://app.example.test/"]);

  // An older renderer ignores the profile: the guest is in the default profile, so it is closed before the page loads.
  const fallback = harness({ partition: () => GOAT2_BROWSER_PARTITION, known: [work] });
  const refused = await serveRequest(fallback.port, reqId(1), { op: "open_with_profile", url: "https://app.example.test/", profile: { profileId: "work" } }, 60_000, () => 0);
  assert.deepEqual(reason(refused), ["refused", "method_not_allowed"]);
  assert.deepEqual(fallback.navigations, [], "the agent's page never loads in the person's default profile");
  assert.equal(fallback.closes.length, 1);

  const unknown = harness({ known: [] });
  assert.deepEqual(reason(await serveRequest(unknown.port, reqId(1), { op: "open_with_profile", url: "https://app.example.test/", profile: { profileId: "brand-new" } }, 60_000, () => 0)), ["refused", "params_not_allowed"]);
  assert.equal(unknown.opens.length, 0, "an agent never creates a persistent profile");
  const both = harness({ known: [work] });
  assert.deepEqual(reason(await serveRequest(both.port, reqId(1), { op: "open_with_profile", url: "https://app.example.test/", profile: { profileId: "work", incognito: true } }, 60_000, () => 0)), ["refused", "params_not_allowed"]);

  const memory = resolvePartitionScope("goat2-local", "incognito", true).partition;
  assert.equal(partitionMatchesProfile(memory, THREAD, { incognito: true }), true);
  assert.equal(partitionMatchesProfile(GOAT2_BROWSER_PARTITION, THREAD, { incognito: true }), false);
  assert.equal(partitionMatchesProfile(work, THREAD, { profileId: "work" }), true);
  assert.equal(partitionMatchesProfile(work, THREAD, { profileId: "other" }), false);
});
