// Opus 5.5 R1 regression tests:
// - R1-P1-1: post-fill secret fence blocking evaluate & screenshots until navigation, strict field-kind checks
// - R1-P2-1: frame-bound origin verification inside fillSecretField / fillLoginFields / fillCardFields
// - R1-P2-3: non-admitting S2-19 verification via actionProbe (zero port.observe() calls)
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { classifyBrowserActionOutcome } from "./ScreenTabVerify.ts";

const EPOCH = "fedcba9876543210fedcba9876543210";
const THREAD = "goat2-local:thread-r1";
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

function makeState(tabId: string, url: string, kind: "Loading" | "Success" = "Success"): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 88,
    navStatus: { kind, url, title: "Auth" },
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
  };
}

function makeMinimalObserveSources(url: string) {
  const strings = ["", "#document", "BODY", url, "frame-1"];
  return {
    snapshot: {
      strings,
      documents: [
        {
          documentURL: 3,
          frameId: 4,
          nodes: { parentIndex: [-1, 0], nodeType: [9, 1], nodeName: [1, 2], backendNodeId: [1, 2], attributes: [[], []] },
          layout: { nodeIndex: [], bounds: [], styles: [], text: [] },
        },
      ],
    },
    ax: [],
    frameTree: { frame: { id: "frame-1", url }, childFrames: [] },
    title: "Auth",
    cookies: [],
  };
}

/** Runs real AutomationDomHelpers JS functionDeclaration against a simulated DOM element + frame origin. */
function makeSimulatedDomHelpers(getTarget: () => Record<string, unknown>) {
  return createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params = {}) => {
      if (method === "DOM.resolveNode") return { object: { objectId: "obj-el" } };
      if (method === "Runtime.evaluate") return { result: { objectId: "obj-active" } };
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 5 };
      if (method === "DOM.describeNode") return { node: { backendNodeId: 10 } };
      if (method === "Runtime.callFunctionOn") {
        const fn = new Function("window", "document", "Event", `return (${String(params["functionDeclaration"])});`)(
          {
            location: { origin: "https://top.example.test" },
            HTMLInputElement: { prototype: {} },
          },
          { querySelectorAll: () => [] },
          class FakeEvent {
            readonly type: string;
            constructor(type: string) {
              this.type = type;
            }
          },
        ) as (this: unknown, ...args: unknown[]) => unknown;
        const args = ((params["arguments"] as Array<{ value: unknown }>) ?? []).map((a) => a.value);
        return { result: { value: fn.apply(getTarget(), args) } };
      }
      return {};
    },
  }));
}

function makeFakeElement(opts: {
  tagName: string;
  type?: string;
  origin?: string;
  disabled?: boolean;
  readOnly?: boolean;
  isContentEditable?: boolean;
  attrs?: Record<string, string>;
  name?: string;
  id?: string;
  placeholder?: string;
  maxLength?: number;
  inputsInForm?: Array<Record<string, unknown>>;
}) {
  const attrs = opts.attrs ?? {};
  const events: string[] = [];
  const el: Record<string, unknown> = {
    nodeType: 1,
    isConnected: true,
    tagName: opts.tagName,
    type: opts.type ?? "text",
    disabled: opts.disabled ?? false,
    readOnly: opts.readOnly ?? false,
    isContentEditable: opts.isContentEditable ?? false,
    name: opts.name ?? "",
    id: opts.id ?? "",
    placeholder: opts.placeholder ?? "",
    maxLength: opts.maxLength ?? -1,
    value: "",
    textContent: "",
    events,
    ownerDocument: {
      defaultView: { origin: opts.origin ?? "https://app.example.test", location: { origin: opts.origin ?? "https://app.example.test" } },
      querySelectorAll: () => opts.inputsInForm ?? [],
    },
    getAttribute: (k: string) => attrs[k.toLowerCase()] ?? null,
    closest: () => (opts.inputsInForm ? { querySelectorAll: () => opts.inputsInForm } : null),
    focus: () => undefined,
    dispatchEvent: (ev: { type: string }) => events.push(ev.type),
  };
  return el;
}

