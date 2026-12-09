// End-to-end regression tests for BD-207, BD-208, BD-209, BD-215, and multi-point drag
// across GuestInput + TabLife + AutomationPorts + ScreenTabOps.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createBrowserJavaScriptDialogs } from "../preview/BrowserJavaScriptDialogs.ts";
import { HUMAN_INPUT_CHANNEL } from "../preview/GuestProtocol.ts";
import { AGENT_INPUT_RELEASE_GRACE_MS, createGuestInput, HUMAN_INPUT_IDLE_MS, HUMAN_TYPING_IDLE_MS } from "../preview/Input.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef, type AutomationEvent } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-w1";
const reqId = (n: number) => `${EPOCH}.w1:${n}`;

function makeBaseState(tabId: string, webContentsId: number, url: string): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId,
    navStatus: { kind: "Success", url, title: "Test Page" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "2026-12-06T00:00:00.000Z",
  };
}

test("BD-208 & BD-207: agent click + insertText never self-locks via HUMAN_INPUT_CHANNEL, focus emulation toggles with lease, and incidental human gesture recovers after 750ms", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const input = createGuestInput({ port: kit.port, store });
  const guest = makeListenedWebContents(501);
  kit.setFromId(() => guest.webContents);

  let runtimeTabId = "";
  let detachInput: () => void = () => undefined;
  const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-bd208",
    renderer: {
      open({ threadKey, tabId, url }) {
        runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(runtimeTabId, 501, url);
        store.set(runtimeTabId, initial);
        detachInput = input.attach(runtimeTabId, guest.webContents as unknown as Electron.WebContents);
        store.emitIfCurrent(runtimeTabId, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      withAgentInputInjection: (id, run, opts) => input.withAgentInputInjection(id, run, opts),
      isIncidentalHumanInput: (id) => input.isIncidentalHumanInput(id),
      isExplicitHumanTakeover: (id) => input.isExplicitHumanTakeover(id),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "NAVER",
        snapshot: { documents: [], strings: [] },
        ax: [],
        frameTree: { frame: { id: "root", url: "https://www.naver.com/" } },
        cookies: [],
      }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          cdpCalls.push({ method, params });
          // Reproduce BD-208: CDP mousePressed triggers trusted pointerdown -> guestPreload emits HUMAN_INPUT_CHANNEL
          // both synchronously in-flight and asynchronously 15ms after CDP resolves.
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mousePressed") {
            const x = Number(params["x"]);
            const y = Number(params["y"]);
            const handler = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
            handler?.({} as never, { kind: "pointer", x, y, button: 0 } as never);
            queueMicrotask(() => {
              kit.clock.advance(15);
              handler?.({} as never, { kind: "pointer", x, y, button: 0 } as never);
            });
          }
          if (method === "DOM.getContentQuads") {
            return { quads: [[100, 50, 200, 50, 200, 80, 100, 80]] };
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const ref = (await port.openAgentTab({ requestId: reqId(1), url: "https://www.naver.com/" })) as AgentTabRef;

  // type_text with target: clickAt -> mousePressed -> HUMAN_INPUT_CHANNEL -> Input.insertText must NOT self-lock!
  const typed = await serveExtendedTabOp({
    port,
    op: "type_text",
    id: reqId(2),
    tabRef: ref,
    request: { op: "type_text", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 17 } }, text: "경복궁 관람시간" },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(typed.kind, "ok", "type_text with target must not fail with unknown_outcome or user_in_control");
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(store.get().get(runtimeTabId)?.controller, "none");
  assert.ok(cdpCalls.some((c) => c.method === "Input.insertText" && c.params["text"] === "경복궁 관람시간"));
  assert.ok(
    cdpCalls.some((c) => c.method === "Emulation.setFocusEmulationEnabled" && c.params["enabled"] === true),
    "lease acquire must enable focus emulation",
  );
  assert.ok(
    cdpCalls.some((c) => c.method === "Emulation.setFocusEmulationEnabled" && c.params["enabled"] === false),
    "lease end must disable focus emulation",
  );

  // Real incidental single stray click AFTER grace window pauses agent temporarily, then auto-recovers after 750ms idle.
  kit.clock.advance(AGENT_INPUT_RELEASE_GRACE_MS + 10);
  const humanInput = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
  assert.ok(humanInput);
  const beforeClickGen = ((await port.tabStatus(ref)) as { surfaceGeneration?: number }).surfaceGeneration ?? 0;
  humanInput({} as never, { kind: "pointer", x: 400, y: 300, button: 0 } as never);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((await port.tabStatus(ref) as { reason?: string }).reason, "user_in_control");

  kit.clock.advance(HUMAN_INPUT_IDLE_MS);
  await new Promise((resolve) => setImmediate(resolve));
  const recovered = await port.tabStatus(ref);
  assert.equal("kind" in recovered, false, "single isolated stray click must auto-recover to agent control after 750ms");
  assert.ok(events.some((e) => e.kind === "state" && e.controller === "agent" && e.reset === "returned"));
  assert.equal(
    (recovered as { surfaceGeneration?: number }).surfaceGeneration,
    beforeClickGen + 1,
    "BR-RESUME-01: incidental return must bump surfaceGeneration to invalidate pre-human refs",
  );

  // BR-RESUME-01: After incidental return, mutating action is refused until a fresh observe() runs!
  const blockedMutation = await port.navigate(reqId(30), ref, "https://www.naver.com/next");
  assert.equal(blockedMutation.kind, "refused");
  assert.equal(blockedMutation.reason, "stale_generation");
  const observedAfterClick = await port.observe(ref);
  assert.equal("kind" in observedAfterClick, false, "fresh observe() must clear post-human mutation guard");
  const allowedMutation = await port.navigate(reqId(31), ref, "https://www.naver.com/next");
  assert.equal(allowedMutation.kind, "dispatched");

  // BR-COOP-01: Keyboard typing uses 3000ms idle window (stays human past 750ms/1250ms, then auto-resumes after 3000ms).
  humanInput({} as never, { kind: "pointer", x: 410, y: 310, button: 0 } as never);
  kit.clock.advance(300);
  humanInput({} as never, { kind: "key", key: "1", code: "Digit1" } as never);
  kit.clock.advance(HUMAN_INPUT_IDLE_MS + 500);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(
    (await port.tabStatus(ref) as { reason?: string }).reason,
    "user_in_control",
    "keyboard typing must stay human past 750ms/1250ms idle",
  );

  kit.clock.advance(HUMAN_TYPING_IDLE_MS);
  await new Promise((resolve) => setImmediate(resolve));
  const resumedAfterTyping = await port.tabStatus(ref);
  assert.equal("kind" in resumedAfterTyping, false, "ordinary typing must collaboratively auto-resume after 3000ms idle");
  await port.observe(ref);

  // BR-COOP-01: Direct IME composition also uses 3000ms idle window and auto-resumes cleanly.
  humanInput({} as never, { kind: "composition" } as never);
  kit.clock.advance(HUMAN_INPUT_IDLE_MS + 500);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(
    (await port.tabStatus(ref) as { reason?: string }).reason,
    "user_in_control",
    "IME composition must stay human past 750ms/1250ms idle",
  );
  kit.clock.advance(HUMAN_TYPING_IDLE_MS);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal("kind" in (await port.tabStatus(ref)), false, "IME composition must collaboratively auto-resume after 3000ms idle");

  // BR-PAUSE-02: Explicit Take over stays sticky past 3000ms AND blocks claimTab until explicit release!
  input.setExplicitHumanTakeover(runtimeTabId, true);
  await new Promise((resolve) => setImmediate(resolve));
  kit.clock.advance(HUMAN_TYPING_IDLE_MS * 3);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((await port.tabStatus(ref) as { reason?: string }).reason, "user_in_control");
  const refusedClaim = await port.claimTab(reqId(3), ref);
  assert.equal(refusedClaim.receipt.kind, "refused");
  assert.equal(refusedClaim.receipt.reason, "user_in_control");

  // Explicit Hand back / release allows claimTab to restore agent control cleanly.
  input.setExplicitHumanTakeover(runtimeTabId, false);
  await new Promise((resolve) => setImmediate(resolve));
  const claimed = await port.claimTab(reqId(4), ref);
  assert.equal(claimed.claimed, true);

  detachInput();
  ports.destroy();
});

test("BD-209: AutomationPorts surfaces masked ObservedDialog from intercepted -run-dialog and resolves prompt via Page.handleJavaScriptDialog", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const dialogs = createBrowserJavaScriptDialogs({ now: () => kit.port.now() });
  const guest = makeListenedWebContents(601);
  const rawListeners = new Map<string, (...args: unknown[]) => void>();
  const origOn = guest.webContents.on;
  const origOff = guest.webContents.off;
  Object.assign(guest.webContents, {
    removeAllListeners: () => undefined,
    on: (event: string, fn: (...args: unknown[]) => void) => {
      rawListeners.set(event, fn);
      return origOn.call(guest.webContents, event, fn);
    },
    off: (event: string, fn: (...args: unknown[]) => void) => {
      if (rawListeners.get(event) === fn) rawListeners.delete(event);
      return origOff.call(guest.webContents, event, fn);
    },
  });
  dialogs.install(guest.webContents as unknown as Electron.WebContents);

  let runtimeTabId = "";
  const cdpSent: string[] = [];
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-bd209",
    renderer: {
      open({ threadKey, tabId, url }) {
        runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(runtimeTabId, 601, url);
        store.set(runtimeTabId, initial);
        store.emitIfCurrent(runtimeTabId, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      answerJavaScriptDialog: (id, ans) => {
        const wcId = store.get().get(id)?.webContentsId;
        return wcId != null ? dialogs.answer(wcId, ans) : false;
      },
      hasOpenDialog: (id) => {
        const wcId = store.get().get(id)?.webContentsId;
        return wcId != null ? dialogs.hasOpen(wcId) : false;
      },
      observedDialog: (id) => {
        const wcId = store.get().get(id)?.webContentsId;
        return wcId != null ? dialogs.observedDialog(wcId) : null;
      },
      readCookies: async () => [{ name: "sid", value: "top-secret-token-987654", httpOnly: true }],
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "Dialog Page",
        frameTree: { frame: { id: "F1", url: "https://blog.naver.com/post" } },
        snapshot: { documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }], strings: ["https://blog.naver.com/post", "F1"] },
        ax: [],
        cookies: [{ name: "sid", value: "top-secret-token-987654" }],
      }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method) => {
          cdpSent.push(method);
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(10), url: "https://blog.naver.com/post" })) as AgentTabRef;
  const runDialog = rawListeners.get("-run-dialog");
  assert.ok(runDialog);

  // Held prompt containing a secret cookie value -> observe() masks it and actionProbe reports dialogOpen: true.
  const promptResult: Array<[boolean, string]> = [];
  runDialog(
    { dialogType: "prompt", messageText: "Confirm top-secret-token-987654?", defaultPromptText: "" },
    (ok: boolean, text: string) => promptResult.push([ok, text]),
  );

  const obs = await port.observe(ref);
  assert.equal("kind" in obs, false);
  if (!("kind" in obs)) {
    assert.equal(obs.dialog?.type, "prompt");
    assert.ok(!obs.dialog?.message.includes("top-secret-token-987654"), "ObservedDialog message must be masked");
  }

  const probeBefore = await port.actionProbe?.(ref, { readDialog: true });
  assert.equal(probeBefore && !("kind" in probeBefore) ? probeBefore.dialogOpen : undefined, true);

  // tab.dialog() answers the intercepted -run-dialog directly without falling through to CDP Page.handleJavaScriptDialog.
  const handled = await serveExtendedTabOp({
    port,
    op: "dialog",
    id: reqId(11),
    tabRef: ref,
    request: { op: "dialog", tabRef: ref, accept: true, promptText: "confirmed" },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(handled.kind, "ok");
  assert.deepEqual(promptResult, [[true, "confirmed"]]);
  assert.equal(cdpSent.includes("Page.handleJavaScriptDialog"), false);
  const probeAfter = await port.actionProbe?.(ref, { readDialog: true });
  assert.equal(probeAfter && !("kind" in probeAfter) ? probeAfter.dialogOpen : undefined, false);

  ports.destroy();
});

