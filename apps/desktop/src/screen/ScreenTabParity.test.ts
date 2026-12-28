// Wave 2 Lane W2-C parity tests covering S2-01..S2-08 and S2-19 (fail-closed verification,
// origin checks, secret redaction, logs timestamps, multi-select, observe filters, wait_for/click/hover,
// select_tab mentionId/identity, read_page markdown/UTF-8 pagination/revision, screenshot region/JPEG/scale).
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { createAutomationDomHelpers, renderFetchedHtml } from "../preview/automation/AutomationDomHelpers.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { classifyBrowserActionOutcome } from "./ScreenTabVerify.ts";

const EPOCH = "abcdef0123456789abcdef0123456789";
const THREAD = "goat2-local:thread-w2c";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

function pngWithSize(width: number, height: number): Buffer {
  const buf = Buffer.alloc(33);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
}

/** Minimal valid JPEG byte buffer carrying an SOF0 marker with exact width x height. */
function jpegWithSize(width: number, height: number): Buffer {
  const buf = Buffer.alloc(20);
  buf[0] = 0xff;
  buf[1] = 0xd8; // SOI
  buf[2] = 0xff;
  buf[3] = 0xc0; // SOF0
  buf.writeUInt16BE(11, 4); // length
  buf[6] = 8; // precision
  buf.writeUInt16BE(height, 7);
  buf.writeUInt16BE(width, 9);
  buf[11] = 3; // components
  buf[18] = 0xff;
  buf[19] = 0xd9; // EOI
  return buf;
}

function makeFakeState(tabId: string, over: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 77,
    navStatus: { kind: "Success", url: "https://app.example.test/checkout", title: "Title Only Secret Phrase" },
    canGoBack: true,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "agent",
    capturing: false,
    updatedAt: "2026-12-02T00:00:00.000Z",
    ...over,
  };
}

