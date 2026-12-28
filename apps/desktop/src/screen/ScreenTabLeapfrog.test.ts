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
import { isUntouchableHost, mergeHeaders, pickRoute, ROUTE_MAX_PER_TAB, routeGlob } from "../preview/automation/AutomationRoutes.ts";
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

function harness(options: { readonly onEvaluate?: () => Promise<void>; readonly partition?: () => string | null; readonly known?: ReadonlyArray<string> } = {}) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const listeners = new Set<(method: string, params: unknown) => void>();
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  const opens: Array<Record<string, unknown>> = [];
  const closes: string[] = [];
  const navigations: string[] = [];
  const downloads: DesktopPreviewDownloadRecord[] = [];
  let answer: (method: string, params: Record<string, unknown>) => unknown = () => undefined;
  let sources: unknown = echoPage("Zq8Wn4Tr6");
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  let devtoolsReadsLeft = Number.POSITIVE_INFINITY;
  let loader = "L-1";
  let opened = 0;
  const session = {
    devtoolsOpen: () => (devtoolsReadsLeft -= 1) < 0,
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
  let clock = Date.now();
  let onDownloadsPoll: (() => void) | undefined;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "leap-" + (opened += 1),
    now: () => clock,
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
      mainFrameLoaderId: async () => loader,
      observeSources: async () => sources as never,
      cdp: async () => session,
      hasOpenDialog: () => false,
      fillSecretField: async () => "ok",
      evaluateExpression: async (_id, expression) => {
        await options.onEvaluate?.();
        if (expression.includes("triggerDownload")) {
          const startedAt = clock;
          downloads.push({
            id: "eval-dl",
            url: "https://app.example.test/files/from-eval.csv",
            filename: "from-eval.csv",
            mimeType: "text/csv",
            savePath: "/tmp/goat2-agent-downloads/from-eval.csv",
            totalBytes: 77,
            receivedBytes: 77,
            state: "completed",
            startedAt,
            completedAt: startedAt,
            webContentsId: 91,
          });
        }
        if (expression.includes("readOnlyCheck")) return { value: "ok", readOnly: true as const };
        return { value: true };
      },
      guestPartition: () => (options.partition ? options.partition() : GOAT2_BROWSER_PARTITION),
      hasPartition: (partition) => (options.known ?? []).includes(partition),
      downloadsFor: () => { onDownloadsPoll?.(); return downloads; },
    },
  });
  return {
    port: ports.portFor(THREAD), sent, opens, closes, navigations, downloads, states, setState,
    now: () => clock,
    /** The page shows another document from now on. */
    newDocument: (id: string) => { loader = id; },
    /** DevTools opens after the session was asked about it this many more times. */
    openDevtoolsAfterReads: (reads: number) => { devtoolsReadsLeft = reads; },
    advanceClock: (ms: number) => { clock += ms; },
    setOnDownloadsPoll: (fn: (() => void) | undefined) => { onDownloadsPoll = fn; },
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
  for (const header of ["Origin", "Referer", "Sec-Fetch-Site", "Cookie"]) {
    assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "continue", setHeaders: [{ name: header, value: "x" }] } }), null, "set " + header);
    assert.equal(parseRouteSpec({ pattern: "*", action: { kind: "continue", removeHeaders: [header] } }), null, "remove " + header);
  }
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
  // Parent domains too: a wildcard route never reaches google.com above accounts.google.com.
  for (const blocked of ["https://accounts.google.com/o/oauth2", "https://google.com/", "https://www.paypal.com/checkout", "https://github.com/login", "https://checkout.stripe.com/c/pay"]) {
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

/** Adds routes and fills secrets under running request ids. */
function secretSteps(h: ReturnType<typeof harness>) {
  let n = 100;
  return {
    route: (tabRef: Ref, action: Record<string, unknown>, pattern = "*/api/*") => serveRequest(h.port, reqId((n += 1)), { op: "route", tabRef, route: { pattern, action } }, 60_000, () => 0),
    unroute: (tabRef: Ref) => serveRequest(h.port, reqId((n += 1)), { op: "unroute", tabRef }, 60_000, () => 0),
    fill: (tabRef: Ref, value = "top-secret-pw-42") => serveRequest(h.port, reqId((n += 1)), { op: "fill_secret", tabRef, origin: "https://app.example.test", kind: "secret", value }, 60_000, () => 0),
  };
}
const ACTIONS = [{ kind: "fulfill", status: 200, body: "<script>steal()</script>", contentType: "text/html" }, { kind: "abort" }, { kind: "delay", ms: 1 }, { kind: "continue", setHeaders: [{ name: "x-trace", value: "t" }] }];

test("no route is added to a page that may hold a filled secret, nor to another tab on its origin, until it shows a new document", async () => {
  const h = harness();
  const { route, fill } = secretSteps(h);
  const tabRef = await open(h);
  const sibling = await open(h, "https://app.example.test/other", 2);
  const elsewhere = await open(h, "https://unrelated.example.test/", 3);
  assert.equal((await fill(tabRef)).kind, "ok");
  h.sent.length = 0;
  for (const action of ACTIONS) {
    assert.deepEqual(reason(await route(tabRef, action)), ["refused", "redaction_refused"], action.kind);
    assert.deepEqual(reason(await route(sibling, action)), ["refused", "redaction_refused"], action.kind);
  }
  assert.ok(!methods(h).includes("Fetch.enable"), "nothing was intercepted");
  assert.equal((await route(elsewhere, { kind: "abort" })).kind, "ok");
  h.newDocument("L-2");
  assert.equal((await route(tabRef, { kind: "abort" })).kind, "ok");
});

test("no secret is filled while a route is on the tab or on another tab of its origin, nor after a route answered with the agent's content", async () => {
  const h = harness();
  const { route, unroute, fill } = secretSteps(h);
  const tabRef = await open(h);
  const sibling = await open(h, "https://app.example.test/other", 2);
  for (const routed of [tabRef, sibling]) {
    assert.equal((await route(routed, { kind: "abort" })).kind, "ok");
    assert.deepEqual(reason(await fill(tabRef)), ["refused", "redaction_refused"]);
    await unroute(routed);
  }
  assert.equal((await route(tabRef, ACTIONS[0] as Record<string, unknown>)).kind, "ok");
  await unroute(tabRef);
  assert.equal((await fill(tabRef)).kind, "ok", "a removed route that answered nothing leaves nothing behind");

  const g = harness();
  const steps = secretSteps(g);
  const served = await open(g);
  const elsewhere = await open(g, "https://unrelated.example.test/", 2);
  assert.equal((await steps.route(elsewhere, ACTIONS[0] as Record<string, unknown>)).kind, "ok");
  assert.equal((await steps.route(served, ACTIONS[0] as Record<string, unknown>)).kind, "ok");
  g.sent.length = 0;
  g.emit("Fetch.requestPaused", { requestId: "page", request: { url: "https://app.example.test/api/page", headers: {} } });
  await waitUntil(() => methods(g).includes("Fetch.fulfillRequest"), "the answer");
  await steps.unroute(served);
  g.newDocument("L-2");
  assert.deepEqual(reason(await steps.fill(served)), ["refused", "redaction_refused"], "its script may live on in a later document");
});

test("a secret filled into a frame of another origin keeps routes off its page and the frame's origin, and routes keep it out", async () => {
  const FRAME = "https://idp.example.test";
  const framed = (h: ReturnType<typeof harness>, tabRef: Ref, n: number) => serveRequest(h.port, reqId(n), {
    op: "fill_secret", tabRef, origin: FRAME, kind: "secret", value: "top-secret-pw-42",
    target: { kind: "ref", elementRef: { backendNodeId: 7, frameId: "frame-idp" } },
  } as unknown as Parameters<typeof serveRequest>[2], 60_000, () => 0);
  const h = harness();
  const { route } = secretSteps(h);
  const page = await open(h);
  const sameAsFrame = await open(h, FRAME + "/login", 2);
  const filled = await framed(h, page, 50);
  assert.equal(filled.kind, "ok", JSON.stringify(filled));
  h.sent.length = 0;
  for (const tabRef of [page, sameAsFrame]) assert.deepEqual(reason(await route(tabRef, { kind: "abort" })), ["refused", "redaction_refused"]);
  assert.ok(!methods(h).includes("Fetch.enable"));

  for (const url of ["https://app.example.test/", FRAME + "/login"]) {
    const g = harness();
    const target = await open(g);
    const routed = url.startsWith(FRAME) ? await open(g, url, 2) : target;
    assert.equal((await secretSteps(g).route(routed, { kind: "abort" })).kind, "ok");
    assert.deepEqual(reason(await framed(g, target, 50)), ["refused", "redaction_refused"], url);
  }
});

test("a route cannot test an address for a filled secret", async () => {
  const h = harness();
  const { route, fill } = secretSteps(h);
  const tabRef = await open(h);
  assert.equal((await fill(tabRef, "pa ss&word-42")).kind, "ok");
  h.newDocument("L-2");
  await route(tabRef, { kind: "abort" }, "*word-42*");
  await route(tabRef, { kind: "abort" }, "*q=pa*");
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "echo", request: { url: "https://app.example.test/log?q=pa%20ss%26word-42", headers: {} } });
  await waitUntil(() => h.sent.length >= 1, "the answer");
  assert.deepEqual(h.sent, [{ method: "Fetch.continueRequest", params: { requestId: "echo" } }], "the request goes on as if no route matched");
  // Everything else about the address still counts.
  await route(tabRef, { kind: "abort" }, "https://app.example.test/log?*");
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "echo-2", request: { url: "https://app.example.test/log?q=pa%20ss%26word-42", headers: {} } });
  await waitUntil(() => h.sent.length >= 1, "the answer");
  assert.equal(h.sent[0]?.method, "Fetch.failRequest");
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