test("BD-207 press_key target focus, BD-215 scroll coords & timeout/0px fallback, and multi-point/path drag", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const fallbackScrolls: Array<{ x: number; y: number; deltaX: number; deltaY: number }> = [];
  let hangWheel = false;
  let scrollY = 0;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-ops",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(id, 701, url);
        store.set(id, initial);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      scrollByAt: async (_id, input) => {
        fallbackScrolls.push(input);
        scrollY += input.deltaY;
        return "ok";
      },
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          cdpCalls.push({ method, params });
          if (method === "DOM.getContentQuads") return { quads: [[50, 40, 250, 40, 250, 80, 50, 80]] };
          if (method === "Page.getLayoutMetrics") {
            return { cssLayoutViewport: { pageX: 0, pageY: scrollY, clientWidth: 1000, clientHeight: 800 } };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseWheel" && hangWheel) {
            // Simulate hung Chromium compositor ack on hidden <webview>.
            return await new Promise(() => undefined);
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(20), url: "https://www.naver.com/" })) as AgentTabRef;

  // 1. BD-207: press_key honors request.target (clicks target to focus first) and sends nativeVirtualKeyCode + "\r".
  cdpCalls.length = 0;
  const pressRes = await serveExtendedTabOp({
    port,
    op: "press_key",
    id: reqId(21),
    tabRef: ref,
    request: { op: "press_key", tabRef: ref, key: "Enter", target: { kind: "ref", elementRef: { backendNodeId: 17 } } },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(pressRes.kind, "ok");
  const clickIdx = cdpCalls.findIndex((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mousePressed");
  const keyIdx = cdpCalls.findIndex((c) => c.method === "Input.dispatchKeyEvent" && c.params["type"] === "keyDown");
  assert.ok(clickIdx >= 0 && keyIdx > clickIdx, "press_key with target must focus target before keyDown");
  assert.equal(cdpCalls[keyIdx]?.params["nativeVirtualKeyCode"], 13);
  assert.equal(cdpCalls[keyIdx]?.params["text"], "\r");

  // 2. BD-215: coordinate-targeted scroll ({ x: 450, y: 770, deltaY: 320 }) + 0px movement fallback.
  cdpCalls.length = 0;
  fallbackScrolls.length = 0;
  const scrollCoords = await serveExtendedTabOp({
    port,
    op: "scroll",
    id: reqId(22),
    tabRef: ref,
    request: { op: "scroll", tabRef: ref, x: 450, y: 770, deltaY: 320, deltaX: 0 },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(scrollCoords.kind, "ok");
  assert.ok(
    cdpCalls.some((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseWheel" && c.params["x"] === 450 && c.params["y"] === 770),
    "mouseWheel must target explicit (450, 770)",
  );
  assert.deepEqual(fallbackScrolls, [{ x: 450, y: 770, deltaX: 0, deltaY: 320 }], "0px wheel scroll triggers scrollBy fallback at (450, 770)");

  // 3. BD-215: hung mouseWheel times out cleanly (bounded by deadline/1500ms) and falls back to scrollBy.
  hangWheel = true;
  fallbackScrolls.length = 0;
  const hungScroll = await serveExtendedTabOp({
    port,
    op: "scroll",
    id: reqId(23),
    tabRef: ref,
    request: { op: "scroll", tabRef: ref, x: 450, y: 770, deltaY: 200 },
    deadline: 120,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  hangWheel = false;
  assert.equal(hungScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [{ x: 450, y: 770, deltaX: 0, deltaY: 200 }]);

  // 4. Multi-point interpolated drag (>= 8 steps for 120px span).
  cdpCalls.length = 0;
  const dragInterp = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(24),
    tabRef: ref,
    request: { op: "drag", tabRef: ref, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 130, y: 10 } } },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(dragInterp.kind, "ok");
  const dragMoves = cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseMoved" && c.params["buttons"] === 1);
  assert.ok(dragMoves.length >= 10, `expected >=10 interpolated drag steps for 120px span, got ${dragMoves.length}`);

  // 5. Explicit 9-point path drag (Excalidraw / canvas / DnD).
  cdpCalls.length = 0;
  const pathPoints = Array.from({ length: 9 }, (_, i) => ({ x: 20 + i * 15, y: 40 + (i % 2) * 10 }));
  const dragPath = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(25),
    tabRef: ref,
    request: { op: "drag", tabRef: ref, path: pathPoints },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(dragPath.kind, "ok");
  const pathMoves = cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseMoved" && c.params["buttons"] === 1);
  assert.equal(pathMoves.length, 8, "9-point path emits 8 intermediate/final held mouseMoved steps");
  const release = cdpCalls.find((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseReleased");
  assert.deepEqual([release?.params["x"], release?.params["y"]], [140, 40]);

  // 6. HTML5 draggable drag (when Input.dragIntercepted does not fire) sends buttons: 1 on mousePressed
  // and dispatches ONE single page-side synthetic HTML5 drag script (dragstart -> dragenter -> dragover
  // -> drop -> dragend) with ZERO double-drop Input.dispatchDragEvent calls.
  cdpCalls.length = 0;
  const html5Drag = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(26),
    tabRef: ref,
    request: {
      op: "drag",
      tabRef: ref,
      from: { kind: "point", point: { x: 20, y: 20 } },
      to: { kind: "point", point: { x: 200, y: 20 } },
      html5: true,
      dragText: "Card A",
    },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(html5Drag.kind, "ok");
  const pressedCall = cdpCalls.find(
    (c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mousePressed",
  );
  assert.equal(pressedCall?.params["buttons"], 1, "mousePressed must include buttons: 1 for Chromium drag interception");
  assert.equal(
    cdpCalls.filter((c) => c.method === "Input.dispatchDragEvent").length,
    0,
    "synthetic HTML5 drag fallback must replace Input.dispatchDragEvent with zero double-drop",
  );
  const evalDragCalls = cdpCalls.filter((c) => c.method === "Runtime.evaluate");
  assert.equal(evalDragCalls.length, 1, "expected exactly one page-side synthetic HTML5 drag script");
  const dragExpr = String(evalDragCalls[0]?.params["expression"] ?? "");
  assert.match(dragExpr, /dragstart/);
  assert.match(dragExpr, /dragenter/);
  assert.match(dragExpr, /dragover/);
  assert.match(dragExpr, /drop/);
  assert.match(dragExpr, /dragend/);
  assert.match(dragExpr, /text\/uri-list/);
  assert.match(dragExpr, /n\.matches/);
  assert.ok(!dragExpr.includes("innerHTML"), "synthetic drag script must never read innerHTML");

  ports.destroy();
});

test("HTML5 drag: slow/failing probeDraggable never poisons unknown-effect latch, and dispatchDragEvent failure propagates as unknown", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let failDragEvent = false;
  let probeCalls = 0;
  let evaluateCalls = 0;
  let probeReturn: { readonly draggable: boolean; readonly text: string } | "unavailable" = "unavailable";

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-h5-guard",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(id, 709, url);
        store.set(id, initial);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      evaluateExpression: async () => {
        evaluateCalls += 1;
        return "expired";
      },
      probeDraggableAtPoint: async () => {
        probeCalls += 1;
        return probeReturn;
      },
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method) => {
          if ((method === "Input.dispatchDragEvent" || method === "Runtime.evaluate") && failDragEvent) {
            throw new Error("drag dispatch lost channel");
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(40), url: "https://board.example.test/" })) as AgentTabRef;

  // 1. Slow/unavailable probeDraggable NEVER calls evaluateExpression and NEVER poisons pointer drag.
  const normalDrag = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(41),
    tabRef: ref,
    request: { op: "drag", tabRef: ref, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 110, y: 10 } } },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(normalDrag.kind, "ok", "pointer drag must succeed even when draggable probe returns unavailable");
  assert.equal(probeCalls, 1);
  assert.equal(evaluateCalls, 0, "draggable detection must NEVER invoke mutating port.evaluate");

  // 2. When draggable=true is detected and Input.dispatchDragEvent throws, outcome MUST propagate as unknown (never swallowed).
  probeReturn = { draggable: true, text: "Kanban Card" };
  failDragEvent = true;
  const failedDrag = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(42),
    tabRef: ref,
    request: { op: "drag", tabRef: ref, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 110, y: 10 } } },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(failedDrag.kind, "unknown", "failed Input.dispatchDragEvent must propagate as unknown, never ok");

  ports.destroy();
});

test("BR-UNKNOWN-01: per-tab unknown-effect latch blocks new mutating requestIds until observe() or actionProbe() read-back", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  let failNextNavigate = true;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-unknown",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(runtimeTabId, 777, url);
        store.set(runtimeTabId, initial);
        store.emitIfCurrent(runtimeTabId, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => {
        if (failNextNavigate) {
          failNextNavigate = false;
          throw new Error("lost channel mid-navigation");
        }
      },
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "After Nav",
        snapshot: { documents: [], strings: [] },
        ax: [],
        frameTree: { frame: { id: "root", url: "https://example.com/" } },
        cookies: [],
      }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async () => ({}),
      }),
    },
  });
  const port = ports.portFor(THREAD);
  const opened = await port.openAgentTab({ requestId: reqId(100), url: "https://example.com/" });
  assert.ok("tabId" in opened);
  const ref = opened as AgentTabRef;

  // 1. Mutating navigate throws -> settles as unknown AND latches the tab.
  const first = await port.navigate(reqId(101), ref, "https://example.com/submit");
  assert.equal(first.kind, "unknown");

  // 2. A brand-new requestId trying to replay a mutating action is refused before touching the page.
  const replay = await port.navigate(reqId(102), ref, "https://example.com/submit");
  assert.equal(replay.kind, "refused");
  assert.equal(replay.reason, "unavailable");

  // 3. Read-back via observe() succeeds and clears the unknown-effect latch.
  const observed = await port.observe(ref);
  assert.equal("kind" in observed, false);
  const afterObserve = await port.navigate(reqId(103), ref, "https://example.com/confirmed");
  assert.equal(afterObserve.kind, "dispatched");

  ports.destroy();
});

