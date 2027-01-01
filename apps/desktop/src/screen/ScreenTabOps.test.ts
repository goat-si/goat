// Golden E2E & fail-closed commit-safety guards for ScreenTabOps.
import { strict as assert } from "node:assert";
import { test, type TestContext } from "node:test";
import { createPreviewManager } from "../preview/Manager.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { deadlineClock, refusal, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub, state } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-a2";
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

function makeObserveSources(options: { readonly frameId?: string; readonly url: string; readonly title: string; readonly text: string; readonly secretValue?: string }) {
  const frameId = options.frameId ?? "frame-1";
  const strings = ["", "HTML", "BODY", "INPUT", "BUTTON", "P", "type", "password", "checkbox", "name", "api_key", "visible", "none", options.text, "Agree", options.url, frameId];
  const idx = (s: string) => (strings.includes(s) ? strings.indexOf(s) : strings.push(s) - 1);
  const secretIdx = options.secretValue !== undefined ? idx(options.secretValue) : -1;
  return {
    snapshot: {
      strings,
      documents: [{
        documentURL: idx(options.url), frameId: idx(frameId),
        nodes: {
          parentIndex: [-1, 0, 1, 1, 1], nodeType: [9, 1, 1, 1, 3], nodeName: [idx("#document"), idx("BODY"), idx("INPUT"), idx("INPUT"), idx("#text")],
          backendNodeId: [1, 2, 10, 11, 12],
          attributes: [[], [], [idx("type"), idx("password"), idx("name"), idx("api_key")], [idx("type"), idx("checkbox")], []],
          inputChecked: { index: [3] },
          ...(secretIdx >= 0 ? { inputValue: { index: [2], value: [secretIdx] } } : {}),
        },
        layout: { nodeIndex: [2, 3, 4], bounds: [[10, 20, 200, 30], [10, 60, 100, 40], [10, 120, 300, 20]], styles: [2, 3, 4].map(() => [idx("visible"), idx("none"), idx("none")]), text: [-1, -1, idx(options.text)] },
      }],
    },
    ax: [
      { backendDOMNodeId: 10, role: { value: "textbox" }, name: { value: "Secret" } },
      { backendDOMNodeId: 11, role: { value: "checkbox" }, name: { value: "Agree" } },
      { backendDOMNodeId: 12, role: { value: "StaticText" }, name: { value: options.text } },
    ],
    frameTree: { frame: { id: frameId, url: options.url }, childFrames: [] },
    title: options.title,
    cookies: [{ name: "session", value: "super-secret-cookie-value-999" }],
  };
}

function tabPorts(t: TestContext, title: string, tabs: Partial<AutomationTabSource>) {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-1",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          const current = state(id, { webContentsId: 42, controller: "agent", navStatus: { kind: "Success", url, title } });
          states.set(id, current);
          for (const l of listeners) l(id, current);
        });
        return true;
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (listeners.add(l), () => listeners.delete(l)),
      navigate: async () => undefined, goBack: async () => undefined, goForward: async () => undefined,
      observeSources: async () => makeObserveSources({ url: "https://example.test/", title, text: "Body", secretValue: "fresh-password-secret-888" }),
      cdp: async () => readyCdpStub(),
      ...tabs,
    },
  });
  t.after(() => ports.destroy());
  return ports;
}