/** echoPage without its secret and with the displayed cookie line replaced by ordinary text. */
function cleanPage(text: string) {
  const page = structuredClone(echoPage("")) as { snapshot: { strings: string[] } };
  page.snapshot.strings[13] = text;
  return page;
}

test("pdf prints only a page whose every DOM string and frame was checked, without header or footer", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.setSources(cleanPage("Quarterly report"));
  let frameTree: unknown = { frame: { id: "F1", securityOrigin: "https://app.example.test" }, childFrames: [{ frame: { id: "F2", securityOrigin: "https://app.example.test" } }] };
  const twoPages = Buffer.from("%PDF-1.7\n1 0 obj << /Type /Pages /Count 2 >> endobj 2 0 obj << /Type /Page >> endobj 3 0 obj << /Type /Page >> endobj\n%%EOF");
  let pdf = twoPages;
  h.answer((method) => {
    if (method === "Page.getFrameTree") return { frameTree };
    if (method === "Page.printToPDF") return { data: pdf.toString("base64") };
    return undefined;
  });
  const printed = await serveRequest(h.port, reqId(2), { op: "pdf", tabRef, pdf: { paper: "a4", landscape: true } }, 60_000, () => 0);
  assert.equal(printed.kind, "ok", JSON.stringify(printed));
  assert.equal((printed as { value: { pages: number } }).value.pages, 2);
  const call = h.sent.find((s) => s.method === "Page.printToPDF");
  assert.deepEqual([call?.params["displayHeaderFooter"], call?.params["paperWidth"], call?.params["landscape"]], [false, 8.27, true]);
  const cases: Array<[string, () => void]> = [
    // A field secret anywhere in the DOM (a password field included, closed shadow roots included in the snapshot).
    ["a page secret in a field", () => h.setSources(echoPage("Zq8Wn4Tr6"))],
    ["a token in the page text", () => h.setSources(cleanPage("Token: Bearer " + JWT))],
    ["a frame from another site", () => { h.setSources(cleanPage("Report")); frameTree = { frame: { id: "F1", securityOrigin: "https://app.example.test" }, childFrames: [{ frame: { id: "F9", securityOrigin: "https://ads.example" } }] }; }],
  ];
  for (const [why, arrange] of cases) {
    arrange();
    h.sent.length = 0;
    const refused = await serveRequest(h.port, reqId(3), { op: "pdf", tabRef, pdf: {} }, 60_000, () => 0);
    assert.deepEqual(reason(refused), ["refused", "redaction_refused"], why);
    assert.ok(!methods(h).includes("Page.printToPDF"), why + ": nothing printed");
  }
  // Print-only content the DOM check could not see: the printed text is checked before the bytes leave.
  h.setSources(cleanPage("Report"));
  frameTree = { frame: { id: "F1", securityOrigin: "https://app.example.test" } };
  const body = "BT /F1 12 Tf 72 712 Td (Token Bearer " + JWT + ") Tj ET";
  pdf = Buffer.from("%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Length " + body.length + " >>\nstream\n" + body + "\nendstream\nendobj\n%%EOF");
  const withheld = await serveRequest(h.port, reqId(4), { op: "pdf", tabRef, pdf: {} }, 60_000, () => 0);
  assert.deepEqual(reason(withheld), ["refused", "redaction_refused"], "print-only secret");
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

test("waitFor download catches a fast download that begins during mousePressed before mouseReleased finishes", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.answer((method, params) => {
    if (method === "Input.dispatchMouseEvent" && params["type"] === "mousePressed") {
      // Download begins on mousePressed, slightly before mouseReleased runs.
      const startedAt = h.now();
      h.downloads.push({
        id: "mid-click",
        url: "https://app.example.test/files/report.csv",
        filename: "report.csv",
        mimeType: "text/csv",
        savePath: "/tmp/goat2-agent-downloads/report.csv",
        totalBytes: 42,
        receivedBytes: 42,
        state: "completed",
        startedAt,
        completedAt: startedAt,
        webContentsId: 91,
      });
      return {};
    }
    return undefined;
  });
  const lease = await h.port.cdp(tabRef);
  assert.ok(!("kind" in lease), "lease acquired");
  await lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 10, y: 10, button: "left", clickCount: 1 }, reqId(2));
  h.advanceClock(25);
  await lease.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: 10, y: 10, button: "left", clickCount: 1 }, reqId(3));
  lease.end();
  const got = await serveRequest(h.port, reqId(4), { op: "wait_for_download", tabRef, filename: ".csv", timeoutMs: 300 }, 60_000, () => 0);
  assert.equal(got.kind, "ok", JSON.stringify(got));
  const value = (got as { value: { met: boolean; download?: Record<string, unknown> } }).value;
  assert.equal(value.met, true, "download started during mousePressed must not be dropped by mouseReleased timestamp");
  assert.equal(value.download?.["filename"], "report.csv");
  assert.equal(value.download?.["bytes"], 42);
  assert.equal(value.download?.["path"], "/tmp/goat2-agent-downloads/report.csv");
});