test("BD-209-R1: clicking a confirm()/prompt() trigger settles in <=1.5s with redacted pendingDialog and skips post-click DOM probe", async () => {
  const { createTabLife } = await import("../preview/TabLife.ts");
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents(811);
  const rawListeners = new Map<string, (...args: unknown[]) => void>();
  const origOn = guest.webContents.on;
  const origOff = guest.webContents.off;
  Object.assign(guest.webContents, {
    getType: () => "webview",
    isDestroyed: () => false,
    getURL: () => "https://dialog.example.test/checkout",
    getTitle: () => "Checkout",
    isCurrentlyAudible: () => false,
    isLoadingMainFrame: () => false,
    setZoomFactor: () => undefined,
    setAudioMuted: () => undefined,
    setIgnoreMenuShortcuts: () => undefined,
    setWindowOpenHandler: () => undefined,
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    removeAllListeners: () => undefined,
    on: (event: string, fn: (...args: unknown[]) => void) => {
      rawListeners.set(event, fn);
      return origOn.call(guest.webContents, event, fn);
    },
    off: (event: string, fn: (...args: unknown[]) => void) => {
      if (rawListeners.get(event) === fn) rawListeners.delete(event);
      return origOff.call(guest.webContents, event, fn);
    },
  });
  kit.setFromId((id) => (id === 811 ? (guest.webContents as unknown as Electron.WebContents) : undefined));

  let runtimeTabId = "";
  const life = createTabLife({
    port: kit.port,
    store,
    control: {
      attachGuestLifecycle: () => () => undefined,
      restoreControlSession: async () => undefined,
      detachControlSession: async () => undefined,
      leaveBusyPage: async () => undefined,
      resumeIfFrozen: async () => undefined,
      applyColorScheme: async () => undefined,
      openDevTools: async () => undefined,
      ensureControlSession: async () => undefined,
    } as never,
    input: { attach: () => () => undefined, syncMenuShortcuts: () => undefined } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => undefined,
      restoreRecordingCursor: () => undefined,
      withIdleSession: async (_id: string, fn: () => unknown) => fn(),
    } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === runtimeTabId,
  });

  const dialogCallbacks: Array<[boolean, string]> = [];
  let releaseBlockedClick: (() => void) | null = null;
  let probeElementCallsWhileDialogOpen = 0;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-bd209-r1",
    renderer: {
      open({ threadKey, tabId }) {
        runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        void life.createTab(runtimeTabId).then(() => life.registerWebview(runtimeTabId, 811));
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      answerJavaScriptDialog: (id, ans) => life.answerJavaScriptDialog(id, ans),
      hasOpenDialog: (id) => life.hasOpenDialog(id),
      observedDialog: (id) => life.observedDialog(id),
      waitForDialogOpen: (id) => (life as unknown as { waitForDialogOpen?: (t: string) => { promise: Promise<unknown>; cancel: () => void } }).waitForDialogOpen!(id) as never,
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "Checkout",
        frameTree: { frame: { id: "F1", url: "https://dialog.example.test/checkout" } },
        snapshot: { documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }], strings: ["https://dialog.example.test/checkout", "F1"] },
        ax: [],
        cookies: [{ name: "sid", value: "secret-dialog-token-777" }],
      }),
      probeElementState: async () => {
        if (life.hasOpenDialog(runtimeTabId)) {
          probeElementCallsWhileDialogOpen += 1;
          // Simulate Chromium hanging on DOM probe while modal confirm() pauses renderer JS.
          return await new Promise<never>(() => undefined);
        }
        return { exists: true, states: [] };
      },
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "DOM.getContentQuads") {
            return { quads: [[10, 10, 90, 10, 90, 40, 10, 40]] };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseReleased") {
            // Reproduce Chromium blocking mouseReleased until the confirm() dialog is answered!
            setTimeout(() => {
              const runDialog = rawListeners.get("-run-dialog");
              runDialog?.(
                { dialogType: "confirm", messageText: "Delete order secret-dialog-token-777?", defaultPromptText: "" },
                (ok: boolean, text: string) => {
                  dialogCallbacks.push([ok, text]);
                  releaseBlockedClick?.();
                },
              );
            }, 10);
            return await new Promise<Record<string, never>>((resolve) => {
              releaseBlockedClick = () => resolve({});
            });
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(200), url: "https://dialog.example.test/checkout" })) as AgentTabRef;
  // Seed cookie secret into DeliverySession before click.
  const preObs = await port.observe(ref);
  assert.equal("kind" in preObs, false);

  const startedAt = Date.now();
  const raced = await Promise.race([
    serveExtendedTabOp({
      port,
      op: "click",
      id: reqId(201),
      tabRef: ref,
      request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 42 } } },
      deadline: 60_000,
      now: () => 0,
      maxReplyBytes: 65_536,
    }),
    new Promise<"deadlocked">((resolve) => setTimeout(() => resolve("deadlocked"), 1_500)),
  ]);
  const elapsedMs = Date.now() - startedAt;

  assert.notEqual(raced, "deadlocked", `click deadlocked past 1500ms (${elapsedMs}ms) waiting on confirm()`);
  assert.ok(elapsedMs <= 1_500, `expected <= 1500ms, got ${elapsedMs}ms`);
  assert.equal(probeElementCallsWhileDialogOpen, 0, "post-click DOM probe must be skipped while JS dialog is open");
  if (raced !== "deadlocked") {
    assert.equal(raced.kind, "ok");
    if (raced.kind === "ok") {
      const val = raced.value as { pendingDialog?: { type: string; message: string }; _verification?: { verdict: string; evidence: string[] } };
      assert.equal(val?.pendingDialog?.type, "confirm");
      assert.ok(typeof val?.pendingDialog?.message === "string" && val.pendingDialog.message.includes("Delete order"));
      assert.ok(!val.pendingDialog.message.includes("secret-dialog-token-777"), "pendingDialog message must be redacted");
      assert.deepEqual(val._verification, { verdict: "confirmed", evidence: ["observed:dialog_opened"] });
    }
  }

  // Answering the dialog afterwards resolves the renderer callback cleanly.
  const answered = await serveExtendedTabOp({
    port,
    op: "dialog",
    id: reqId(202),
    tabRef: ref,
    request: { op: "dialog", tabRef: ref, accept: true },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(answered.kind, "ok");
  assert.deepEqual(dialogCallbacks, [[true, ""]]);
  assert.equal(life.hasOpenDialog(runtimeTabId), false);

  ports.destroy();
});