test("R1-P1-1 & R2-P1-1: fillSecret fences evaluate/screenshot across fragment/204/aborted/goBack/missing loaderId, lifts ONLY on committed cross-doc loaderId or guest_replaced", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const loaderIds = new Map<string, string | null>();
  let evalCalls = 0;
  let fetchCalls = 0;
  let captureCalls = 0;
  let lastCaptureOpts: { readonly filledSecrets?: ReadonlyArray<string> } | undefined;
  let nextTab = 0;

  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `sec-${++nextTab}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        loaderIds.set(rt, `L-${tabId}-1`);
        queueMicrotask(() => setState(rt, makeState(rt, url, "Success")));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async (id) => loaderIds.get(id) ?? null,
      observeSources: async (id) => {
        const nav = states.get(id)?.navStatus;
        return makeMinimalObserveSources(nav && nav.kind === "Success" ? nav.url : "https://app.example.test/login");
      },
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => "ok",
      evaluateExpression: async () => {
        evalCalls += 1;
        return { value: "eval-ok" };
      },
      fetchInTab: async (_id, url) => {
        fetchCalls += 1;
        return { kind: "ok", url, status: 200, ok: true, contentType: "text/plain", text: "fetched-ok", truncated: false };
      },
      captureRedactedPng: async (_id, opts) => {
        captureCalls += 1;
        lastCaptureOpts = opts;
        return { png: pngWithSize(320, 240), width: 320, height: 240, mimeType: "image/png" };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open1 = await serveRequest(port, reqId(1), { op: "open", url: "https://app.example.test/login" }, 60_000, () => 0);
  assert.equal(open1.kind, "ok");
  const ref1 = open1.tabRef!;

  // Open a second tab on the same origin in the same thread to verify (threadKey, origin) fence coverage.
  const open2 = await serveRequest(port, reqId(2), { op: "open", url: "https://app.example.test/other" }, 60_000, () => 0);
  assert.equal(open2.kind, "ok");
  const ref2 = open2.tabRef!;

  // Fill secret into password field
  const filled = await serveRequest(
    port,
    reqId(3),
    { op: "fill_secret", tabRef: ref1, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" },
    60_000,
    () => 0,
  );
  assert.equal(filled.kind, "ok");

  // Repro 1: evaluate split-character exfiltration is REFUSED with redaction_refused, zero JS executed!
  const evalExfil = await serveRequest(
    port,
    reqId(4),
    { op: "evaluate", tabRef: ref1, expression: "[...document.querySelector('#p').value].join(' ')" },
    60_000,
    () => 0,
  );
  assert.deepEqual(evalExfil, { kind: "refused", reason: "redaction_refused" });
  assert.equal(evalCalls, 0);

  // Repro 2b: screenshot (capturePng), capture(), and in-page fetch are REFUSED with redaction_refused!
  assert.deepEqual(
    await serveRequest(port, reqId(5), { op: "screenshot", tabRef: ref1 }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(55), { op: "fetch", tabRef: ref1, url: "https://app.example.test/api" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(56), { op: "fetch", tabRef: ref2, url: "https://app.example.test/api" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  const captureBlocked = await port.capture(reqId(6), ref1);
  assert.equal(captureBlocked.receipt.kind, "refused");
  assert.equal(captureBlocked.receipt.reason, "redaction_refused");
  assert.equal(captureCalls, 0);
  assert.equal(fetchCalls, 0);

  // Sibling tab on the same (threadKey, origin) is also fenced while ref1 holds its document!
  assert.deepEqual(
    await serveRequest(port, reqId(7), { op: "evaluate", tabRef: ref2, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // R2-P1-1 Bypass 1: Fragment navigation goto(url + "#x") emits Loading + Success with SAME loaderId -> fence HOLDS!
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login#x", "Loading"));
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login#x", "Success"));
  assert.deepEqual(
    await serveRequest(port, reqId(101), { op: "evaluate", tabRef: ref1, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // R2-P1-1 Bypass 2: 204 / aborted nav / expired deadline restoring old state (SAME loaderId) -> fence HOLDS!
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/204", "Loading"));
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login#x", "Success"));
  assert.deepEqual(
    await serveRequest(port, reqId(102), { op: "screenshot", tabRef: ref1 }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } },
  );

  // R2-P1-1 Bypass 3: goBack to same-document #hash entry (SAME loaderId) -> fence HOLDS!
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login", "Loading"));
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login", "Success"));
  assert.deepEqual(
    await serveRequest(port, reqId(103), { op: "evaluate", tabRef: ref1, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // R2-P1-1 Bypass 4: unreadable/null loaderId fails CLOSED -> fence HOLDS!
  loaderIds.set(ref1.tabId, null);
  assert.deepEqual(
    await serveRequest(port, reqId(104), { op: "evaluate", tabRef: ref1, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.equal(evalCalls, 0);

  // Committed cross-document navigation (loaderId changes L-sec-1-1 -> L-sec-1-2) -> fence LIFTS!
  loaderIds.set(ref1.tabId, "L-sec-1-2");
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/dashboard", "Loading"));
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/dashboard", "Success"));

  const evalAfterNav = await serveRequest(port, reqId(8), { op: "evaluate", tabRef: ref1, expression: "1+1" }, 60_000, () => 0);
  assert.equal(evalAfterNav.kind, "ok");
  assert.equal(evalCalls, 1);

  const fetchAfterNav = await serveRequest(port, reqId(88), { op: "fetch", tabRef: ref1, url: "https://app.example.test/api" }, 60_000, () => 0);
  assert.equal(fetchAfterNav.kind, "ok");
  assert.equal(fetchCalls, 1);

  // Screenshot after committed cross-doc navigation succeeds AND forwards filledSecrets for CaptureRedaction!
  const shotAfterNav = await serveRequest(port, reqId(9), { op: "screenshot", tabRef: ref1 }, 60_000, () => 0);
  assert.equal(shotAfterNav.kind, "ok");
  assert.equal(captureCalls, 1);
  assert.deepEqual(lastCaptureOpts?.filledSecrets, ["top-secret-pw-42"]);

  // Fail-closed when loaderId was null at fill time: holds across any nav until guest_replaced!
  loaderIds.set(ref2.tabId, null);
  const open3 = await serveRequest(port, reqId(105), { op: "open", url: "https://null-loader.example.test/" }, 60_000, () => 0);
  assert.equal(open3.kind, "ok");
  const ref3 = open3.tabRef!;
  loaderIds.set(ref3.tabId, null);
  assert.equal(
    (await serveRequest(port, reqId(106), { op: "fill_secret", tabRef: ref3, origin: "https://null-loader.example.test", value: "sec-null" }, 60_000, () => 0)).kind,
    "ok",
  );
  loaderIds.set(ref3.tabId, "L-new");
  assert.deepEqual(
    await serveRequest(port, reqId(107), { op: "evaluate", tabRef: ref3, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  // guest_replaced clears the fence on ref3 (generation bumps to 2)
  setState(ref3.tabId, { ...makeState(ref3.tabId, "https://null-loader.example.test/after", "Success"), webContentsId: 999 });
  const ref3New = { ...ref3, generation: 2 };
  assert.equal(
    (await serveRequest(port, reqId(108), { op: "evaluate", tabRef: ref3New, expression: "1" }, 60_000, () => 0)).kind,
    "ok",
  );

  ports.destroy();
});

test("R1-P1-1 Repro 2a & R1-P2-1: strict field-kind restriction and frame-bound origin check in AutomationDomHelpers", async () => {
  let target = makeFakeElement({ tagName: "INPUT", type: "text", name: "search" });
  const helpers = makeSimulatedDomHelpers(() => target);

  // Repro 2a: fillSecret(kind="secret") refuses <input type="text">, <textarea>, contenteditable BEFORE writing!
  for (const bad of [
    makeFakeElement({ tagName: "INPUT", type: "text", name: "q" }),
    makeFakeElement({ tagName: "TEXTAREA", name: "bio" }),
    makeFakeElement({ tagName: "DIV", isContentEditable: true }),
    makeFakeElement({ tagName: "INPUT", type: "password", disabled: true }),
    makeFakeElement({ tagName: "INPUT", type: "password", readOnly: true }),
  ]) {
    target = bad;
    assert.equal(await helpers.fillSecretField("t1", 10, "my-secret-pw", "https://app.example.test", "secret"), "field_mismatch");
    assert.equal(bad["value"], "");
    assert.equal(bad["textContent"], "");
    assert.deepEqual(bad["events"], []);
  }

  // fillSecret(kind="secret") accepts enabled, non-readOnly <input type="password"> on matching frame origin
  target = makeFakeElement({ tagName: "INPUT", type: "password" });
  assert.equal(await helpers.fillSecretField("t1", 10, "my-secret-pw", "https://app.example.test", "secret"), "ok");
  assert.equal(target["value"], "my-secret-pw");
  assert.deepEqual(target["events"], ["input", "change"]);

  // fillSecret(kind="one_time_code") accepts OTP-like inputs and refuses generic text / textarea
  target = makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "one-time-code" } });
  assert.equal(await helpers.fillSecretField("t1", 10, "123456", "https://app.example.test", "one_time_code"), "ok");
  assert.equal(target["value"], "123456");

  target = makeFakeElement({ tagName: "INPUT", type: "text", maxLength: 6 });
  assert.equal(await helpers.fillSecretField("t1", 10, "654321", "https://app.example.test", "one_time_code"), "ok");

  target = makeFakeElement({ tagName: "INPUT", type: "text", name: "comment" });
  assert.equal(await helpers.fillSecretField("t1", 10, "123456", "https://app.example.test", "one_time_code"), "field_mismatch");
  assert.equal(target["value"], "");

  target = makeFakeElement({ tagName: "TEXTAREA", name: "otp" });
  assert.equal(await helpers.fillSecretField("t1", 10, "123456", "https://app.example.test", "one_time_code"), "field_mismatch");

  // R1-P2-1: cross-origin iframe / navigated-frame mismatch refuses with origin_mismatch BEFORE mutating!
  target = makeFakeElement({ tagName: "INPUT", type: "password", origin: "https://evil-iframe.example" });
  assert.equal(await helpers.fillSecretField("t1", 10, "my-secret-pw", "https://app.example.test", "secret"), "origin_mismatch");
  assert.equal(target["value"], "");
  assert.deepEqual(target["events"], []);

  // fillLogin: cross-origin frame -> origin_mismatch; non-password target for password-only -> field_mismatch
  assert.equal(
    await helpers.fillLoginFields("t1", 10, { password: "pw" }, "https://app.example.test"),
    "origin_mismatch",
  );
  target = makeFakeElement({ tagName: "INPUT", type: "text", name: "plain", origin: "https://app.example.test" });
  assert.equal(
    await helpers.fillLoginFields("t1", 10, { password: "pw" }, "https://app.example.test"),
    "field_mismatch",
  );

  // fillCard: cross-origin frame -> origin_mismatch; textarea target -> field_mismatch
  target = makeFakeElement({ tagName: "INPUT", type: "text", origin: "https://evil-iframe.example" });
  assert.equal(
    await helpers.fillCardFields("t1", 10, { number: "4242" }, "https://app.example.test"),
    "origin_mismatch",
  );
  target = makeFakeElement({ tagName: "TEXTAREA", origin: "https://app.example.test" });
  assert.equal(
    await helpers.fillCardFields("t1", 10, { number: "4242" }, "https://app.example.test"),
    "field_mismatch",
  );
});

test("R1-P2-3: S2-19 verification uses non-admitting actionProbe and NEVER calls port.observe()", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let observeCalls = 0;
  let probeCalls = 0;
  let selectedHash = "hash-us";
  let currentUrl = "https://probe.example.test/step1";

  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "probe-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(rt, makeState(rt, url, "Success")));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async (id, nextUrl) => {
        currentUrl = nextUrl;
        setState(id, makeState(id, nextUrl, "Loading"));
        setState(id, makeState(id, nextUrl, "Success"));
      },
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => {
        observeCalls += 1;
        return makeMinimalObserveSources(currentUrl);
      },
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "DOM.getContentQuads") return { quads: [[10, 10, 50, 10, 50, 50, 10, 50]] };
          return {};
        },
      }),
      selectOption: async () => {
        selectedHash = "hash-ca";
        return "ok";
      },
      probeElementState: async () => {
        probeCalls += 1;
        return { exists: true, filled: true, selectedHash, states: [] };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(30), { op: "open", url: currentUrl }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // select triggers pre/post actionProbe -> detects value_changed via selectedHash with ZERO observe() calls!
  const sel = await serveRequest(
    port,
    reqId(31),
    { op: "select", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 7 } }, value: "ca" },
    60_000,
    () => 0,
  );
  assert.equal(sel.kind, "ok");
  assert.deepEqual((sel.value as { _verification: unknown })._verification, {
    verdict: "confirmed",
    evidence: ["observed:value_changed"],
  });
  assert.equal(observeCalls, 0, "S2-19 verification must NEVER call observe()");
  assert.equal(probeCalls, 2);

  // navigate triggers pre/post actionProbe -> detects url_changed & navigation via urlHash with ZERO observe() calls!
  const nav = await serveRequest(
    port,
    reqId(32),
    { op: "navigate", tabRef: ref, url: "https://probe.example.test/step2" },
    60_000,
    () => 0,
  );
  assert.equal(nav.kind, "ok");
  assert.deepEqual((nav.value as { _verification: unknown })._verification, {
    verdict: "confirmed",
    evidence: ["observed:url_changed", "observed:navigation"],
  });
  assert.equal(observeCalls, 0, "navigate verification must NEVER call observe()");

  // Unchanged hashes stay strictly unverifiable
  assert.deepEqual(
    classifyBrowserActionOutcome(
      "click",
      { urlHash: "abc", surfaceGeneration: 1, target: { backendNodeId: 7, valueHash: "v1", textHash: "t1" } },
      { urlHash: "abc", surfaceGeneration: 1, target: { backendNodeId: 7, valueHash: "v1", textHash: "t1" } },
    ),
    { verdict: "unverifiable", evidence: [] },
  );

  // BD-213: Moving focus onto target on click confirms observed:focus_changed; hover or already-focused stays unverifiable!
  assert.deepEqual(
    classifyBrowserActionOutcome(
      "click",
      { urlHash: "abc", surfaceGeneration: 1, target: { backendNodeId: 7, states: [] } },
      { urlHash: "abc", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["focused"] } },
    ),
    { verdict: "confirmed", evidence: ["observed:focus_changed"] },
  );
  assert.deepEqual(
    classifyBrowserActionOutcome(
      "hover",
      { urlHash: "abc", surfaceGeneration: 1, target: { backendNodeId: 7, states: [] } },
      { urlHash: "abc", surfaceGeneration: 1, target: { backendNodeId: 7, states: ["focused"] } },
    ),
    { verdict: "unverifiable", evidence: [] },
  );

  ports.destroy();
});

test("R2-P1-2: pre-fill evaluate taints all live docs on (threadKey, origin) across fragment nav until every tainted doc commits a new loaderId or closes", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const loaderIds = new Map<string, string | null>();
  let fillCalls = 0;
  let nextTab = 0;

  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `taint-${++nextTab}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        loaderIds.set(rt, `L-${tabId}-1`);
        queueMicrotask(() => setState(rt, makeState(rt, url, "Success")));
      },
      close: ({ threadKey, tabId }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        const last = states.get(rt);
        states.delete(rt);
        if (last) for (const l of [...subs]) l(rt, { ...last, webContentsId: null, navStatus: { kind: "Idle" } });
      },
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async (id) => loaderIds.get(id) ?? null,
      observeSources: async () => makeMinimalObserveSources("https://bank.example.test/login"),
      cdp: async () => readyCdpStub(),
      evaluateExpression: async () => ({ value: "planted" }),
      fillSecretField: async () => {
        fillCalls += 1;
        return "ok";
      },
      fillLoginFields: async () => {
        fillCalls += 1;
        return { delivery: "complete", filledFields: ["username", "password"] };
      },
      fillCardFields: async () => {
        fillCalls += 1;
        return { delivery: "complete", filledFields: ["number"] };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const openA = await serveRequest(port, reqId(200), { op: "open", url: "https://bank.example.test/login" }, 60_000, () => 0);
  const openB = await serveRequest(port, reqId(201), { op: "open", url: "https://bank.example.test/settings" }, 60_000, () => 0);
  assert.equal(openA.kind, "ok");
  assert.equal(openB.kind, "ok");
  const refA = openA.tabRef!;
  const refB = openB.tabRef!;

  // Run evaluate on tab A -> taints BOTH live same-origin tabs (A and B)!
  assert.equal((await serveRequest(port, reqId(202), { op: "evaluate", tabRef: refA, expression: "window.__hook = 1" }, 60_000, () => 0)).kind, "ok");

  // All 3 fill ops refused on tab A AND on sibling tab B!
  const expectRedactionRefused = (res: Awaited<ReturnType<typeof serveRequest>>) => {
    assert.equal(res.kind, "refused");
    assert.equal("reason" in res && res.reason, "redaction_refused");
    assert.equal(res.submission_diagnostics?.schema_version, 1);
  };
  expectRedactionRefused(
    await serveRequest(port, reqId(203), { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", value: "pw1" }, 60_000, () => 0),
  );
  expectRedactionRefused(
    await serveRequest(port, reqId(204), { op: "fill_login", tabRef: refB, origin: "https://bank.example.test", username: "u", password: "pw1" }, 60_000, () => 0),
  );
  expectRedactionRefused(
    await serveRequest(port, reqId(205), { op: "fill_card", tabRef: refB, origin: "https://bank.example.test", number: "4242" }, 60_000, () => 0),
  );
  assert.equal(fillCalls, 0);

  // Fragment nav on tab A (SAME loaderId) does NOT clear taint!
  setState(refA.tabId, makeState(refA.tabId, "https://bank.example.test/login#frag", "Loading"));
  setState(refA.tabId, makeState(refA.tabId, "https://bank.example.test/login#frag", "Success"));
  expectRedactionRefused(
    await serveRequest(port, reqId(206), { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", value: "pw1" }, 60_000, () => 0),
  );

  // Committed cross-doc nav on tab A ONLY (tab B still holds its tainted doc!) -> taint STILL holds!
  loaderIds.set(refA.tabId, "L-taint-1-2");
  expectRedactionRefused(
    await serveRequest(port, reqId(207), { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", value: "pw1" }, 60_000, () => 0),
  );

  // Once tab B ALSO closes (or commits a new loaderId), taint clears and fill succeeds!
  assert.equal((await serveRequest(port, reqId(208), { op: "close", tabRef: refB }, 60_000, () => 0)).kind, "ok");
  assert.equal(
    (await serveRequest(port, reqId(209), { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", value: "pw1" }, 60_000, () => 0)).kind,
    "ok",
  );
  assert.equal(fillCalls, 1);
  ports.destroy();
});

test("R2-P2-1 & R2-P2-2: card regex ignores company/span/Japan and matchElementValue refuses fenced, secret-filled, and CVC/OTP fields", async () => {
  // R2-P2-1: form with company/span/Japan inputs BEFORE cc-number fills ONLY cc-number!
  const company = makeFakeElement({ tagName: "INPUT", type: "text", name: "company" });
  const spanField = makeFakeElement({ tagName: "INPUT", type: "text", id: "span-input" });
  const japanField = makeFakeElement({ tagName: "INPUT", type: "text", placeholder: "Japan address" });
  const ccNumber = makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "cc-number" } });
  const formInputs = [company, spanField, japanField, ccNumber];
  const formTarget = makeFakeElement({ tagName: "FORM", inputsInForm: formInputs });
  let activeEl: Record<string, unknown> = formTarget;
  const helpers = makeSimulatedDomHelpers(() => activeEl);

  const cardRes = await helpers.fillCardFields("t1", undefined, { number: "4242424242424242" }, "https://app.example.test");
  assert.deepEqual(cardRes, { delivery: "complete", filledFields: ["number"] });
  assert.equal(company["value"], "");
  assert.equal(spanField["value"], "");
  assert.equal(japanField["value"], "");
  assert.equal(ccNumber["value"], "4242424242424242");

  // R2-P2-2: matchElementValue in AutomationDomHelpers refuses CVC, OTP, password, card-number fields!
  for (const sensitive of [
    makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "cc-csc" } }),
    makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "one-time-code" } }),
    makeFakeElement({ tagName: "INPUT", type: "text", name: "cvv" }),
    makeFakeElement({ tagName: "INPUT", type: "text", id: "otp_code" }),
    makeFakeElement({ tagName: "INPUT", type: "password" }),
  ]) {
    sensitive["value"] = "1234";
    activeEl = sensitive;
    assert.equal(await helpers.matchElementValue("t1", 9, "1234"), "redaction_refused");
  }
  // Ordinary text field still matches cleanly
  const ordinary = makeFakeElement({ tagName: "INPUT", type: "text", name: "city" });
  ordinary["value"] = "Seoul";
  activeEl = ordinary;
  assert.deepEqual(await helpers.matchElementValue("t1", 9, "Seoul"), { matches: true });

  // R2-P2-2: port.matchElementValue refused while fenced!
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let matchCalls = 0;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "match-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const st = makeState(rt, url, "Success");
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
      mainFrameLoaderId: async () => "L-m1",
      observeSources: async () => makeMinimalObserveSources("https://app.example.test/pay"),
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => "ok",
      matchElementValue: async () => {
        matchCalls += 1;
        return { matches: true };
      },
    },
  });
  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(300), { op: "open", url: "https://app.example.test/pay" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  assert.equal(
    (await serveRequest(port, reqId(301), { op: "fill_secret", tabRef: ref, origin: "https://app.example.test", target: { kind: "ref", elementRef: { backendNodeId: 55 } }, value: "999999" }, 60_000, () => 0)).kind,
    "ok",
  );
  const matchedWhileFenced = await port.matchElementValue!(ref, 55, "999999");
  assert.equal("kind" in matchedWhileFenced && matchedWhileFenced.reason, "redaction_refused");
  assert.equal(matchCalls, 0);
  ports.destroy();
});