test("golden end-to-end: open -> observe -> type_text -> press_key(Enter) -> wait_for -> redacted screenshot -> close", async (t) => {
  const png = pngWithSize(640, 480);
  const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
  const baseSend = cdp.debuggee.sendCommand;
  const cdpCommands: Array<{ method: string; params: Record<string, unknown> }> = [];
  let observeText = "Initial Page";
  cdp.debuggee.sendCommand = (async (method: string, params: Record<string, unknown> = {}, sessionId?: string) => {
    cdpCommands.push({ method, params });
    if (method === "Performance.enable" || method === "Performance.disable" || method === "Accessibility.disable") return {};
    if (method === "Performance.getMetrics") return { metrics: [{ name: "Nodes", value: 12 }] };
    if (method === "DOMSnapshot.captureSnapshot") return makeObserveSources({ frameId: "top", url: "https://example.test/search", title: "Search", text: observeText }).snapshot;
    if (method === "Accessibility.getFullAXTree") return { nodes: makeObserveSources({ frameId: "top", url: "https://example.test/search", title: "Search", text: observeText }).ax };
    if (method === "Runtime.evaluate" && String(params["expression"]).includes("px-captcha")) return { result: { value: false } };
    if (method === "Page.getFrameTree" && sessionId === undefined) return { frameTree: { frame: { id: "top", url: "https://example.test/search" }, childFrames: [] } };
    if (method === "Network.getCookies") return { cookies: [] };
    if (method === "DOM.getContentQuads") return { quads: [[10, 20, 210, 20, 210, 50, 10, 50]] };
    if (method === "Runtime.callFunctionOn" && String(params["functionDeclaration"]).includes('states.push("focused")')) return { result: { value: { exists: true, filled: false, states: ["focused"] } } };
    if (method === "Runtime.callFunctionOn" && String(params["functionDeclaration"]).includes('args.phase === "ends"')) return { result: { value: "ok" } };
    if (method === "Input.dispatchKeyEvent" && params["key"] === "Enter" && params["type"] === "keyDown") observeText = "Results Ready";
    return baseSend(method, params, sessionId);
  }) as typeof cdp.debuggee.sendCommand;

  const guest = makeCaptureGuest({ id: 42, capturePage: async () => pngImage(png), cdp });
  const { port, setFromId } = makeTestPort("darwin");
  setFromId((id) => id === 42 ? guest.wc : null);
  const artifacts = makeArtifactPort();
  const manager = createPreviewManager(port, { artifacts, egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] } });
  const spawned: Array<Promise<unknown>> = [];
  const offAgent = manager.subscribeAgentTabRequests((request) => {
    const rt = runtimeTabIdFor(request.threadKey, request.tabId)!;
    spawned.push(request.action === "open" ? manager.createTab(rt).then(() => manager.registerWebview(rt, 42)) : manager.closeTab(rt));
  });
  t.after(async () => { offAgent(); await manager.destroy(); });

  const automationPort = manager.automation.portFor(THREAD);
  const request = (n: number, body: Record<string, unknown>) =>
    serveRequest(automationPort, `${manager.automation.epoch}.host0123456789abcdef-1:${n}`, body, deadlineClock() + 60_000, deadlineClock);
  const openRes = await request(1, { op: "open", url: "https://example.test/search" });
  assert.equal(openRes.kind, "ok");
  const tabRef = openRes.tabRef!;
  await Promise.all(spawned.splice(0));

  assert.equal((await request(2, { op: "observe", tabRef })).kind, "ok");
  assert.equal((await request(3, { op: "type_text", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 10 } }, text: "hello world" })).kind, "ok");
  assert.ok(cdpCommands.some((c) => c.method === "Input.insertText" && c.params["text"] === "hello world"));
  assert.equal((await request(4, { op: "press_key", tabRef, key: "Enter" })).kind, "ok");
  const waitRes = await request(5, { op: "wait_for", tabRef, condition: { text: "Results Ready" }, timeoutMs: 5_000 });
  assert.equal(waitRes.kind, "ok");
  assert.equal((waitRes.value as { met: boolean }).met, true);

  const beforeHover = cdpCommands.length;
  assert.equal((await request(10, { op: "hover", tabRef, target: { kind: "point", point: { x: 50, y: 60 } } })).kind, "ok");
  assert.ok(cdpCommands.slice(beforeHover).some(({ method, params }) =>
    method === "Input.dispatchMouseEvent" && params.type === "mouseMoved" && params.x === 50 && params.y === 60
  ));

  const shotRes = await request(6, { op: "screenshot", tabRef });
  assert.equal(shotRes.kind, "ok");
  assert.equal(cdp.helperCalls.filter((h) => h.method === "verify").length, 3);
  assert.equal(artifacts.writeFile.mock.callCount(), 0);

  cdp.setVerify("top", [{ ok: true, forced: 0, failures: 0 }, { ok: false, forced: 1, failures: 1 }]);
  assert.equal((await request(7, { op: "screenshot", tabRef })).kind, "refused");
  assert.equal((await request(8, { op: "close", tabRef })).kind, "ok");
  await Promise.all(spawned.splice(0));
  assert.deepEqual(await request(9, { op: "status", tabRef }), { kind: "refused", reason: "tab_closed" });
});

