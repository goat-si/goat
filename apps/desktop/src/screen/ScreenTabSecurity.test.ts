// R1/R2 security guards: post-fill secret fence, strict field-kind & frame-bound origin checks, pre-fill evaluate taint, sensitive matchElementValue refusal.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";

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
    tabId, webContentsId: 88, navStatus: { kind, url, title: "Auth" },
    canGoBack: true, canGoForward: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "system", audioMuted: false, audible: false, controller: "agent", capturing: false,
    updatedAt: "2026-12-02T00:00:00.000Z",
  };
}

function makeMinimalObserveSources(url: string) {
  const strings = ["", "#document", "BODY", url, "frame-1"];
  return {
    snapshot: {
      strings,
      documents: [{ documentURL: 3, frameId: 4, nodes: { parentIndex: [-1, 0], nodeType: [9, 1], nodeName: [1, 2], backendNodeId: [1, 2], attributes: [[], []] }, layout: { nodeIndex: [], bounds: [], styles: [], text: [] } }],
    },
    ax: [],
    frameTree: { frame: { id: "frame-1", url }, childFrames: [] },
    title: "Auth",
    cookies: [],
  };
}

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
          { location: { origin: "https://top.example.test" }, HTMLInputElement: { prototype: {} } },
          { querySelectorAll: () => [] },
          class FakeEvent { readonly type: string; constructor(type: string) { this.type = type; } },
        ) as (this: unknown, ...args: unknown[]) => unknown;
        const args = ((params["arguments"] as Array<{ value?: unknown; objectId?: string }>) ?? []).map((a) => (a.objectId ? getTarget() : a.value));
        return { result: { value: fn.apply(getTarget(), args) } };
      }
      return {};
    },
  }));
}

function makeFakeElement(opts: {
  tagName: string; type?: string; origin?: string; disabled?: boolean; readOnly?: boolean;
  isContentEditable?: boolean; attrs?: Record<string, string>; name?: string; id?: string; maxLength?: number;
}) {
  const attrs = opts.attrs ?? {};
  const events: string[] = [];
  return {
    nodeType: 1, isConnected: true, tagName: opts.tagName, type: opts.type ?? "text",
    disabled: opts.disabled ?? false, readOnly: opts.readOnly ?? false,
    isContentEditable: opts.isContentEditable ?? false, name: opts.name ?? "", id: opts.id ?? "",
    placeholder: "", maxLength: opts.maxLength ?? -1, value: "", textContent: "", events,
    getBoundingClientRect: () => ({ width: 100, height: 20, right: 100, bottom: 20 }),
    ownerDocument: {
      defaultView: {
        origin: opts.origin ?? "https://app.example.test", location: { origin: opts.origin ?? "https://app.example.test" }, scrollX: 0, scrollY: 0, Event, getComputedStyle: () => ({}),
        HTMLInputElement: { prototype: Object.defineProperty({}, "value", { set(this: object, value: string) { Object.defineProperty(this, "value", { value, writable: true }); } }) },
      },
      querySelectorAll: () => [],
    },
    getAttribute: (k: string) => attrs[k.toLowerCase()] ?? null,
    closest: () => null,
    focus: () => undefined,
    dispatchEvent: (ev: { type: string }) => events.push(ev.type),
  } as Record<string, unknown>;
}