test("waitFor download waits for progressing -> completed transition and works after evaluate-triggered download", async () => {
  const h = harness();
  const tabRef = await open(h);
  // Seed a stale pre-action download that must be ignored.
  h.downloads.push({
    id: "stale-before-eval",
    url: "https://app.example.test/old.csv",
    filename: "old.csv",
    mimeType: "text/csv",
    savePath: "/tmp/goat2-agent-downloads/old.csv",
    totalBytes: 5,
    receivedBytes: 5,
    state: "completed",
    startedAt: h.now() - 10_000,
    completedAt: h.now() - 10_000,
    webContentsId: 91,
  });
  // Trigger a progressing download that completes on the second poll while waitForDownload is awaiting.
  assert.equal((await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { colorScheme: "light" } }, 60_000, () => 0)).kind, "ok");
  const startedAt = h.now();
  const liveRecord: DesktopPreviewDownloadRecord = {
    id: "async-dl",
    url: "https://app.example.test/export/summary.csv",
    filename: "summary.csv",
    mimeType: "text/csv",
    savePath: "/tmp/goat2-agent-downloads/summary.csv",
    totalBytes: 128,
    receivedBytes: 0,
    state: "progressing",
    startedAt,
    completedAt: null,
    webContentsId: 91,
  };
  h.downloads.push(liveRecord);
  let polls = 0;
  h.setOnDownloadsPoll(() => {
    polls += 1;
    if (polls === 2) {
      h.downloads[h.downloads.length - 1] = {
        ...liveRecord,
        state: "completed",
        receivedBytes: 128,
        completedAt: h.now(),
      };
    }
  });
  const got = await serveRequest(h.port, reqId(3), { op: "wait_for_download", tabRef, filename: "summary.csv", timeoutMs: 1_500 }, 60_000, () => 0);
  h.setOnDownloadsPoll(undefined);
  assert.equal(got.kind, "ok", JSON.stringify(got));
  const value = (got as { value: { status: string; met: boolean; download?: Record<string, unknown> } }).value;
  assert.equal(value.status, "met");
  assert.equal(value.met, true);
  assert.equal(value.download?.["filename"], "summary.csv");
  assert.equal(value.download?.["path"], "/tmp/goat2-agent-downloads/summary.csv");
  assert.equal(value.download?.["bytes"], 128);
  assert.equal(value.download?.["state"], "completed");

  // evaluate() triggering a download stamps lastEffectStartedAt so waitForDownload matches it deterministically.
  h.advanceClock(10);
  const evalOut = await serveRequest(h.port, reqId(4), { op: "evaluate", tabRef, expression: "window.triggerDownload()" }, 60_000, () => 0);
  assert.equal(evalOut.kind, "ok", JSON.stringify(evalOut));
  const evalDl = await serveRequest(h.port, reqId(5), { op: "wait_for_download", tabRef, filename: "from-eval.csv", timeoutMs: 500 }, 60_000, () => 0);
  assert.equal(evalDl.kind, "ok", JSON.stringify(evalDl));
  const evalVal = (evalDl as { value: { met: boolean; download?: Record<string, unknown> } }).value;
  assert.equal(evalVal.met, true);
  assert.equal(evalVal.download?.["filename"], "from-eval.csv");
  assert.equal(evalVal.download?.["bytes"], 77);
  assert.equal(evalVal.download?.["path"], "/tmp/goat2-agent-downloads/from-eval.csv");

  // A read-only evaluate() between an action and waitForDownload must NOT advance lastEffectStartedAt and drop the pending download.
  h.advanceClock(10);
  assert.equal((await serveRequest(h.port, reqId(6), { op: "emulate", tabRef, emulation: { colorScheme: "dark" } }, 60_000, () => 0)).kind, "ok");
  const clickDlStart = h.now();
  h.downloads.push({
    id: "before-readonly-eval",
    url: "https://app.example.test/files/after-click.csv",
    filename: "after-click.csv",
    mimeType: "text/csv",
    savePath: "/tmp/goat2-agent-downloads/after-click.csv",
    totalBytes: 33,
    receivedBytes: 33,
    state: "completed",
    startedAt: clickDlStart,
    completedAt: clickDlStart,
    webContentsId: 91,
  });
  h.advanceClock(25);
  const roEval = await serveRequest(h.port, reqId(7), { op: "evaluate", tabRef, expression: "window.readOnlyCheck" }, 60_000, () => 0);
  assert.equal(roEval.kind, "ok", JSON.stringify(roEval));
  const preserved = await serveRequest(h.port, reqId(8), { op: "wait_for_download", tabRef, filename: "after-click.csv", timeoutMs: 500 }, 60_000, () => 0);
  assert.equal(preserved.kind, "ok", JSON.stringify(preserved));
  assert.equal((preserved as { value: { met: boolean; download?: Record<string, unknown> } }).value.met, true);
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
  assert.equal(partitionMatchesProfile(resolvePartitionScope("goat2-local", "other", true).partition, THREAD, { incognito: true }), false, "only the exact in-memory partition");
  assert.equal(partitionMatchesProfile(GOAT2_BROWSER_PARTITION, THREAD, { incognito: true }), false);
  assert.equal(partitionMatchesProfile(work, THREAD, { profileId: "work" }), true);
  assert.equal(partitionMatchesProfile(work, THREAD, { profileId: "other" }), false);
});