function makeRichObserveSources(opts: {
  readonly url?: string;
  readonly title?: string;
  readonly secretValue?: string;
  readonly checked?: boolean;
  readonly bodyText?: string;
  readonly offscreenText?: string;
} = {}) {
  const url = opts.url ?? "https://app.example.test/checkout";
  const title = opts.title ?? "Title Only Secret Phrase";
  const bodyText = opts.bodyText ?? "Visible Checkout Body";
  const offscreenText = opts.offscreenText ?? "Hidden Below Fold";
  const frameId = "frame-main";
  const strings: string[] = [];
  const idx = (s: string) => {
    let i = strings.indexOf(s);
    if (i === -1) {
      i = strings.length;
      strings.push(s);
    }
    return i;
  };
  const secretIdx = opts.secretValue !== undefined ? idx(opts.secretValue) : -1;
  // Nodes:
  // 0: #document (bn 1)
  // 1: BODY (bn 2, parent 0)
  // 2: MAIN (bn 10, parent 1) -- scope root
  // 3: H1 (bn 11, parent 2) -- heading
  // 4: A (bn 12, parent 2) -- link inside MAIN
  // 5: INPUT[password] (bn 13, parent 2) -- sensitive field inside MAIN
  // 6: INPUT[checkbox] (bn 14, parent 2) -- interactive checkbox inside MAIN
  // 7: P (bn 15, parent 2) -- visible text inside MAIN
  // 8: DIV (bn 16, parent 1) -- offscreen outside MAIN
  // 9: LI (bn 17, parent 2) -- listitem
  // 10: CODE (bn 18, parent 2) -- code
  return {
    snapshot: {
      strings,
      documents: [
        {
          documentURL: idx(url),
          frameId: idx(frameId),
          nodes: {
            parentIndex: [-1, 0, 1, 2, 2, 2, 2, 2, 1, 2, 2],
            nodeType: [9, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            nodeName: [
              idx("#document"),
              idx("BODY"),
              idx("MAIN"),
              idx("H2"),
              idx("A"),
              idx("INPUT"),
              idx("INPUT"),
              idx("P"),
              idx("DIV"),
              idx("LI"),
              idx("CODE"),
            ],
            backendNodeId: [1, 2, 10, 11, 12, 13, 14, 15, 16, 17, 18],
            attributes: [
              [],
              [],
              [idx("id"), idx("scope-main")],
              [],
              [idx("href"), idx("https://app.example.test/docs")],
              [idx("type"), idx("password"), idx("name"), idx("otp_code")],
              [idx("type"), idx("checkbox")],
              [],
              [],
              [],
              [],
            ],
            ...(opts.checked ? { inputChecked: { index: [6] } } : {}),
            ...(secretIdx >= 0 ? { inputValue: { index: [5], value: [secretIdx] } } : {}),
          },
          layout: {
            nodeIndex: [2, 3, 4, 5, 6, 7, 8, 9, 10],
            bounds: [
              [0, 0, 800, 600],
              [10, 10, 400, 30],
              [10, 50, 120, 20],
              [10, 80, 200, 30],
              [10, 120, 24, 24],
              [10, 160, 400, 20],
              [10, 5000, 400, 20], // far offscreen
              [10, 200, 200, 20],
              [10, 230, 200, 20],
            ],
            styles: [
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
              [idx("visible"), idx("none"), idx("none")],
            ],
            text: [
              -1,
              idx("Welcome 한🌟"),
              idx("Docs Link"),
              -1,
              -1,
              idx(bodyText),
              idx(offscreenText),
              idx("Item One"),
              idx("npm test"),
            ],
          },
        },
      ],
    },
    ax: [
      { backendDOMNodeId: 10, role: { value: "main" }, name: { value: "" } },
      { backendDOMNodeId: 11, role: { value: "heading" }, name: { value: "Welcome 한🌟" }, properties: [{ name: "level", value: { value: 2 } }] },
      { backendDOMNodeId: 12, role: { value: "link" }, name: { value: "Docs Link" } },
      { backendDOMNodeId: 13, role: { value: "textbox" }, name: { value: "OTP" } },
      { backendDOMNodeId: 14, role: { value: "checkbox" }, name: { value: "Accept Terms" } },
      { backendDOMNodeId: 15, role: { value: "paragraph" }, name: { value: bodyText } },
      { backendDOMNodeId: 16, role: { value: "paragraph" }, name: { value: offscreenText } },
      { backendDOMNodeId: 17, role: { value: "listitem" }, name: { value: "Item One" } },
      { backendDOMNodeId: 18, role: { value: "code" }, name: { value: "npm test" } },
    ],
    frameTree: { frame: { id: frameId, url }, childFrames: [] },
    title,
    cookies: [{ name: "sid", value: "cookie-secret-alpha-9999" }],
  };
}

test("S2-01: fetch renders HTML to markdown/text, masks secrets, caps maxChars, rejects bad schemes, classifies errors", async () => {
  const md = renderFetchedHtml(
    "<html><head><style>.x{color:red}</style><script>alert(1)</script></head><body><h1>Hello</h1><p>Visit <a href='https://a.test'>Site</a></p><noscript>NoJS</noscript><li>First</li><code>x=1</code></body></html>",
    "markdown",
  );
  assert.ok(md.includes("# Hello"));
  assert.ok(md.includes("[Site](https://a.test)"));
  assert.ok(md.includes("- First"));
  assert.ok(md.includes("`x=1`"));
  assert.ok(!md.includes("alert(1)") && !md.includes("color:red") && !md.includes("NoJS"));

  const plain = renderFetchedHtml("<h1>Hello</h1><script>bad()</script><p>World</p>", "text");
  assert.ok(plain.includes("Hello") && plain.includes("World") && !plain.includes("# ") && !plain.includes("bad()"));

  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let fetchMode: "ok" | "cors" | "csp" | "dns" | "network" = "ok";
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "fetch-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const st = makeFakeState(rt, { navStatus: { kind: "Success", url, title: "Fetch" } });
          states.set(rt, st);
          for (const l of subs) l(rt, st);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => makeRichObserveSources({ secretValue: "page-pass-secret-777" }),
      cdp: async () => readyCdpStub(),
      fetchInTab: async (_id, url, opts) => {
        if (fetchMode !== "ok") return { kind: "fetch_error", detail: fetchMode };
        return {
          kind: "ok",
          url,
          status: 200,
          ok: true,
          contentType: "text/html",
          text:
            opts.format === "text"
              ? "Plain body cookie-secret-alpha-9999 and page-pass-secret-777 trailing"
              : "# Heading\nBody cookie-secret-alpha-9999 and page-pass-secret-777 trailing",
          truncated: false,
        };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(1), { op: "open", url: "https://app.example.test/checkout" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // Non-http(s) refused
  for (const badUrl of ["file:///etc/passwd", "javascript:alert(1)", "data:text/html,hi"]) {
    assert.deepEqual(
      await serveRequest(port, reqId(2), { op: "fetch", tabRef: ref, url: badUrl }, 60_000, () => 0),
      { kind: "refused", reason: "params_not_allowed" },
      badUrl,
    );
  }

  // Masked + maxChars cap
  const fetched = await serveRequest(
    port,
    reqId(3),
    { op: "fetch", tabRef: ref, url: "https://app.example.test/api/info", format: "markdown", maxChars: 35 },
    60_000,
    () => 0,
  );
  assert.equal(fetched.kind, "ok");
  const fv = fetched.value as { status: number; ok: boolean; format: string; text: string; truncated: boolean };
  assert.equal(fv.status, 200);
  assert.equal(fv.ok, true);
  assert.equal(fv.format, "markdown");
  assert.equal(fv.truncated, true);
  assert.ok(fv.text.length <= 35);
  assert.ok(!fv.text.includes("cookie-secret-alpha-9999"));
  assert.ok(!fv.text.includes("page-pass-secret-777"));

  // Failure classification (cors / csp / dns / network)
  for (const kind of ["cors", "csp", "dns", "network"] as const) {
    fetchMode = kind;
    const errRes = await serveRequest(
      port,
      reqId(4),
      { op: "fetch", tabRef: ref, url: "https://other.example.test/data" },
      60_000,
      () => 0,
    );
    assert.equal(errRes.kind, "ok");
    assert.equal((errRes.value as { ok: boolean; detail: string }).ok, false);
    assert.equal((errRes.value as { detail: string }).detail, kind);
  }
  ports.destroy();
});

test("S2-01: fill_secret, fill_login, fill_card enforce origin_mismatch, remember secrets for masking, and never leak values", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const filledSecrets: Array<{ node?: number; len: number }> = [];
  let echoedEval: unknown = {};
  let loaderId = "loader-1";
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "secret-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const st = makeFakeState(rt, { navStatus: { kind: "Success", url, title: "Login" } });
          states.set(rt, st);
          for (const l of subs) l(rt, st);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => makeRichObserveSources({}),
      cdp: async () => readyCdpStub(),
      mainFrameLoaderId: async () => loaderId,
      fillSecretField: async (_id, backendNodeId, value) => {
        filledSecrets.push({ ...(backendNodeId !== undefined ? { node: backendNodeId } : {}), len: value.length });
        return "ok";
      },
      fillLoginFields: async () => ({ delivery: "complete", filledFields: ["username", "password"] }),
      fillCardFields: async () => ({ delivery: "partial", filledFields: ["number", "cvc"] }),
      evaluateExpression: async () => ({ value: echoedEval }),
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(10), { op: "open", url: "https://app.example.test/checkout" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // Origin mismatch refuses and sends NOTHING
  const badOrigin = await serveRequest(
    port,
    reqId(11),
    { op: "fill_secret", tabRef: ref, origin: "https://evil.example.test", value: "otp-99887766" },
    60_000,
    () => 0,
  );
  assert.equal(badOrigin.kind, "refused");
  assert.equal("reason" in badOrigin && badOrigin.reason, "origin_mismatch");
  assert.equal(badOrigin.submission_diagnostics?.terminal_rejection, "request_origin");
  assert.equal(filledSecrets.length, 0);

  // Valid focused-element fill_secret (no target -> backendNodeId undefined, kind: "one_time_code")
  const okSecret = await serveRequest(
    port,
    reqId(12),
    { op: "fill_secret", tabRef: ref, origin: "https://app.example.test", kind: "one_time_code", value: "otp-99887766" },
    60_000,
    () => 0,
  );
  assert.equal(okSecret.kind, "ok");
  assert.equal(filledSecrets.length, 1);
  assert.equal(filledSecrets[0]?.node, undefined);
  assert.ok(!JSON.stringify(okSecret).includes("otp-99887766"), "secret value must never appear in reply");

  // Replaying same requestId with same secret replays receipt without second fill; different secret -> request_id_reused
  const replay = await serveRequest(
    port,
    reqId(12),
    { op: "fill_secret", tabRef: ref, origin: "https://app.example.test", kind: "one_time_code", value: "otp-99887766" },
    60_000,
    () => 0,
  );
  assert.equal(replay.kind, "ok");
  assert.equal(filledSecrets.length, 1);
  const reused = await serveRequest(
    port,
    reqId(12),
    { op: "fill_secret", tabRef: ref, origin: "https://app.example.test", value: "different-secret-111" },
    60_000,
    () => 0,
  );
  assert.equal(reused.kind, "refused");
  assert.equal("reason" in reused && reused.reason, "request_id_reused");
  assert.equal(reused.submission_diagnostics?.schema_version, 1);

  // fill_login & fill_card
  const loginRes = await serveRequest(
    port,
    reqId(13),
    { op: "fill_login", tabRef: ref, origin: "https://app.example.test", username: "alice@example.test", password: "login-pw-secret-5555" },
    60_000,
    () => 0,
  );
  assert.equal(loginRes.kind, "ok");
  assert.deepEqual(loginRes.value, { filled: true, delivery: "complete", filledFields: ["username", "password"] });
  assert.ok(!JSON.stringify(loginRes).includes("login-pw-secret-5555"));

  const cardRes = await serveRequest(
    port,
    reqId(14),
    { op: "fill_card", tabRef: ref, origin: "https://app.example.test", number: "4242424242424242", expiryMonth: "12", expiryYear: "2030", cvc: "987", name: "Alice" },
    60_000,
    () => 0,
  );
  assert.equal(cardRes.kind, "ok");
  assert.deepEqual(cardRes.value, { filled: true, delivery: "partial", filledFields: ["number", "cvc"] });
  assert.ok(!JSON.stringify(cardRes).includes("4242424242424242"));

  // R1-P1-1: evaluate is fenced immediately after filling secrets until navigation!
  echoedEval = { otp: "otp-99887766", pw: "login-pw-secret-5555", card: "4242424242424242" };
  const fencedEval = await serveRequest(port, reqId(15), { op: "evaluate", tabRef: ref, expression: "echo()" }, 60_000, () => 0);
  assert.deepEqual(fencedEval, { kind: "refused", reason: "redaction_refused" });

  // After a committed cross-document navigation (loaderId changes) lifts the fence, echoing any previously filled secret in evaluate() is still masked by DeliverySession!
  loaderId = "loader-2";
  const nextState = makeFakeState(ref.tabId, { navStatus: { kind: "Loading", url: "https://app.example.test/done", title: "Done" } });
  states.set(ref.tabId, nextState);
  for (const l of subs) l(ref.tabId, nextState);
  const loadedState = makeFakeState(ref.tabId, { navStatus: { kind: "Success", url: "https://app.example.test/done", title: "Done" } });
  states.set(ref.tabId, loadedState);
  for (const l of subs) l(ref.tabId, loadedState);

  const evalAfter = await serveRequest(port, reqId(16), { op: "evaluate", tabRef: ref, expression: "echo()" }, 60_000, () => 0);
  assert.equal(evalAfter.kind, "ok");
  const evalStr = JSON.stringify(evalAfter.value);
  assert.ok(!evalStr.includes("otp-99887766"));
  assert.ok(!evalStr.includes("login-pw-secret-5555"));
  assert.ok(!evalStr.includes("4242424242424242"));
  ports.destroy();
});

test("S2-02: logs supports seq, Unix ms (>=1e12), ISO 8601 string, sinceTimestampMs, and rejects invalid strings", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const cdpListeners = new Set<(method: string, params: unknown) => void>();
  let clockMs = Date.parse("2026-12-01T12:00:00.000Z");
  const ports = createAutomationPorts({
    epoch: EPOCH,
    now: () => clockMs,
    newTabId: () => "logs-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const st = makeFakeState(rt, { navStatus: { kind: "Success", url, title: "Logs" } });
          states.set(rt, st);
          for (const l of subs) l(rt, st);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => makeRichObserveSources({}),
      cdp: async () => ({
        devtoolsOpen: () => false,
        send: async (method) => (method === "DOM.getDocument" ? { root: { nodeId: 1 } } : {}),
        onEvent: (l) => (cdpListeners.add(l), () => cdpListeners.delete(l)),
        onDetach: () => () => undefined,
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(20), { op: "open", url: "https://app.example.test/" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  // Prime log collector
  await serveRequest(port, reqId(21), { op: "logs", tabRef: ref, since: 0 }, 60_000, () => 0);
  const emitConsole = (text: string) => {
    for (const l of cdpListeners) l("Runtime.consoleAPICalled", { type: "log", args: [{ type: "string", value: text }] });
  };
  const t1 = clockMs;
  emitConsole("first-entry");
  clockMs += 5_000;
  const t2 = clockMs;
  emitConsole("second-entry");
  clockMs += 5_000;
  emitConsole("third-entry");

  // Exclusive seq filtering
  const bySeq = await serveRequest(port, reqId(22), { op: "logs", tabRef: ref, since: 1 }, 60_000, () => 0);
  assert.equal(bySeq.kind, "ok");
  assert.deepEqual((bySeq.value as { entries: Array<{ text: string }> }).entries.map((e) => e.text), ["second-entry", "third-entry"]);

  // Inclusive Unix ms filtering (>= 1e12)
  const byMs = await serveRequest(port, reqId(23), { op: "logs", tabRef: ref, since: t2 }, 60_000, () => 0);
  assert.equal(byMs.kind, "ok");
  assert.deepEqual((byMs.value as { entries: Array<{ text: string }> }).entries.map((e) => e.text), ["second-entry", "third-entry"]);

  // Inclusive ISO 8601 string filtering
  const byIso = await serveRequest(port, reqId(24), { op: "logs", tabRef: ref, since: new Date(t2).toISOString() }, 60_000, () => 0);
  assert.equal(byIso.kind, "ok");
  assert.deepEqual((byIso.value as { entries: Array<{ text: string }> }).entries.map((e) => e.text), ["second-entry", "third-entry"]);

  // Explicit sinceTimestampMs field
  const byTsField = await serveRequest(port, reqId(25), { op: "logs", tabRef: ref, sinceTimestampMs: t1 + 10_000 }, 60_000, () => 0);
  assert.equal(byTsField.kind, "ok");
  assert.deepEqual((byTsField.value as { entries: Array<{ text: string }> }).entries.map((e) => e.text), ["third-entry"]);

  // Invalid ISO string rejected
  for (const bad of ["not-a-date", "123", "", -1]) {
    assert.deepEqual(
      await serveRequest(port, reqId(26), { op: "logs", tabRef: ref, since: bad }, 60_000, () => 0),
      { kind: "refused", reason: "params_not_allowed" },
      String(bad),
    );
  }
  ports.destroy();
});

test("S2-03: selectOption DOM helper handles multi-select values, refuses >1 on single select, and fails atomically on missing option", async () => {
  const capturedCalls: Array<{ fn: string; args: unknown[] }> = [];
  let fakeReturn: string = "ok";
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params = {}) => {
      if (method === "DOM.describeNode") return { node: { nodeName: "SELECT" } };
      if (method === "DOM.resolveNode") return { object: { objectId: "obj-1" } };
      if (method === "Runtime.callFunctionOn") {
        capturedCalls.push({
          fn: String(params["functionDeclaration"]),
          args: (params["arguments"] as Array<{ value: unknown }>).map((a) => a.value),
        });
        // Execute the real functionDeclaration against a simulated <select> DOM object!
        const fn = new Function(`return (${String(params["functionDeclaration"])})`)() as (
          this: unknown,
          ...a: unknown[]
        ) => string;
        const fakeOpts = [
          { value: "us", label: "United States", textContent: "United States", selected: true },
          { value: "ca", label: "Canada", textContent: "Canada", selected: false },
          { value: "jp", label: "Japan", textContent: "Japan", selected: false },
        ];
        const events: string[] = [];
        const fakeSelect = {
          tagName: "SELECT",
          multiple: fakeReturn === "multi",
          options: fakeOpts,
          value: "us",
          dispatchEvent: (ev: { type: string }) => events.push(ev.type),
        };
        const out = fn.apply(fakeSelect, (params["arguments"] as Array<{ value: unknown }>).map((a) => a.value));
        (capturedCalls.at(-1) as Record<string, unknown>)["selected"] = fakeOpts.filter((o) => o.selected).map((o) => o.value);
        (capturedCalls.at(-1) as Record<string, unknown>)["events"] = events;
        return { result: { value: out } };
      }
      return {};
    },
  }));

  // Multi-select with 2 values (by value + by label)
  fakeReturn = "multi";
  assert.equal(await helpers.selectOption("t1", 5, { values: ["ca", "Japan"] }), "ok");
  assert.deepEqual((capturedCalls.at(-1) as Record<string, unknown>)["selected"], ["ca", "jp"]);
  assert.deepEqual((capturedCalls.at(-1) as Record<string, unknown>)["events"], ["input", "change"]);

  // Missing option in values -> params_not_allowed, zero mutation!
  assert.equal(await helpers.selectOption("t1", 5, { values: ["ca", "nonexistent"] }), "params_not_allowed");
  assert.deepEqual((capturedCalls.at(-1) as Record<string, unknown>)["selected"], ["us"]);
  assert.deepEqual((capturedCalls.at(-1) as Record<string, unknown>)["events"], []);

  // Single-select with > 1 values -> params_not_allowed
  fakeReturn = "single";
  assert.equal(await helpers.selectOption("t1", 5, { values: ["us", "ca"] }), "params_not_allowed");
});

test("S2-04, S2-05, S2-06, S2-07, S2-08: observe filters, wait_for/click/hover, select_tab mentionId/identity, read_page pagination/revision, screenshot region/JPEG/scale", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let checkboxChecked = true;
  let delayedAppear = 0;
  let mouseClicks = 0;
  let lastCaptureOpts: unknown;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "parity-tab-1",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const st = makeFakeState(rt, { navStatus: { kind: "Success", url, title: "Title Only Secret Phrase" } });
          states.set(rt, st);
          for (const l of subs) l(rt, st);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => makeRichObserveSources({ checked: checkboxChecked }),
      querySelector: async (_id, sel) => {
        if (sel === "#scope-main") return { backendNodeId: 10 };
        if (sel === "#missing") return { backendNodeId: null };
        if (sel === "#delayed") {
          delayedAppear += 1;
          return { backendNodeId: delayedAppear >= 2 ? 12 : null };
        }
        return { backendNodeId: 14 };
      },
      matchElementValue: async (_id, nodeId, expected) => ({ matches: nodeId === 14 && expected === "on" }),
      captureRedactedPng: async (_id, opts) => {
        lastCaptureOpts = opts;
        if (opts?.format === "jpeg") {
          return { png: jpegWithSize(200, 100), width: 200, height: 100, cssWidth: 100, cssHeight: 50, mimeType: "image/jpeg" };
        }
        return { png: pngWithSize(800, 400), width: 800, height: 400, cssWidth: 400, cssHeight: 200, mimeType: "image/png" };
      },
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "DOM.getContentQuads") return { quads: [[10, 10, 50, 10, 50, 50, 10, 50]] };
          if (method === "Input.dispatchMouseEvent") mouseClicks += 1;
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(30), { op: "open", url: "https://app.example.test/checkout" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // S2-04: observe scope, interactiveOnly (preserves sensitive markers!), fullPage: false
  const scoped = await serveRequest(port, reqId(31), { op: "observe", tabRef: ref, scope: "#scope-main" }, 60_000, () => 0);
  assert.equal(scoped.kind, "ok");
  const scopedIds = (scoped.value as { elements: Array<{ backendNodeId: number }> }).elements.map((e) => e.backendNodeId);
  assert.ok(scopedIds.includes(10) && scopedIds.includes(12) && !scopedIds.includes(16));

  const missingScope = await serveRequest(port, reqId(32), { op: "observe", tabRef: ref, scope: "#missing" }, 60_000, () => 0);
  assert.equal(missingScope.kind, "ok");
  assert.deepEqual((missingScope.value as { elements: unknown[] }).elements, []);

  const interactive = await serveRequest(port, reqId(33), { op: "observe", tabRef: ref, interactiveOnly: true }, 60_000, () => 0);
  assert.equal(interactive.kind, "ok");
  const interEls = (interactive.value as { elements: Array<{ backendNodeId: number; omitted?: string }> }).elements;
  assert.ok(interEls.some((e) => e.backendNodeId === 12), "link kept");
  assert.ok(interEls.some((e) => e.backendNodeId === 13 && e.omitted === "sensitive"), "sensitive marker preserved");
  assert.ok(!interEls.some((e) => e.backendNodeId === 15), "plain paragraph excluded");

  // S2-05: condition.text must NOT match obs.title!
  const titleMatch = await serveRequest(
    port,
    reqId(34),
    { op: "verify_state", tabRef: ref, condition: { text: "Title Only Secret Phrase" } },
    60_000,
    () => 0,
  );
  assert.equal(titleMatch.kind, "ok");
  assert.equal((titleMatch.value as { met: boolean }).met, false);

  // S2-05: a loaded page meets "load" and "domContentLoaded"; "networkIdle" also needs half a second without requests.
  for (const [loadState, met] of [["load", true], ["domContentLoaded", true], ["networkIdle", false]] as const) {
    const ls = await serveRequest(port, reqId(35), { op: "verify_state", tabRef: ref, condition: { loadState } }, 60_000, () => 0);
    assert.equal((ls as { value: { met: boolean } }).value.met, met, loadState);
  }
  // Without a network record the condition is refused: a loaded page never stands in for an idle one.
  const { networkIdleState: _noRecord, ...unrecorded } = port;
  assert.deepEqual(
    await serveRequest(unrecorded as typeof port, reqId(35), { op: "verify_state", tabRef: ref, condition: { loadState: "networkIdle" } }, 60_000, () => 0),
    { kind: "refused", reason: "unavailable" },
  );

  // S2-05: condition.value matches via matchElementValue, never matches sensitive element
  const valOk = await serveRequest(
    port,
    reqId(36),
    { op: "verify_state", tabRef: ref, condition: { target: { kind: "ref", elementRef: { backendNodeId: 14 } }, value: "on" } },
    60_000,
    () => 0,
  );
  assert.equal((valOk as { value: { met: boolean } }).value.met, true);
  const valSens = await serveRequest(
    port,
    reqId(37),
    { op: "verify_state", tabRef: ref, condition: { target: { kind: "ref", elementRef: { backendNodeId: 13 } }, value: "anything" } },
    60_000,
    () => 0,
  );
  assert.equal((valSens as { value: { met: boolean } }).value.met, false);

  // S2-05: click({ checked: true }) when already checked does NOT click!
  mouseClicks = 0;
  const alreadyChecked = await serveRequest(
    port,
    reqId(38),
    { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 14 } }, checked: true },
    60_000,
    () => 0,
  );
  assert.equal(alreadyChecked.kind, "ok");
  assert.equal(mouseClicks, 0);
  assert.deepEqual(alreadyChecked.value, {
    pressed: false,
    checked: true,
    _verification: { verdict: "confirmed", evidence: ["observed:already_in_state"] },
  });

  // S2-05: click({ timeoutMs }) waits for delayed element
  const delayedClick = await serveRequest(
    port,
    reqId(39),
    { op: "click", tabRef: ref, target: { kind: "selector", selector: "#delayed" }, timeoutMs: 500 },
    Date.now() + 60_000,
    () => Date.now(),
  );
  assert.equal(delayedClick.kind, "ok");
  assert.ok(mouseClicks > 0);

  // S2-06: select_tab by mentionId (`tab:<id>`) and identity
  const byMention = await serveRequest(port, reqId(40), { op: "select_tab", mentionId: "tab:parity-tab-1" }, 60_000, () => 0);
  assert.equal(byMention.kind, "ok");
  assert.deepEqual(byMention.tabRef, ref);
  const byIdentity = await serveRequest(port, reqId(41), { op: "select_tab", identity: ref.tabId }, 60_000, () => 0);
  assert.equal(byIdentity.kind, "ok");
  assert.deepEqual(byIdentity.tabRef, ref);

  // S2-07: read_page markdown vs text, UTF-8 multi-byte pagination, revision match + stale_generation
  const readMd = await serveRequest(
    port,
    reqId(42),
    { op: "read_page", tabRef: ref, format: "markdown", scope: "#scope-main", maxBytes: 15 },
    60_000,
    () => 0,
  );
  assert.equal(readMd.kind, "ok");
  const r1 = readMd.value as { text: string; format: string; offset: number; nextOffset?: number; totalBytes: number; revision: string; truncated: boolean };
  assert.equal(r1.format, "markdown");
  assert.equal(r1.offset, 0);
  assert.ok(r1.text.startsWith("## Welcome"));
  assert.ok(typeof r1.nextOffset === "number" && r1.nextOffset > 0);
  assert.equal(r1.truncated, true);
  assert.ok(!r1.text.includes("\uFFFD"), "no broken UTF-8 replacement character");

  // Second page with matching revision succeeds
  const readPage2 = await serveRequest(
    port,
    reqId(43),
    { op: "read_page", tabRef: ref, format: "markdown", scope: "#scope-main", offset: r1.nextOffset, revision: r1.revision },
    60_000,
    () => 0,
  );
  assert.equal(readPage2.kind, "ok");
  const r2 = readPage2.value as { text: string; nextOffset?: number };
  assert.equal(r2.nextOffset, undefined);
  assert.ok(r2.text.includes("[Docs Link](https://app.example.test/docs)"));
  assert.ok(r2.text.includes("- Item One"));
  assert.ok(r2.text.includes("`npm test`"));

  // Mismatched revision returns stale_generation
  const staleRead = await serveRequest(
    port,
    reqId(44),
    { op: "read_page", tabRef: ref, format: "markdown", scope: "#scope-main", revision: "r-999-deadbeef0000" },
    60_000,
    () => 0,
  );
  assert.deepEqual(staleRead, { kind: "refused", reason: "stale_generation" });

  // S2-08: screenshot with region + jpeg + quality returns scale & pixel/css dimensions
  const jpegShot = await serveRequest(
    port,
    reqId(45),
    { op: "screenshot", tabRef: ref, region: { x: 10, y: 20, width: 100, height: 50 }, format: "jpeg", quality: 75 },
    60_000,
    () => 0,
  );
  assert.equal(jpegShot.kind, "ok");
  assert.deepEqual(lastCaptureOpts, { region: { x: 10, y: 20, width: 100, height: 50 }, format: "jpeg", quality: 75 });
  const sv = jpegShot.value as {
    mimeType: string;
    width: number;
    height: number;
    pixelWidth: number;
    pixelHeight: number;
    cssWidth: number;
    cssHeight: number;
    scale: number;
  };
  assert.equal(sv.mimeType, "image/jpeg");
  assert.equal(sv.pixelWidth, 200);
  assert.equal(sv.pixelHeight, 100);
  assert.equal(sv.cssWidth, 100);
  assert.equal(sv.cssHeight, 50);
  assert.equal(sv.scale, 2);

  // Invalid region rejected
  assert.deepEqual(
    await serveRequest(port, reqId(46), { op: "screenshot", tabRef: ref, region: { x: 0, y: 0, width: 0, height: 50 } }, 60_000, () => 0),
    { kind: "refused", reason: "params_not_allowed" },
  );

  ports.destroy();
});

