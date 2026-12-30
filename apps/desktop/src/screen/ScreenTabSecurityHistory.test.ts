// R3/R4/R5 security history guards: history-entry & bfcache fence re-engagement, mid-fill loaderId drift, concurrent evaluate/fill serialization, same-doc pushState/frameNavigated learning, origin drift.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { setImmediate as nextTurn } from "node:timers/promises";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "11223344556677889900aabbccddeeff";
const THREAD = "goat2-local:thread-r3";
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

function makeState(tabId: string, url: string, over: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId, webContentsId: 91, navStatus: { kind: "Success", url, title: "Checkout" },
    canGoBack: true, canGoForward: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "system", audioMuted: false, audible: false, controller: "agent", capturing: false,
    updatedAt: "2026-12-02T00:00:00.000Z", ...over,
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
    title: "Checkout",
    cookies: [],
  };
}

test("R3-P1-1: history back to fenced entry (new loaderId), bfcache restore, and guest_replaced re-engage fence", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let loaderId: string | null = "L1";
  let historyEntryId: number | null = 4;
  let evalCalls = 0, captureCalls = 0, matchCalls = 0;
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "hist-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(rt, makeState(rt, url)));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async (id) => {
        loaderId = "L3";
        historyEntryId = 4;
        setState(id, makeState(id, "https://shop.example.test/pay"));
      },
      goForward: async () => undefined,
      mainFrameLoaderId: async () => loaderId,
      mainFrameHistoryEntryId: async () => historyEntryId,
      observeSources: async () => makeMinimalObserveSources("https://shop.example.test/pay"),
      cdp: async () => readyCdpStub(),
      fillCardFields: async () => ({ delivery: "complete", filledFields: ["number", "cvc"] }),
      evaluateExpression: async () => ((evalCalls += 1), { value: "ok" }),
      captureRedactedPng: async () => ((captureCalls += 1), { png: pngWithSize(320, 240), width: 320, height: 240, mimeType: "image/png" }),
      matchElementValue: async () => ((matchCalls += 1), { matches: true }),
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(1), { op: "open", url: "https://shop.example.test/pay" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  assert.equal((await serveRequest(port, reqId(2), { op: "fill_card", tabRef: ref, origin: "https://shop.example.test", target: { kind: "ref", elementRef: { backendNodeId: 44 } }, number: "4242424242424242", cvc: "987" }, 60_000, () => 0)).kind, "ok");

  loaderId = "L2"; historyEntryId = 6;
  setState(ref.tabId, makeState(ref.tabId, "https://shop.example.test/receipt"));
  assert.equal((await serveRequest(port, reqId(4), { op: "screenshot", tabRef: ref }, 60_000, () => 0)).kind, "ok");

  assert.equal((await serveRequest(port, reqId(5), { op: "history", tabRef: ref, direction: "back" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(await serveRequest(port, reqId(6), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.equal((await serveRequest(port, reqId(7), { op: "screenshot", tabRef: ref }, 60_000, () => 0)).kind, "refused");
  const matchBlocked = await port.matchElementValue!(ref, 44, "987");
  assert.equal("kind" in matchBlocked && matchBlocked.reason, "redaction_refused");

  // bfcache L1 restore & guest_replaced returning to entry 4 both stay fenced.
  loaderId = "L1"; historyEntryId = 9;
  assert.deepEqual(await serveRequest(port, reqId(8), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  loaderId = "L4"; historyEntryId = 4;
  setState(ref.tabId, makeState(ref.tabId, "https://shop.example.test/pay", { webContentsId: 502 }));
  assert.deepEqual(await serveRequest(port, reqId(9), { op: "evaluate", tabRef: { ...ref, generation: 2 }, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.equal(evalCalls + matchCalls, 0);
  assert.equal(captureCalls, 1);
  ports.destroy();
});

test("R3-P2-1 & R3-P2-2: mid-fill loaderId change fails closed; concurrent evaluate/fillCard serialize per (threadKey, origin)", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let loaderId = "L1";
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "midfill-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(rt, makeState(rt, url)));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined, goBack: async () => undefined, goForward: async () => undefined,
      mainFrameLoaderId: async () => loaderId,
      mainFrameHistoryEntryId: async () => 1,
      observeSources: async () => makeMinimalObserveSources("https://mid.example.test/"),
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => ((loaderId = "L2"), "ok"),
      evaluateExpression: async () => ({ value: "no" }),
    },
  });
  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(20), { op: "open", url: "https://mid.example.test/" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  assert.equal((await serveRequest(port, reqId(21), { op: "fill_secret", tabRef: ref, origin: "https://mid.example.test", value: "sec-mid" }, 60_000, () => 0)).kind, "ok");
  loaderId = "L3";
  assert.deepEqual(await serveRequest(port, reqId(23), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  ports.destroy();

  for (const order of ["eval-first", "fill-first"] as const) {
    const rs = new Map<string, DesktopPreviewTabState>();
    const rsubs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
    const rp = createAutomationPorts({
      epoch: EPOCH,
      newTabId: () => `race-${order}`,
      renderer: {
        open: ({ threadKey, tabId, url }) => {
          const rt = runtimeTabIdFor(threadKey, tabId)!;
          queueMicrotask(() => {
            const st = makeState(rt, url);
            rs.set(rt, st);
            for (const l of [...rsubs]) l(rt, st);
          });
        },
        close: () => undefined,
      },
      tabs: {
        state: (id) => rs.get(id) ?? null,
        subscribe: (l) => (rsubs.add(l), () => rsubs.delete(l)),
        navigate: async () => undefined, goBack: async () => undefined, goForward: async () => undefined,
        mainFrameLoaderId: async () => "L-race-1",
        mainFrameHistoryEntryId: async () => 10,
        observeSources: async () => makeMinimalObserveSources("https://race.example.test/pay"),
        cdp: async () => readyCdpStub(),
        // Leave the first operation in flight while the competing request reaches the guard.
        evaluateExpression: async () => {
          await nextTurn();
          return { value: "hook" };
        },
        fillCardFields: async () => {
          await nextTurn();
          return { delivery: "complete", filledFields: ["number"] };
        },
      },
    });
    const p = rp.portFor(THREAD);
    const ropen = await serveRequest(p, reqId(30), { op: "open", url: "https://race.example.test/pay" }, 60_000, () => 0);
    assert.equal(ropen.kind, "ok");
    const rref = ropen.tabRef!;
    const evalCall = () => p.evaluate(reqId(31), rref, "window.__hook = 1");
    const fillCall = () => p.fillCard!(reqId(32), rref, { origin: "https://race.example.test" }, { number: "4242424242424242" });
    const [first, second] = order === "eval-first" ? await Promise.all([evalCall(), fillCall()]) : await Promise.all([fillCall(), evalCall()]);
    assert.equal(first.receipt.kind, "dispatched");
    assert.equal(second.receipt.kind, "refused");
    assert.equal(second.receipt.reason, "redaction_refused");
    rp.destroy();
  }
});

test("R4/R5: same-doc pushState/fragment/frameNavigated restore keeps fence, and transient CDP error recovers cleanly", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const cdpEvents = new Set<(method: string, params: unknown) => void>();
  let loaderId: string | null = "L1";
  let historyEntryId: number | null = 4;
  let evalCalls = 0;
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "r5-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(rt, makeState(rt, url)));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async (id, url) => {
        if (url.includes("#y")) historyEntryId = 9;
        else { loaderId = "L2"; historyEntryId = 6; }
        setState(id, makeState(id, url));
      },
      goBack: async (id) => {
        loaderId = "L3"; historyEntryId = 4;
        setState(id, makeState(id, "https://shop.example.test/pay"));
      },
      goForward: async () => undefined,
      mainFrameLoaderId: async () => loaderId,
      mainFrameHistoryEntryId: async () => historyEntryId,
      observeSources: async () => makeMinimalObserveSources("https://shop.example.test/pay"),
      cdp: async () => ({
        devtoolsOpen: () => false,
        send: async (method) => (method === "DOM.getDocument" ? { root: { nodeId: 1 } } : {}),
        onEvent: (l) => (cdpEvents.add(l), () => cdpEvents.delete(l)),
        onDetach: () => () => undefined,
      }),
      fillCardFields: async () => ({ delivery: "complete", filledFields: ["number", "cvc"] }),
      evaluateExpression: async () => ((evalCalls += 1), { value: "ok" }),
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(70), { op: "open", url: "https://shop.example.test/pay" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  await serveRequest(port, reqId(71), { op: "logs", tabRef: ref, since: 0 }, 60_000, () => 0);
  assert.equal((await serveRequest(port, reqId(72), { op: "fill_card", tabRef: ref, origin: "https://shop.example.test", target: { kind: "ref", elementRef: { backendNodeId: 70 } }, number: "4242424242424242", cvc: "987" }, 60_000, () => 0)).kind, "ok");

  // Leave -> restore -> immediate same-doc #y nav without intervening evaluate -> still fenced!
  assert.equal((await serveRequest(port, reqId(73), { op: "navigate", tabRef: ref, url: "https://shop.example.test/other" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(74), { op: "history", tabRef: ref, direction: "back" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(75), { op: "navigate", tabRef: ref, url: "https://shop.example.test/pay#y" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(await serveRequest(port, reqId(76), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });

  // Page-driven restore via Page.frameNavigated -> Page.navigatedWithinDocument stays fenced.
  loaderId = "L7"; historyEntryId = 4;
  for (const l of cdpEvents) l("Page.frameNavigated", { frame: { id: "main", loaderId: "L7" } });
  await new Promise((r) => setImmediate(r));
  historyEntryId = 11;
  for (const l of cdpEvents) l("Page.navigatedWithinDocument", { url: "https://shop.example.test/pay#z" });
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(await serveRequest(port, reqId(77), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });

  // Transient CDP outage fails closed temporarily but recovers on clean doc (L8, e20) while fenced entry 4 stays fenced.
  loaderId = null; historyEntryId = null;
  setState(ref.tabId, makeState(ref.tabId, "https://shop.example.test/transient"));
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(await serveRequest(port, reqId(78), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  loaderId = "L8"; historyEntryId = 20;
  assert.equal((await serveRequest(port, reqId(79), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0)).kind, "ok");
  loaderId = "L9"; historyEntryId = 4;
  assert.deepEqual(await serveRequest(port, reqId(80), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.equal(evalCalls, 1);
  ports.destroy();
});

test("R4-P2-1 & R4-P3-2: origin drift inside evaluate gate refuses unavailable pre-dispatch; null historyEntryId at fill fails closed", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let loaderId = "L1";
  let historyEntryId: number | null = null;
  let evalCalls = 0;
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "drift-tab",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(rt, makeState(rt, url)));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined, goBack: async () => undefined, goForward: async () => undefined,
      mainFrameLoaderId: async () => loaderId,
      mainFrameHistoryEntryId: async () => historyEntryId,
      observeSources: async (id) => {
        setState(id, makeState(id, "https://other-origin.example.test/"));
        return makeMinimalObserveSources("https://other-origin.example.test/");
      },
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => "ok",
      evaluateExpression: async () => ((evalCalls += 1), { value: "ran" }),
    },
  });
  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(60), { op: "open", url: "https://start.example.test/" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  assert.deepEqual(await serveRequest(port, reqId(61), { op: "evaluate", tabRef: ref, expression: "1+1" }, 60_000, () => 0), { kind: "refused", reason: "unavailable" });
  assert.equal((await serveRequest(port, reqId(62), { op: "fill_secret", tabRef: ref, origin: "https://other-origin.example.test", value: "sec-1" }, 60_000, () => 0)).kind, "ok");
  loaderId = "L2"; historyEntryId = 99;
  assert.deepEqual(await serveRequest(port, reqId(63), { op: "evaluate", tabRef: ref, expression: "1+1" }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.equal(evalCalls, 0);
  ports.destroy();
});