test("R1-P1-1 & R2-P1-1: fillSecret fences evaluate/fetch/screenshot across fragment/204/null loaderId, lifts only on cross-doc loaderId or guest_replaced", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const loaderIds = new Map<string, string | null>();
  let evalCalls = 0, fetchCalls = 0, captureCalls = 0, nextTab = 0;
  let lastCaptureOpts: { readonly filledSecrets?: ReadonlyArray<string> } | undefined;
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
      evaluateExpression: async () => ((evalCalls += 1), { value: "eval-ok" }),
      fetchInTab: async (_id, url) => ((fetchCalls += 1), { kind: "ok", url, status: 200, ok: true, contentType: "text/plain", text: "ok", truncated: false }),
      captureRedactedPng: async (_id, opts) => ((captureCalls += 1), (lastCaptureOpts = opts), { png: pngWithSize(320, 240), width: 320, height: 240, mimeType: "image/png" }),
    },
  });

  const port = ports.portFor(THREAD);
  const open1 = await serveRequest(port, reqId(1), { op: "open", url: "https://app.example.test/login" }, 60_000, () => 0);
  const open2 = await serveRequest(port, reqId(2), { op: "open", url: "https://app.example.test/other" }, 60_000, () => 0);
  assert.equal(open1.kind, "ok");
  assert.equal(open2.kind, "ok");
  const ref1 = open1.tabRef!;
  const ref2 = open2.tabRef!;
  assert.equal((await serveRequest(port, reqId(3), { op: "fill_secret", tabRef: ref1, origin: "https://app.example.test", kind: "secret", value: "top-secret-pw-42" }, 60_000, () => 0)).kind, "ok");

  assert.deepEqual(await serveRequest(port, reqId(4), { op: "evaluate", tabRef: ref1, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.deepEqual(await serveRequest(port, reqId(5), { op: "screenshot", tabRef: ref1 }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } });
  assert.deepEqual(await serveRequest(port, reqId(55), { op: "fetch", tabRef: ref1, url: "https://app.example.test/api" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.deepEqual(await serveRequest(port, reqId(7), { op: "evaluate", tabRef: ref2, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.deepEqual(await serveRequest(port, reqId(56), { op: "fetch", tabRef: ref2, url: "https://app.example.test/api" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });

  // Fragment nav / 204 / null loaderId all keep fence engaged.
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login#x", "Loading"));
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/login#x", "Success"));
  assert.deepEqual(await serveRequest(port, reqId(101), { op: "evaluate", tabRef: ref1, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  loaderIds.set(ref1.tabId, null);
  assert.deepEqual(await serveRequest(port, reqId(104), { op: "evaluate", tabRef: ref1, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.equal(evalCalls + fetchCalls + captureCalls, 0);

  // Committed cross-document navigation lifts fence and forwards filledSecrets to CaptureRedaction.
  loaderIds.set(ref1.tabId, "L-sec-1-2");
  setState(ref1.tabId, makeState(ref1.tabId, "https://app.example.test/dashboard", "Success"));
  assert.equal((await serveRequest(port, reqId(8), { op: "evaluate", tabRef: ref1, expression: "1" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(88), { op: "fetch", tabRef: ref1, url: "https://app.example.test/api" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(9), { op: "screenshot", tabRef: ref1 }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(lastCaptureOpts?.filledSecrets, ["top-secret-pw-42"]);

  // Fail-closed when loaderId was null at fill time: holds across loader changes until guest_replaced.
  const open3 = await serveRequest(port, reqId(105), { op: "open", url: "https://null-loader.example.test/" }, 60_000, () => 0);
  assert.equal(open3.kind, "ok");
  const ref3 = open3.tabRef!;
  loaderIds.set(ref3.tabId, null);
  assert.equal((await serveRequest(port, reqId(106), { op: "fill_secret", tabRef: ref3, origin: "https://null-loader.example.test", value: "sec-null" }, 60_000, () => 0)).kind, "ok");
  loaderIds.set(ref3.tabId, "L-new");
  assert.deepEqual(await serveRequest(port, reqId(107), { op: "evaluate", tabRef: ref3, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  setState(ref3.tabId, { ...makeState(ref3.tabId, "https://null-loader.example.test/after", "Success"), webContentsId: 999 });
  assert.equal((await serveRequest(port, reqId(108), { op: "evaluate", tabRef: { ...ref3, generation: 2 }, expression: "1" }, 60_000, () => 0)).kind, "ok");
  ports.destroy();
});

test("R1-P1-1, R1-P2-1 & R2-P2-2: strict field-kind, frame-bound origin, and sensitive matchElementValue refusals", async () => {
  let target = makeFakeElement({ tagName: "INPUT", type: "text", name: "search" });
  const helpers = makeSimulatedDomHelpers(() => target);

  for (const bad of [
    makeFakeElement({ tagName: "INPUT", type: "text", name: "q" }),
    makeFakeElement({ tagName: "TEXTAREA", name: "bio" }),
    makeFakeElement({ tagName: "DIV", isContentEditable: true }),
    makeFakeElement({ tagName: "INPUT", type: "password", disabled: true }),
    makeFakeElement({ tagName: "INPUT", type: "password", readOnly: true }),
  ]) {
    target = bad;
    assert.equal(await helpers.fillSecretField("t1", 10, "pw", "https://app.example.test", "secret"), "field_mismatch");
    assert.equal(bad["value"], "");
    assert.deepEqual(bad["events"], []);
  }
  target = makeFakeElement({ tagName: "INPUT", type: "password" });
  assert.equal(await helpers.fillSecretField("t1", 10, "pw", "https://app.example.test", "secret"), "ok");
  assert.equal(target["value"], "pw");

  target = makeFakeElement({ tagName: "INPUT", type: "text", name: "comment" });
  assert.equal(await helpers.fillSecretField("t1", 10, "123456", "https://app.example.test", "one_time_code"), "field_mismatch");
  target = makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "one-time-code" } });
  assert.equal(await helpers.fillSecretField("t1", 10, "123456", "https://app.example.test", "one_time_code"), "ok");

  // Cross-origin frame refuses before mutating across fillSecret / fillLogin / fillCard.
  target = makeFakeElement({ tagName: "INPUT", type: "password", origin: "https://evil-iframe.example" });
  assert.equal(await helpers.fillSecretField("t1", 10, "pw", "https://app.example.test", "secret"), "origin_mismatch");
  assert.equal(await helpers.fillLoginFields("t1", 10, { password: "pw" }, "https://app.example.test"), "origin_mismatch");
  assert.equal(await helpers.fillCardFields("t1", 10, { number: "4242" }, "https://app.example.test"), "origin_mismatch");
  assert.equal(target["value"], "");

  // Sensitive fields refuse matchElementValue.
  for (const sensitive of [
    makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "cc-csc" } }),
    makeFakeElement({ tagName: "INPUT", type: "text", attrs: { autocomplete: "one-time-code" } }),
    makeFakeElement({ tagName: "INPUT", type: "text", name: "cvv" }),
    makeFakeElement({ tagName: "INPUT", type: "text", id: "otp_code" }),
    makeFakeElement({ tagName: "INPUT", type: "password" }),
  ]) {
    sensitive["value"] = "1234";
    target = sensitive;
    assert.equal(await helpers.matchElementValue("t1", 9, "1234"), "redaction_refused");
  }
});

test("R2-P1-2 & R2-P2-2: pre-fill evaluate taints all same-origin docs until every tainted doc commits a new loaderId or closes, and matchElementValue refuses while fenced", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const loaderIds = new Map<string, string | null>();
  let fillCalls = 0, matchCalls = 0, nextTab = 0;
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
      fillSecretField: async () => ((fillCalls += 1), "ok"),
      fillLoginFields: async () => ((fillCalls += 1), { delivery: "complete", filledFields: ["username", "password"] }),
      fillCardFields: async () => ((fillCalls += 1), { delivery: "complete", filledFields: ["number"] }),
      matchElementValue: async () => ((matchCalls += 1), { matches: true }),
    },
  });

  const port = ports.portFor(THREAD);
  const openA = await serveRequest(port, reqId(200), { op: "open", url: "https://bank.example.test/login" }, 60_000, () => 0);
  const openB = await serveRequest(port, reqId(201), { op: "open", url: "https://bank.example.test/settings" }, 60_000, () => 0);
  assert.equal(openA.kind, "ok");
  assert.equal(openB.kind, "ok");
  const refA = openA.tabRef!;
  const refB = openB.tabRef!;
  assert.equal((await serveRequest(port, reqId(202), { op: "evaluate", tabRef: refA, expression: "window.__hook = 1" }, 60_000, () => 0)).kind, "ok");

  for (const [id, req] of [
    [203, { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", value: "pw1" }],
    [204, { op: "fill_login", tabRef: refB, origin: "https://bank.example.test", username: "u", password: "pw1" }],
    [205, { op: "fill_card", tabRef: refB, origin: "https://bank.example.test", number: "4242" }],
  ] as const) {
    const res = await serveRequest(port, reqId(id), req, 60_000, () => 0);
    assert.equal(res.kind, "refused");
    assert.equal("reason" in res && res.reason, "redaction_refused");
  }
  assert.equal(fillCalls, 0);

  // Cross-doc nav on tab A alone still leaves sibling tab B tainted -> still refused.
  loaderIds.set(refA.tabId, "L-taint-1-2");
  assert.equal((await serveRequest(port, reqId(207), { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", value: "pw1" }, 60_000, () => 0)).kind, "refused");
  // Closing tab B clears taint -> fill succeeds, then matchElementValue is refused while fenced.
  assert.equal((await serveRequest(port, reqId(208), { op: "close", tabRef: refB }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(209), { op: "fill_secret", tabRef: refA, origin: "https://bank.example.test", target: { kind: "ref", elementRef: { backendNodeId: 55 } }, value: "pw1" }, 60_000, () => 0)).kind, "ok");
  assert.equal(fillCalls, 1);
  const matchedWhileFenced = await port.matchElementValue!(refA, 55, "pw1");
  assert.equal("kind" in matchedWhileFenced && matchedWhileFenced.reason, "redaction_refused");
  assert.equal(matchCalls, 0);
  ports.destroy();
});