test("P1-1: multi-step CDP ops and post-dispatch evaluate timeout return unknown (never nothingSent)", async (t) => {
  const portTimeout = tabPorts(t, "Eval", { evaluateExpression: async () => "expired" }).portFor(THREAD);
  const open = await serveRequest(portTimeout, reqId(100), { op: "open", url: "https://example.test/" }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(open.kind, "ok");
  assert.deepEqual(await serveRequest(portTimeout, reqId(101), { op: "evaluate", tabRef: open.tabRef!, expression: "while (true) {}" }, deadlineClock() + 60_000, deadlineClock), { kind: "unknown", reason: "lost_channel" });

  const ref: AgentTabRef = { threadId: THREAD, tabId: "tab-1", generation: 1 };
  const makeFakePort = (refuseOnCall: number) => {
    let callCount = 0;
    return {
      version: 1, threadId: THREAD, epoch: EPOCH,
      cdp: async () => ({
        leaseId: "lease-1", ref,
        send: async (method: string, _params?: Record<string, unknown>, requestId?: string) => {
          if (++callCount === refuseOnCall) return { kind: "refused" as const, reason: "user_in_control" as const, nothingSent: true as const, message: "taken over" };
          if (method === "DOM.getContentQuads") return { result: { quads: [[10, 10, 50, 10, 50, 50, 10, 50]] } };
          return { result: {}, ...(requestId ? { receipt: { kind: "dispatched" as const, requestId, ref, at: 1 } } : {}) };
        },
        end: () => undefined,
      }),
    } as unknown as Parameters<typeof serveExtendedTabOp>[0]["port"];
  };
  const point = (x: number, y: number) => ({ kind: "point", point: { x, y } });
  for (const [id, refuseOnCall, op, args] of [
    [200, 8, "set_value", { target: point(20, 20), text: "new" }],
    [201, 2, "press_key", { key: "Enter" }],
    [202, 4, "click", { target: point(20, 20), count: 2 }],
    [203, 3, "drag", { from: point(10, 10), to: point(80, 80) }],
  ] as const) {
    assert.deepEqual(
      await serveExtendedTabOp({ port: makeFakePort(refuseOnCall), op, id: reqId(id), tabRef: ref, request: { op, tabRef: ref, ...args }, deadline: deadlineClock() + 60_000, now: deadlineClock, maxReplyBytes: 1_000_000 }),
      { kind: "unknown", reason: "lost_channel" },
      op,
    );
  }
});

test("set_value on a button is refused before anything is sent, named by role or by coordinates", async () => {
  const [bounds, form] = [{ x: 10, y: 10, width: 80, height: 30 }, { x: 0, y: 0, width: 400, height: 400 }];
  let leases = 0;
  const port = {
    observe: async () => ({ elements: [{ frameId: "main", backendNodeId: 5, role: "form", bounds: form }, { frameId: "main", backendNodeId: 7, role: "button", name: "Save", bounds }], frames: [] }),
    probeClickTarget: async () => ({ state: "visible" }),
    setSpecializedInputValue: async (_id: string, _ref: AgentTabRef, node: number) => (node === 7 ? refusal("field_mismatch", "no text") : { status: "not_specialized" }),
    cdp: async () => ((leases += 1), refusal("unavailable", "no lease")),
  } as unknown as Parameters<typeof serveExtendedTabOp>[0]["port"];
  const tabRef: AgentTabRef = { threadId: THREAD, tabId: "tab-1", generation: 1 };
  for (const target of [{ kind: "selector", selector: 'role=button[name="Save"]' }, { kind: "point", point: { x: 20, y: 20 } }]) {
    const outcome = await serveExtendedTabOp({ port, op: "set_value", id: reqId(400), tabRef, request: { target, text: "x" }, deadline: deadlineClock() + 60_000, now: deadlineClock, maxReplyBytes: 64 });
    assert.deepEqual(outcome, { kind: "refused", reason: "field_mismatch" }, target.kind);
  }
  assert.equal(leases, 0);
});

test("P1-2 & P1-3: evaluate refreshes fresh secrets on never-observed tab, masks keys without prototype pollution, and fails oversized as unknown", async (t) => {
  let evalPayload: unknown = JSON.parse('{"cookie":"session=super-secret-cookie-value-999","password":"fresh-password-secret-888","super-secret-cookie-value-999":"key-carried-secret","__proto__":{"polluted":true}}');
  const port = tabPorts(t, "Secret", { evaluateExpression: async () => ({ value: evalPayload }) }).portFor(THREAD);
  const open = await serveRequest(port, reqId(300), { op: "open", url: "https://example.test/" }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(open.kind, "ok");
  const evaluated = await serveRequest(port, reqId(301), { op: "evaluate", tabRef: open.tabRef!, expression: "readPageState()" }, deadlineClock() + 60_000, deadlineClock);
  assert.equal(evaluated.kind, "ok");
  const serialized = JSON.stringify(evaluated.value);
  assert.ok(!serialized.includes("super-secret-cookie-value-999"));
  assert.ok(!serialized.includes("fresh-password-secret-888"));
  assert.equal(({} as Record<string, unknown>)["polluted"], undefined);

  evalPayload = { payload: "x".repeat(500) };
  assert.deepEqual(
    await serveExtendedTabOp({ port, op: "evaluate", id: reqId(302), tabRef: open.tabRef!, request: { op: "evaluate", tabRef: open.tabRef!, expression: "'x'.repeat(500)" }, deadline: deadlineClock() + 60_000, now: deadlineClock, maxReplyBytes: 64 }),
    { kind: "unknown", reason: "lost_channel" },
  );
});