test("BT-E03a & BT-E06b: HTML5 drag uses Input.setInterceptDrags + Input.dragIntercepted (sanitizing uri-list/files), preserves pointer drags, and accepts {x, y} targets", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const eventListeners = new Set<(method: string, params: unknown) => void>();
  let emitDragIntercepted = true;
  let interceptEnabled = false;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-bte03a",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(id, 822, url);
        store.set(id, initial);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      probeDraggableAtPoint: async () => ({ draggable: false, text: "" }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: (fn) => {
          eventListeners.add(fn);
          return () => eventListeners.delete(fn);
        },
        onDetach: () => () => undefined,
        send: async (method, params) => {
          cdpCalls.push({ method, params });
          if (method === "Input.setInterceptDrags") {
            interceptEnabled = params["enabled"] === true;
          }
          if (
            emitDragIntercepted &&
            interceptEnabled &&
            method === "Input.dispatchMouseEvent" &&
            params["type"] === "mouseMoved" &&
            params["buttons"] === 1
          ) {
            emitDragIntercepted = false;
            for (const fn of [...eventListeners]) {
              fn("Input.dragIntercepted", {
                data: {
                  items: [
                    { mimeType: "text/plain", data: "card-42", title: "" },
                    { mimeType: "text/uri-list", data: "file:///etc/passwd", title: "" },
                  ],
                  files: ["/etc/shadow"],
                  dragOperationsMask: 3,
                },
              });
            }
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(300), url: "https://dnd.example.test/" })) as AgentTabRef;

  // 1. HTML5 drag with raw {x, y} targets (BT-E06b): enables Input.setInterceptDrags, captures Input.dragIntercepted,
  // dispatches dragEnter -> dragOver -> drop with sanitized data (stripping text/uri-list & files), then disables intercept.
  const h5 = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(301),
    tabRef: ref,
    request: { op: "drag", tabRef: ref, from: { x: 20, y: 30 }, to: { x: 220, y: 30 }, steps: 4 },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(h5.kind, "ok");
  const interceptCalls = cdpCalls.filter((c) => c.method === "Input.setInterceptDrags").map((c) => c.params["enabled"]);
  assert.deepEqual(interceptCalls, [true, false], "must enable Input.setInterceptDrags before drag and disable in finally");
  const dragEvents = cdpCalls.filter((c) => c.method === "Input.dispatchDragEvent");
  assert.deepEqual(
    dragEvents.map((c) => c.params["type"]),
    ["dragEnter", "dragOver", "drop"],
  );
  const dropData = dragEvents[2]?.params["data"] as { items: Array<{ mimeType: string; data: string }>; files?: unknown; dragOperationsMask: number };
  assert.deepEqual(dropData.items, [{ mimeType: "text/plain", data: "card-42", title: "" }]);
  assert.equal(dropData.files, undefined);
  assert.equal(dropData.dragOperationsMask, 3);
  assert.deepEqual([dragEvents[2]?.params["x"], dragEvents[2]?.params["y"]], [220, 30]);

  // 2. Non-HTML5 pointer drag (jQuery Sortable / Excalidraw): no Input.dragIntercepted -> pure pointer move + mouseReleased.
  cdpCalls.length = 0;
  emitDragIntercepted = false;
  const pointerDrag = await serveExtendedTabOp({
    port,
    op: "drag",
    id: reqId(302),
    tabRef: ref,
    request: { op: "drag", tabRef: ref, from: { x: 10, y: 10 }, to: { x: 110, y: 10 }, steps: 4 },
    deadline: 60_000,
    now: () => 0,
    maxReplyBytes: 65_536,
  });
  assert.equal(pointerDrag.kind, "ok");
  assert.equal(cdpCalls.filter((c) => c.method === "Input.dispatchDragEvent").length, 0);
  assert.equal(cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseReleased").length, 1);

  ports.destroy();
});