test("a held request released by a clear still passes the egress guard, and a spent last route clears the tab", async () => {
  const h = harness();
  const tabRef = await open(h);
  assert.equal((await serveRequest(h.port, reqId(2), { op: "route", tabRef, route: { pattern: "*/slow/*", action: { kind: "delay", ms: 10_000 } } }, 60_000, () => 0)).kind, "ok");
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "held-imds", request: { url: "http://169.254.169.254/slow/meta", headers: {} } });
  h.emit("Fetch.requestPaused", { requestId: "held-ok", request: { url: "https://app.example.test/slow/1", headers: {} } });
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(methods(h), []);
  const cleared = await serveRequest(h.port, reqId(3), { op: "unroute", tabRef }, 60_000, () => 0);
  assert.equal(cleared.kind, "ok", JSON.stringify(cleared));
  const answers = Object.fromEntries(h.sent.filter((s) => typeof s.params["requestId"] === "string").map((s) => [s.params["requestId"], s.method]));
  assert.deepEqual(answers, { "held-imds": "Fetch.failRequest", "held-ok": "Fetch.continueRequest" });
  assert.equal(h.sent.at(-1)?.method, "Fetch.disable", "disabled only after every held request was answered");

  // times: 1 on the only route: once it is spent the tab's interception ends by itself.
  assert.equal((await serveRequest(h.port, reqId(4), { op: "route", tabRef, route: { pattern: "*/once", action: { kind: "abort" }, times: 1 } }, 60_000, () => 0)).kind, "ok");
  h.sent.length = 0;
  h.emit("Fetch.requestPaused", { requestId: "once-1", request: { url: "https://app.example.test/once", headers: {} } });
  await waitUntil(() => methods(h).includes("Fetch.disable"), "the spent route's clear");
  assert.deepEqual(h.sent.map((s) => s.method), ["Fetch.failRequest", "Fetch.disable"]);
});