test("S2-19: classifyBrowserActionOutcome is strictly fail-closed and wired into navigate, history, scroll, and post-read errors", async () => {
  // Pure classifier: null or identical -> unverifiable (never fabricates confirmed!)
  assert.deepEqual(classifyBrowserActionOutcome("click", null, null), { verdict: "unverifiable", evidence: [] });
  assert.deepEqual(
    classifyBrowserActionOutcome("click", { url: "https://a.test", surfaceGeneration: 1 }, { url: "https://a.test", surfaceGeneration: 1 }),
    { verdict: "unverifiable", evidence: [] },
  );
  assert.deepEqual(
    classifyBrowserActionOutcome("navigate", { url: "https://a.test", surfaceGeneration: 1 }, { url: "https://b.test", surfaceGeneration: 2 }),
    { verdict: "confirmed", evidence: ["observed:url_changed", "observed:navigation"] },
  );
  assert.deepEqual(
    classifyBrowserActionOutcome("scroll", { scrollX: 0, scrollY: 0 }, { scrollX: 0, scrollY: 250 }),
    { verdict: "confirmed", evidence: ["observed:scroll_changed"] },
  );
  assert.deepEqual(
    classifyBrowserActionOutcome(
      "select",
      { target: { backendNodeId: 5, selected: ["us"] } },
      { target: { backendNodeId: 5, selected: ["ca"] } },
    ),
    { verdict: "confirmed", evidence: ["observed:value_changed"] },
  );

  // Integration: scroll changes pageY -> _verification confirmed; navigate changes url -> confirmed; throwing post-read never fails action!
  const ref: AgentTabRef = { threadId: THREAD, tabId: "tab-v", generation: 1 };
  let url = "https://v.test/a";
  let pageY = 0;
  let throwOnSecondStatus = false;
  let statusCalls = 0;
  const mockPort = {
    version: 1,
    threadId: THREAD,
    epoch: EPOCH,
    async tabStatus() {
      statusCalls += 1;
      if (throwOnSecondStatus && statusCalls >= 2) throw new Error("post-read failed");
      return {
        tabId: ref.tabId,
        url,
        title: "V",
        loading: false,
        canGoBack: true,
        canGoForward: false,
        controller: "agent",
        navPhase: "loaded",
        surfaceGeneration: 1,
        kept: false,
      };
    },
    async navigate(requestId: string, _ref: AgentTabRef, nextUrl: string) {
      url = nextUrl;
      return { kind: "dispatched", requestId, ref, at: 1 };
    },
    async cdp() {
      return {
        leaseId: "l1",
        ref,
        async send(method: string, params?: Record<string, unknown>, requestId?: string) {
          if (method === "Page.getLayoutMetrics") {
            return { result: { cssLayoutViewport: { pageX: 0, pageY, clientWidth: 400, clientHeight: 400 } } };
          }
          if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mouseWheel") {
            pageY += Number(params["deltaY"] ?? 0);
          }
          return { result: {}, ...(requestId ? { receipt: { kind: "dispatched", requestId, ref, at: 1 } } : {}) };
        },
        end: () => undefined,
      };
    },
  } as unknown as AutomationPort;

  const navRes = await serveRequest(mockPort, reqId(50), { op: "navigate", tabRef: ref, url: "https://v.test/b" }, 60_000, () => 0);
  assert.equal(navRes.kind, "ok");
  assert.deepEqual((navRes.value as { _verification: unknown })._verification, {
    verdict: "confirmed",
    evidence: ["observed:url_changed"],
  });

  const scrollRes = await serveRequest(mockPort, reqId(51), { op: "scroll", tabRef: ref, deltaY: 180 }, 60_000, () => 0);
  assert.equal(scrollRes.kind, "ok");
  assert.deepEqual((scrollRes.value as { _verification: unknown })._verification, {
    verdict: "confirmed",
    evidence: ["observed:scroll_changed"],
  });

  // No-op scroll (deltaY: 0) -> unverifiable -> _verification NOT attached
  const noopScroll = await serveRequest(mockPort, reqId(52), { op: "scroll", tabRef: ref, deltaY: 0 }, 60_000, () => 0);
  assert.equal(noopScroll.kind, "ok");
  assert.equal(noopScroll.value, undefined);

  // Throwing post-read NEVER fails a dispatched action
  statusCalls = 0;
  throwOnSecondStatus = true;
  const navWithPostError = await serveRequest(mockPort, reqId(53), { op: "navigate", tabRef: ref, url: "https://v.test/c" }, 60_000, () => 0);
  assert.equal(navWithPostError.kind, "ok");
  assert.equal(navWithPostError.receipt?.requestId, reqId(53));
});