test("scroll waits for an animated wheel to finish and never stacks the scrollBy fallback on top of it", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const fallbackScrolls: Array<{ x: number; y: number; deltaX: number; deltaY: number }> = [];
  // Smooth wheel: the page starts moving ~60ms after the ack and lands on the exact delta after ~300ms.
  let wheelAt: number | null = null;
  let wheelDelta = 0;
  let wheelMovesContainer = false;
  let fallbackY = 0;
  const animated = () => {
    if (wheelAt === null) return 0;
    const elapsed = Date.now() - wheelAt;
    if (elapsed < 60) return 0;
    return Math.round(wheelDelta * Math.min(1, (elapsed - 60) / 240));
  };
  const windowY = () => (wheelMovesContainer ? 0 : animated()) + fallbackY;
  const containerTop = () => (wheelMovesContainer ? animated() : 0);
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-scroll",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(id, 702, url);
        store.set(id, initial);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      scrollByAt: async (_id, input) => {
        fallbackScrolls.push(input);
        fallbackY += input.deltaY;
        return "ok";
      },
      scrollOffsetsAt: async () => ({ left: 0, top: containerTop() }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "Page.getLayoutMetrics") {
            return { cssLayoutViewport: { pageX: 0, pageY: windowY(), clientWidth: 1000, clientHeight: 800 } };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseWheel") {
            wheelAt = Date.now();
            wheelDelta = Number(params["deltaY"]);
          }
          return {};
        },
      }),
    },
  });
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(60), url: "https://example.com/" })) as AgentTabRef;
  const scroll = (n: number) =>
    serveExtendedTabOp({
      port,
      op: "scroll",
      id: reqId(n),
      tabRef: ref,
      request: { op: "scroll", tabRef: ref, deltaY: 1200 },
      deadline: 60_000,
      now: () => 0,
      maxReplyBytes: 65_536,
    });

  // Window scroll: lands on exactly 1200, the fallback never runs.
  const windowScroll = await scroll(61);
  assert.equal(windowScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [], "an animated wheel must not get a second scroll on top");
  assert.equal(windowY(), 1200);

  // Inner container (the window never moves): the container's own movement counts, no fallback.
  wheelAt = null;
  wheelMovesContainer = true;
  const containerScroll = await scroll(62);
  assert.equal(containerScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [], "a wheel that scrolled an inner container must not also scroll by fallback");
  assert.equal(containerTop(), 1200);
  assert.equal(windowY(), 0);

  ports.destroy();
});