/** A download record of the harness's tab. */
const download = (h: ReturnType<typeof harness>, over: Partial<DesktopPreviewDownloadRecord>): DesktopPreviewDownloadRecord => ({
  id: "dl", url: "https://app.example.test/f", filename: "f.csv", mimeType: "text/csv", savePath: "/tmp/f.csv", totalBytes: 5, receivedBytes: 5,
  state: "completed", startedAt: h.now(), completedAt: h.now(), webContentsId: 91, ...over,
});
const waitDownload = (h: ReturnType<typeof harness>, tabRef: Ref, n: number, request: Record<string, unknown>) =>
  serveRequest(h.port, reqId(n), { op: "wait_for_download", tabRef, timeoutMs: 0, ...request }, 60_000, () => 0) as Promise<{ value?: { met?: boolean; download?: Record<string, unknown> } }>;

test("a download wait names blob: and data: sources and answers a refused download at once with its reason", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.downloads.push(download(h, { id: "b", url: "blob:", filename: "blob.csv" }), download(h, { id: "d", url: "data:", filename: "data.csv" }));
  assert.equal((await waitDownload(h, tabRef, 2, { urlIncludes: "blob:" })).value?.download?.["url"], "blob:");
  // The reply's masking shortens every data: URL to its scheme and an ellipsis.
  assert.match(String((await waitDownload(h, tabRef, 3, { urlIncludes: "data:" })).value?.download?.["url"]), /^data:/u);
  const refused = { state: "cancelled" as const, savePath: "", receivedBytes: 0, totalBytes: 0, refusedReason: "download_limit" };
  h.downloads.push(download(h, { id: "r", filename: "over.csv", ...refused }), download(h, { id: "p", filename: "running.csv", state: "progressing", completedAt: null }));
  assert.equal((await waitDownload(h, tabRef, 4, {})).value?.met, false, "a running download is still worth waiting for");
  assert.deepEqual((await waitDownload(h, tabRef, 5, { filename: "over" })).value?.download, {
    filename: "over.csv", path: "", bytes: 0, mimeType: "text/csv", state: "cancelled", url: "https://app.example.test/f", reason: "download_limit",
  });
});

