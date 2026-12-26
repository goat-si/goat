// Opus 5.5 R3 regression tests:
// - R3-P1-1: history-entry return (entry 4 -> 6 -> 4 with brand new loaderId L3) & bfcache restore (L1 -> L2 -> L1)
// - R3-P2-1: pre/post loaderId mismatch mid-fill sets failClosed until tab close
// - R3-P2-2: concurrent Promise.all([evaluate, fillCard]) serializes strictly per (threadKey, origin)
// - R3-P3-1: matchElementValue allows shipping/opinion/spinner while refusing pin/user_pin
// - R3-P3-2: mainFrameLoaderId / mainFrameHistoryEntryId retry once on transient CDP error
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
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
    tabId,
    webContentsId: 91,
    navStatus: { kind: "Success", url, title: "Checkout" },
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
    title: "Checkout",
    cookies: [],
  };
}

test("R3-P1-1: history('back') to entry 4 with new loaderId L3 and bfcache L1 restore re-engage fence for evaluate, screenshot, and matchElementValue", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let loaderId: string | null = "L1";
  let historyEntryId: number | null = 4;
  let evalCalls = 0;
  let captureCalls = 0;
  let matchCalls = 0;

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
        // Chromium restores history entry 4 with a brand-new loaderId L3!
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
      fillSecretField: async () => "ok",
      evaluateExpression: async () => {
        evalCalls += 1;
        return { value: "ok" };
      },
      captureRedactedPng: async () => {
        captureCalls += 1;
        return { png: pngWithSize(320, 240), width: 320, height: 240, mimeType: "image/png" };
      },
      matchElementValue: async () => {
        matchCalls += 1;
        return { matches: true };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(1), { op: "open", url: "https://shop.example.test/pay" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // Fill card & OTP on entry 4 (loaderId L1)
  assert.equal(
    (await serveRequest(port, reqId(2), { op: "fill_card", tabRef: ref, origin: "https://shop.example.test", number: "4242424242424242", cvc: "987" }, 60_000, () => 0)).kind,
    "ok",
  );
  assert.equal(
    (await serveRequest(port, reqId(3), { op: "fill_secret", tabRef: ref, origin: "https://shop.example.test", kind: "one_time_code", target: { kind: "ref", elementRef: { backendNodeId: 44 } }, value: "654321" }, 60_000, () => 0)).kind,
    "ok",
  );

  // Navigate to genuinely different page: entry 6, loaderId L2 -> fence lifts while away!
  loaderId = "L2";
  historyEntryId = 6;
  setState(ref.tabId, makeState(ref.tabId, "https://shop.example.test/receipt"));
  assert.equal((await serveRequest(port, reqId(4), { op: "screenshot", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.equal(captureCalls, 1);

  // history("back") returns to entry 4 with brand new loaderId L3 -> fence MUST re-engage!
  assert.equal((await serveRequest(port, reqId(5), { op: "history", tabRef: ref, direction: "back" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(
    await serveRequest(port, reqId(6), { op: "evaluate", tabRef: ref, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(7), { op: "screenshot", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } },
  );
  const matchBlocked = await port.matchElementValue!(ref, 44, "654321");
  assert.equal("kind" in matchBlocked && matchBlocked.reason, "redaction_refused");
  assert.equal(evalCalls, 0);
  assert.equal(captureCalls, 1);
  assert.equal(matchCalls, 0);

  // bfcache restore: L1 comes back even with a different historyEntryId (e.g. 9) -> fence STILL holds!
  loaderId = "L1";
  historyEntryId = 9;
  assert.deepEqual(
    await serveRequest(port, reqId(8), { op: "evaluate", tabRef: ref, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // guest_replaced clears loaderIds but preserves historyEntryIds (returning to entry 4 stays fenced!)
  loaderId = "L4";
  historyEntryId = 4;
  setState(ref.tabId, makeState(ref.tabId, "https://shop.example.test/pay", { webContentsId: 502 }));
  const ref2 = { ...ref, generation: 2 };
  assert.deepEqual(
    await serveRequest(port, reqId(9), { op: "evaluate", tabRef: ref2, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  ports.destroy();
});

test("R3-P2-1: loaderId changing mid-fill sets failClosed until tab closes", async () => {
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
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async () => loaderId,
      mainFrameHistoryEntryId: async () => 1,
      observeSources: async () => makeMinimalObserveSources("https://mid.example.test/"),
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => {
        // Simulate main-frame navigation racing mid-fill: preDoc was L1, postDoc is L2!
        loaderId = "L2";
        return "ok";
      },
      evaluateExpression: async () => ({ value: "should-not-run" }),
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(20), { op: "open", url: "https://mid.example.test/" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  assert.equal(
    (await serveRequest(port, reqId(21), { op: "fill_secret", tabRef: ref, origin: "https://mid.example.test", value: "sec-mid" }, 60_000, () => 0)).kind,
    "ok",
  );
  // Even on L2 and later L3, failClosed keeps evaluate refused until tab closes!
  assert.deepEqual(
    await serveRequest(port, reqId(22), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  loaderId = "L3";
  assert.deepEqual(
    await serveRequest(port, reqId(23), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  ports.destroy();
});

test("R3-P2-2: concurrent Promise.all([evaluate, fillCard]) serializes strictly per (threadKey, origin) so never both succeed", async () => {
  const runRace = async (order: "eval-first" | "fill-first") => {
    const states = new Map<string, DesktopPreviewTabState>();
    const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
    const ports = createAutomationPorts({
      epoch: EPOCH,
      newTabId: () => `race-${order}`,
      renderer: {
        open: ({ threadKey, tabId, url }) => {
          const rt = runtimeTabIdFor(threadKey, tabId)!;
          queueMicrotask(() => {
            const st = makeState(rt, url);
            states.set(rt, st);
            for (const l of [...subs]) l(rt, st);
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
        mainFrameLoaderId: async () => "L-race-1",
        mainFrameHistoryEntryId: async () => 10,
        observeSources: async () => makeMinimalObserveSources("https://race.example.test/pay"),
        cdp: async () => readyCdpStub(),
        evaluateExpression: async () => {
          await new Promise((r) => setTimeout(r, 15));
          return { value: "hook" };
        },
        fillCardFields: async () => {
          await new Promise((r) => setTimeout(r, 15));
          return { delivery: "complete", filledFields: ["number"] };
        },
      },
    });
    const port = ports.portFor(THREAD);
    const open = await serveRequest(port, reqId(30), { op: "open", url: "https://race.example.test/pay" }, 60_000, () => 0);
    assert.equal(open.kind, "ok");
    const ref = open.tabRef!;
    const evalCall = () => port.evaluate(reqId(31), ref, "window.__hook = 1");
    const fillCall = () => port.fillCard!(reqId(32), ref, { origin: "https://race.example.test" }, { number: "4242424242424242" });
    const [first, second] = order === "eval-first" ? await Promise.all([evalCall(), fillCall()]) : await Promise.all([fillCall(), evalCall()]);
    assert.equal(first.receipt.kind, "dispatched", `${order}: first op succeeds`);
    assert.equal(second.receipt.kind, "refused", `${order}: second op refused`);
    assert.equal(second.receipt.reason, "redaction_refused", `${order}: second op refused redaction_refused`);
    ports.destroy();
  };

  await runRace("eval-first");
  await runRace("fill-first");
});

test("R3-P3-1 & R3-P3-2: matchElementValue allows shipping/opinion/spinner, refuses pin/user_pin, and loaderId/historyEntryId retry once on transient failure", async () => {
  let activeEl: Record<string, unknown> = {};
  let frameTreeAttempts = 0;
  let historyAttempts = 0;
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method, params = {}) => {
      if (method === "Page.getFrameTree") {
        frameTreeAttempts += 1;
        if (frameTreeAttempts === 1) throw new Error("transient CDP error");
        return { frameTree: { frame: { loaderId: "L-retried" } } };
      }
      if (method === "Page.getNavigationHistory") {
        historyAttempts += 1;
        if (historyAttempts === 1) throw new Error("transient CDP error");
        return { currentIndex: 1, entries: [{ id: 3 }, { id: 7 }] };
      }
      if (method === "DOM.resolveNode") return { object: { objectId: "obj-1" } };
      if (method === "Runtime.callFunctionOn") {
        const fn = new Function(`return (${String(params["functionDeclaration"])});`)() as (
          this: unknown,
          ...args: unknown[]
        ) => unknown;
        const args = ((params["arguments"] as Array<{ value: unknown }>) ?? []).map((a) => a.value);
        return { result: { value: fn.apply(activeEl, args) } };
      }
      return {};
    },
  }));

  // R3-P3-2: transient failure retries once and succeeds!
  assert.equal(await helpers.mainFrameLoaderId("t1"), "L-retried");
  assert.equal(frameTreeAttempts, 2);
  assert.equal(await helpers.mainFrameHistoryEntryId("t1"), 7);
  assert.equal(historyAttempts, 2);

  // R3-P3-1: shipping, opinion, spinner are allowed; pin and user_pin are refused!
  const mkInput = (name: string) => ({
    tagName: "INPUT",
    type: "text",
    name,
    id: "",
    placeholder: "",
    value: "val-1",
    getAttribute: () => null,
  });
  for (const okName of ["shipping", "opinion", "spinner"]) {
    activeEl = mkInput(okName);
    assert.deepEqual(await helpers.matchElementValue("t1", 10, "val-1"), { matches: true }, okName);
  }
  for (const badName of ["pin", "user_pin", "atm-pin", "pinCode", "userPin", "newPIN"]) {
    activeEl = mkInput(badName);
    assert.equal(await helpers.matchElementValue("t1", 10, "val-1"), "redaction_refused", badName);
  }
});

test("R4-P1-1: same-doc history entry (L1, e4 -> L1, e5 -> L2, e6 -> L3, e5) re-engages fence via pre-unload learnCurrentDoc and Page.navigatedWithinDocument", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const cdpEvents = new Set<(method: string, params: unknown) => void>();
  let loaderId = "L1";
  let historyEntryId = 4;
  let evalCalls = 0;
  let captureCalls = 0;
  let matchCalls = 0;

  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "samedoc-tab",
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
        if (url.includes("#x")) {
          // Same-document fragment navigation: loaderId stays L1, historyEntryId advances to 5!
          historyEntryId = 5;
          setState(id, makeState(id, url));
        } else if (url.includes("#y")) {
          // Same-document fragment navigation on a restored document (R5-P1-1): loaderId stays L3, historyEntryId -> 9!
          historyEntryId = 9;
          setState(id, makeState(id, url));
        } else if (url.includes("/other2")) {
          loaderId = "L5";
          historyEntryId = 10;
          setState(id, makeState(id, url));
        } else {
          // Cross-document navigation: loaderId changes to L2, historyEntryId advances to 6!
          loaderId = "L2";
          historyEntryId = 6;
          setState(id, makeState(id, url));
        }
      },
      goBack: async (id) => {
        if (historyEntryId === 10) {
          // Back from /other2 to restored same-doc entry 9 with brand-new loaderId L6!
          loaderId = "L6";
          historyEntryId = 9;
          setState(id, makeState(id, "https://shop.example.test/pay#y"));
        } else {
          // Returning to entry 5 with brand-new loaderId L3!
          loaderId = "L3";
          historyEntryId = 5;
          setState(id, makeState(id, "https://shop.example.test/pay#x"));
        }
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
      evaluateExpression: async () => {
        evalCalls += 1;
        return { value: "ok" };
      },
      captureRedactedPng: async () => {
        captureCalls += 1;
        return { png: pngWithSize(320, 240), width: 320, height: 240, mimeType: "image/png" };
      },
      matchElementValue: async () => {
        matchCalls += 1;
        return { matches: true };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(40), { op: "open", url: "https://shop.example.test/pay" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  // Prime CDP listener (Page.navigatedWithinDocument)
  await serveRequest(port, reqId(41), { op: "logs", tabRef: ref, since: 0 }, 60_000, () => 0);

  // Fill card at (L1, e4)
  assert.equal(
    (await serveRequest(port, reqId(42), { op: "fill_card", tabRef: ref, origin: "https://shop.example.test", target: { kind: "ref", elementRef: { backendNodeId: 70 } }, number: "4242424242424242", cvc: "987" }, 60_000, () => 0)).kind,
    "ok",
  );

  // Same-doc pushState via CDP event (L1, e55) -> learned immediately by onSameDocumentNavigation
  historyEntryId = 55;
  for (const l of cdpEvents) l("Page.navigatedWithinDocument", { url: "https://shop.example.test/pay?step=2" });
  await new Promise((r) => setImmediate(r));

  // Same-doc fragment nav via port.navigate(url + "#x") -> (L1, e5), then navigate away -> (L2, e6)
  assert.equal((await serveRequest(port, reqId(43), { op: "navigate", tabRef: ref, url: "https://shop.example.test/pay#x" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(44), { op: "navigate", tabRef: ref, url: "https://shop.example.test/other" }, 60_000, () => 0)).kind, "ok");

  // On genuinely different (L2, e6), screenshot works (fence lifts while away)
  assert.equal((await serveRequest(port, reqId(45), { op: "screenshot", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.equal(captureCalls, 1);

  // Back to (L3, e5) -> MUST re-engage fence for evaluate, screenshot, AND matchElementValue!
  assert.equal((await serveRequest(port, reqId(46), { op: "history", tabRef: ref, direction: "back" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(
    await serveRequest(port, reqId(47), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(48), { op: "screenshot", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } },
  );
  const matchBlocked = await port.matchElementValue!(ref, 70, "987");
  assert.equal("kind" in matchBlocked && matchBlocked.reason, "redaction_refused");

  // R5-P1-1: same-doc fragment nav AFTER restore to (L3, e5) -> (L3, e9) MUST stay fenced!
  assert.equal((await serveRequest(port, reqId(50), { op: "navigate", tabRef: ref, url: "https://shop.example.test/pay#y" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(
    await serveRequest(port, reqId(51), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(52), { op: "screenshot", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } },
  );
  // Leaving (L3, e9) to /other2 lifts fence; going back to (L6, e9) re-engages fence!
  assert.equal((await serveRequest(port, reqId(53), { op: "navigate", tabRef: ref, url: "https://shop.example.test/other2" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(54), { op: "screenshot", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.equal(captureCalls, 2);
  assert.equal((await serveRequest(port, reqId(55), { op: "history", tabRef: ref, direction: "back" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(
    await serveRequest(port, reqId(56), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // Returning to CDP-learned pushState entry (L4, e55) ALSO stays fenced!
  loaderId = "L4";
  historyEntryId = 55;
  assert.deepEqual(
    await serveRequest(port, reqId(49), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.equal(evalCalls, 0);
  assert.equal(captureCalls, 2);
  assert.equal(matchCalls, 0);
  ports.destroy();
});

test("R5-P1-1 & R5-P2-1: restored doc without intervening evaluate stays fenced across same-doc nav and Page.frameNavigated, and transient read error during learning does not permanently failClosed", async () => {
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
        if (url.includes("#y")) {
          historyEntryId = 9;
          setState(id, makeState(id, url));
        } else {
          loaderId = "L2";
          historyEntryId = 6;
          setState(id, makeState(id, url));
        }
      },
      goBack: async (id) => {
        loaderId = "L3";
        historyEntryId = 4;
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
      evaluateExpression: async () => {
        evalCalls += 1;
        return { value: "ok" };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(70), { op: "open", url: "https://shop.example.test/pay" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;
  await serveRequest(port, reqId(71), { op: "logs", tabRef: ref, since: 0 }, 60_000, () => 0);

  // Fill card on (L1, e4), navigate away to /other (L2, e6), go back to (L3, e4),
  // then IMMEDIATELY navigate to /pay#y (L3, e9) WITHOUT calling evaluate in between!
  assert.equal(
    (await serveRequest(port, reqId(72), { op: "fill_card", tabRef: ref, origin: "https://shop.example.test", target: { kind: "ref", elementRef: { backendNodeId: 70 } }, number: "4242424242424242", cvc: "987" }, 60_000, () => 0)).kind,
    "ok",
  );
  assert.equal((await serveRequest(port, reqId(73), { op: "navigate", tabRef: ref, url: "https://shop.example.test/other" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(74), { op: "history", tabRef: ref, direction: "back" }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(75), { op: "navigate", tabRef: ref, url: "https://shop.example.test/pay#y" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(
    await serveRequest(port, reqId(76), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // Page-driven restore via Page.frameNavigated (L7, e4) -> Page.navigatedWithinDocument (L7, e11) stays fenced!
  loaderId = "L7";
  historyEntryId = 4;
  for (const l of cdpEvents) l("Page.frameNavigated", { frame: { id: "main", loaderId: "L7" } });
  await new Promise((r) => setImmediate(r));
  historyEntryId = 11;
  for (const l of cdpEvents) l("Page.navigatedWithinDocument", { url: "https://shop.example.test/pay#z" });
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(
    await serveRequest(port, reqId(77), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );

  // R5-P2-1: transient CDP outage during learning on URL change does NOT permanently set failClosed.
  loaderId = null;
  historyEntryId = null;
  setState(ref.tabId, makeState(ref.tabId, "https://shop.example.test/transient"));
  await new Promise((r) => setImmediate(r));
  // While CDP is unreadable, evaluate fails closed temporarily
  assert.deepEqual(
    await serveRequest(port, reqId(78), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  // Once CDP recovers on a clean different document (L8, e20), evaluate works again!
  loaderId = "L8";
  historyEntryId = 20;
  assert.equal(
    (await serveRequest(port, reqId(79), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0)).kind,
    "ok",
  );
  assert.equal(evalCalls, 1);
  // Returning to fenced entry (L9, e4) STILL re-engages the fence!
  loaderId = "L9";
  historyEntryId = 4;
  assert.deepEqual(
    await serveRequest(port, reqId(80), { op: "evaluate", tabRef: ref, expression: "1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.equal(evalCalls, 1);
  ports.destroy();
});

test("R4-P2-1 & R4-P3-2: origin drift inside evaluate gate refuses unavailable pre-dispatch, and null historyEntryId when wired sets failClosed", async () => {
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
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async () => loaderId,
      mainFrameHistoryEntryId: async () => historyEntryId,
      observeSources: async (id) => {
        // Simulate tab navigating to a different origin while refreshSecrets awaits!
        setState(id, makeState(id, "https://other-origin.example.test/"));
        return makeMinimalObserveSources("https://other-origin.example.test/");
      },
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => "ok",
      evaluateExpression: async () => {
        evalCalls += 1;
        return { value: "ran" };
      },
    },
  });

  const port = ports.portFor(THREAD);
  const open = await serveRequest(port, reqId(60), { op: "open", url: "https://start.example.test/" }, 60_000, () => 0);
  assert.equal(open.kind, "ok");
  const ref = open.tabRef!;

  // R4-P2-1: origin drifts from start.example.test -> other-origin.example.test during refreshSecrets -> refused unavailable, zero JS executed!
  const drifted = await serveRequest(port, reqId(61), { op: "evaluate", tabRef: ref, expression: "1+1" }, 60_000, () => 0);
  assert.deepEqual(drifted, { kind: "refused", reason: "unavailable" });
  assert.equal(evalCalls, 0);

  // R4-P3-2: mainFrameHistoryEntryId is wired but returns null at fill time -> failClosed: true!
  assert.equal(
    (await serveRequest(port, reqId(62), { op: "fill_secret", tabRef: ref, origin: "https://other-origin.example.test", value: "sec-1" }, 60_000, () => 0)).kind,
    "ok",
  );
  loaderId = "L2";
  historyEntryId = 99;
  assert.deepEqual(
    await serveRequest(port, reqId(63), { op: "evaluate", tabRef: ref, expression: "1+1" }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  assert.equal(evalCalls, 0);
  ports.destroy();
});