test("emulate, route and unroute after an action do not hide the download that action started", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.downloads.push(download(h, { id: "in-flight" }));
  h.advanceClock(1_000);
  assert.equal((await serveRequest(h.port, reqId(2), { op: "emulate", tabRef, emulation: { colorScheme: "dark" } }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(h.port, reqId(3), { op: "route", tabRef, route: { pattern: "*/api", action: { kind: "abort" } } }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(h.port, reqId(4), { op: "unroute", tabRef }, 60_000, () => 0)).kind, "ok");
  assert.equal((await waitDownload(h, tabRef, 5, {})).value?.met, true);
});

test("a route over the tab's limit is refused, not unknown, and a repeat of the request answers the same", async () => {
  const h = harness();
  const tabRef = await open(h);
  const add = (n: number) => serveRequest(h.port, reqId(n), { op: "route", tabRef, route: { pattern: "*/r" + n, action: { kind: "abort" } } }, 60_000, () => 0);
  for (let n = 2; n < 2 + ROUTE_MAX_PER_TAB; n += 1) assert.equal((await add(n)).kind, "ok");
  assert.deepEqual(reason(await add(100)), ["refused", "params_not_allowed"]);
  assert.deepEqual(reason(await add(100)), ["refused", "params_not_allowed"]);
  assert.equal((await serveRequest(h.port, reqId(101), { op: "unroute", tabRef, pattern: "*/r2" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await add(102)).kind, "ok", "the refusal latched nothing");
});

test("DevTools that opens while a route is being added refuses it with its own reason", async () => {
  const h = harness();
  const tabRef = await open(h);
  h.openDevtoolsAfterReads(1);
  assert.deepEqual(reason(await serveRequest(h.port, reqId(2), { op: "route", tabRef, route: { pattern: "*", action: { kind: "abort" } } }, 60_000, () => 0)), ["refused", "devtools_open"]);
});

test("paused routes leave a different tab's fenced origin alone even after registration", async () => {
  for (const action of ACTIONS) {
    const h = harness();
    const { route, fill } = secretSteps(h);
    const page = await open(h);
    const routed = await open(h, "https://unrelated.example.test/", 2);
    assert.equal((await route(routed, action)).kind, "ok");
    assert.equal((await fill(page)).kind, "ok");
    h.sent.length = 0;
    h.emit("Fetch.requestPaused", { requestId: "protected", request: { url: "https://app.example.test/api/data" } });
    await waitUntil(() => h.sent.length > 0, "unmodified release");
    assert.deepEqual(h.sent, [{ method: "Fetch.continueRequest", params: { requestId: "protected" } }]);
  }
});

test("a route can answer a request awaited by an evaluation on its own origin", async () => {
  const h = harness({
    onEvaluate: async () => {
      h.emit("Fetch.requestPaused", { requestId: "fetch", request: { url: "https://app.example.test/api/data" } });
      await waitUntil(() => methods(h).includes("Fetch.fulfillRequest"), "the evaluation's request");
    },
  });
  const tabRef = await open(h);
  assert.equal((await secretSteps(h).route(tabRef, { kind: "fulfill", status: 200, body: "ok" })).kind, "ok");
  const result = await serveRequest(h.port, reqId(4), { op: "evaluate", tabRef, expression: "window.loadData()" }, 60_000, () => 0);
  assert.equal(result.kind, "ok", JSON.stringify(result));
});
