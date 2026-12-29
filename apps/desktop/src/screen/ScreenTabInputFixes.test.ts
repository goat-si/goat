import assert from "node:assert/strict";
import { test } from "node:test";
import { createBrowserJavaScriptDialogs } from "../preview/BrowserJavaScriptDialogs.ts";
import { HUMAN_INPUT_CHANNEL } from "../preview/GuestProtocol.ts";
import { AGENT_INPUT_RELEASE_GRACE_MS, createGuestInput, HUMAN_INPUT_IDLE_MS, HUMAN_TYPING_IDLE_MS } from "../preview/Input.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef, type AutomationPort, type AutomationEvent } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub, state } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-w1";
const reqId = (n: number) => `${EPOCH}.w1:${n}`;

function inputPorts(
  store: ReturnType<typeof createTabStore>,
  webContentsId: number,
  overrides: Partial<AutomationTabSource>,
  attach?: (id: string) => void,
) {
  return createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `input-${webContentsId}`,
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId)!;
        const initial = state(id, { webContentsId, navStatus: { kind: "Success", url, title: "Test Page" } });
        store.set(id, initial);
        attach?.(id);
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
      cdp: async () => readyCdpStub(),
      ...overrides,
    },
  });
}

function action(port: AutomationPort, tabRef: AgentTabRef, n: number, op: string, args: Record<string, unknown>, deadline = 60_000, now = () => 0) {
  return serveExtendedTabOp({
    port, tabRef, op, id: reqId(n), request: { op, tabRef, ...args },
    deadline, now, maxReplyBytes: 65_536,
  });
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

  const ports = inputPorts(store, 501, {
    withAgentInputInjection: (id, run, opts) => input.withAgentInputInjection(id, run, opts),
    isIncidentalHumanInput: (id) => input.isIncidentalHumanInput(id),
    isExplicitHumanTakeover: (id) => input.isExplicitHumanTakeover(id),
    observeSources: async () => ({
      title: "NAVER",
      snapshot: { documents: [], strings: [] },
      ax: [],
      frameTree: { frame: { id: "root", url: "https://www.naver.com/" } },
      cookies: [],
    }),
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method, params) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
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
  }, (id) => {
    runtimeTabId = id;
    detachInput = input.attach(id, guest.webContents as unknown as Electron.WebContents);
  });

  const port = ports.portFor(THREAD);
  const events: AutomationEvent[] = [];
  port.subscribe((event) => events.push(event));
  const ref = (await port.openAgentTab({ requestId: reqId(1), url: "https://www.naver.com/" })) as AgentTabRef;

  // type_text with target: clickAt -> mousePressed -> HUMAN_INPUT_CHANNEL -> Input.insertText must NOT self-lock!
  const typed = await action(port, ref, 2, "type_text", { target: { kind: "ref", elementRef: { backendNodeId: 17 } }, text: "경복궁 관람시간" });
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

  for (const event of [{ kind: "key", key: "1", code: "Digit1" }, { kind: "composition" }]) {
    if (event.kind === "key") {
      humanInput({} as never, { kind: "pointer", x: 410, y: 310, button: 0 } as never);
      kit.clock.advance(300);
    }
    humanInput({} as never, event as never);
    kit.clock.advance(HUMAN_INPUT_IDLE_MS + 500);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal((await port.tabStatus(ref) as { reason?: string }).reason, "user_in_control", event.kind);
    kit.clock.advance(HUMAN_TYPING_IDLE_MS);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal("kind" in (await port.tabStatus(ref)), false, event.kind);
    if (event.kind === "key") await port.observe(ref);
  }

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

test("BD-209: AutomationPorts surfaces masked ObservedDialog from intercepted -run-dialog and answers the prompt without Page.handleJavaScriptDialog", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const dialogs = createBrowserJavaScriptDialogs({ now: () => kit.port.now() });
  const guest = makeListenedWebContents(601);
  Object.assign(guest.webContents, { removeAllListeners: () => undefined });
  dialogs.install(guest.webContents as unknown as Electron.WebContents);

  const cdpSent: string[] = [];
  const ports = inputPorts(store, 601, {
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
    observeSources: async () => ({
      title: "Dialog Page",
      frameTree: { frame: { id: "F1", url: "https://blog.naver.com/post" } },
      snapshot: { documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }], strings: ["https://blog.naver.com/post", "F1"] },
      ax: [],
      cookies: [{ name: "sid", value: "top-secret-token-987654" }],
    }),
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        cdpSent.push(method);
        return {};
      },
    }),
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(10), url: "https://blog.naver.com/post" })) as AgentTabRef;
  const runDialog = guest.listeners.get("-run-dialog") as ((...args: unknown[]) => void) | undefined;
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
  const handled = await action(port, ref, 11, "dialog", { accept: true, promptText: "confirmed" });
  assert.equal(handled.kind, "ok");
  assert.deepEqual(promptResult, [[true, "confirmed"]]);
  assert.equal(cdpSent.includes("Page.handleJavaScriptDialog"), false);
  const probeAfter = await port.actionProbe?.(ref, { readDialog: true });
  assert.equal(probeAfter && !("kind" in probeAfter) ? probeAfter.dialogOpen : undefined, false);

  ports.destroy();
});

test("BD-207 press_key target focus, BD-215 scroll coords & timeout/0px fallback, and multi-point drag", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const cdpCalls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const fallbackScrolls: Array<{ x: number; y: number; deltaX: number; deltaY: number }> = [];
  let hangWheel = false;
  let scrollY = 0;
  const ports = inputPorts(store, 701, {
    scrollByAt: async (_id, input) => {
      fallbackScrolls.push(input);
      scrollY += input.deltaY;
      return "ok";
    },
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method, params) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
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
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(20), url: "https://www.naver.com/" })) as AgentTabRef;

  // 1. BD-207: press_key honors request.target (clicks target to focus first) and sends nativeVirtualKeyCode + "\r".
  cdpCalls.length = 0;
  const pressRes = await action(port, ref, 21, "press_key", { key: "Enter", target: { kind: "ref", elementRef: { backendNodeId: 17 } } });
  assert.equal(pressRes.kind, "ok");
  const clickIdx = cdpCalls.findIndex((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mousePressed");
  const keyIdx = cdpCalls.findIndex((c) => c.method === "Input.dispatchKeyEvent" && c.params["type"] === "keyDown");
  assert.ok(clickIdx >= 0 && keyIdx > clickIdx, "press_key with target must focus target before keyDown");
  assert.equal(cdpCalls[keyIdx]?.params["nativeVirtualKeyCode"], 13);
  assert.equal(cdpCalls[keyIdx]?.params["text"], "\r");

  // 2. BD-215: coordinate-targeted scroll ({ x: 450, y: 770, deltaY: 320 }) + 0px movement fallback.
  cdpCalls.length = 0;
  fallbackScrolls.length = 0;
  const scrollCoords = await action(port, ref, 22, "scroll", { x: 450, y: 770, deltaY: 320, deltaX: 0 });
  assert.equal(scrollCoords.kind, "ok");
  assert.ok(
    cdpCalls.some((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseWheel" && c.params["x"] === 450 && c.params["y"] === 770),
    "mouseWheel must target explicit (450, 770)",
  );
  assert.deepEqual(fallbackScrolls, [{ x: 450, y: 770, deltaX: 0, deltaY: 320 }], "0px wheel scroll triggers scrollBy fallback at (450, 770)");

  // 3. BD-215: hung mouseWheel times out cleanly (bounded by deadline/1500ms) and falls back to scrollBy.
  hangWheel = true;
  fallbackScrolls.length = 0;
  const hungScroll = await action(port, ref, 23, "scroll", { x: 450, y: 770, deltaY: 200 }, 120);
  hangWheel = false;
  assert.equal(hungScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [{ x: 450, y: 770, deltaX: 0, deltaY: 200 }]);

  // 4. Multi-point interpolated drag (>= 8 steps for 120px span).
  cdpCalls.length = 0;
  const dragInterp = await action(port, ref, 24, "drag", { from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 130, y: 10 } } });
  assert.equal(dragInterp.kind, "ok");
  const dragMoves = cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseMoved" && c.params["buttons"] === 1);
  assert.ok(dragMoves.length >= 10, `expected >=10 interpolated drag steps for 120px span, got ${dragMoves.length}`);

  // 5. HTML5 draggable drag (when Input.dragIntercepted does not fire) sends buttons: 1 on mousePressed
  // and dispatches ONE single page-side synthetic HTML5 drag script (dragstart -> dragenter -> dragover
  // -> drop -> dragend) with ZERO double-drop Input.dispatchDragEvent calls.
  cdpCalls.length = 0;
  const html5Drag = await action(port, ref, 26, "drag", {
    from: { kind: "point", point: { x: 20, y: 20 } },
    to: { kind: "point", point: { x: 200, y: 20 } },
    html5: true,
    dragText: "Card A",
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
  assert.match(dragExpr, /goatHoldsSensitiveField\(src\)/);
  assert.ok(!dragExpr.includes("innerHTML"), "synthetic drag script must never read innerHTML");

  ports.destroy();
});

test("HTML5 drag: slow/failing probeDraggable never poisons unknown-effect latch, and dispatchDragEvent failure propagates as unknown", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let failDragEvent = false;
  let probeCalls = 0;
  let evaluateCalls = 0;
  let probeReturn: { readonly draggable: boolean; readonly text: string } | "unavailable" = "unavailable";

  const ports = inputPorts(store, 709, {
    evaluateExpression: async () => {
      evaluateCalls += 1;
      return "expired";
    },
    probeDraggableAtPoint: async () => {
      probeCalls += 1;
      return probeReturn;
    },
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        if ((method === "Input.dispatchDragEvent" || method === "Runtime.evaluate") && failDragEvent) {
          throw new Error("drag dispatch lost channel");
        }
        return {};
      },
    }),
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(40), url: "https://board.example.test/" })) as AgentTabRef;

  // 1. Slow/unavailable probeDraggable NEVER calls evaluateExpression and NEVER poisons pointer drag.
  const normalDrag = await action(port, ref, 41, "drag", { from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 110, y: 10 } } });
  assert.equal(normalDrag.kind, "ok", "pointer drag must succeed even when draggable probe returns unavailable");
  assert.equal(probeCalls, 1);
  assert.equal(evaluateCalls, 0, "draggable detection must NEVER invoke mutating port.evaluate");

  // 2. When draggable=true is detected and Input.dispatchDragEvent throws, outcome MUST propagate as unknown (never swallowed).
  probeReturn = { draggable: true, text: "Kanban Card" };
  failDragEvent = true;
  const failedDrag = await action(port, ref, 42, "drag", { from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 110, y: 10 } } });
  assert.equal(failedDrag.kind, "unknown", "failed Input.dispatchDragEvent must propagate as unknown, never ok");

  ports.destroy();
});

test("BR-UNKNOWN-01: per-tab unknown-effect latch blocks new mutating requestIds until observe() or actionProbe() read-back", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let failNextNavigate = true;
  const ports = inputPorts(store, 777, {
    navigate: async () => {
      if (failNextNavigate) {
        failNextNavigate = false;
        throw new Error("lost channel mid-navigation");
      }
    },
    observeSources: async () => ({
      title: "After Nav",
      snapshot: { documents: [], strings: [] },
      ax: [],
      frameTree: { frame: { id: "root", url: "https://example.com/" } },
      cookies: [],
    }),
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
  Object.assign(guest.webContents, {
    getURL: () => "https://dialog.example.test/checkout",
    getTitle: () => "Checkout",
    removeAllListeners: () => undefined,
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
      waitForDialogOpen: life.waitForDialogOpen,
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
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "DOM.getContentQuads") {
            return { quads: [[10, 10, 90, 10, 90, 40, 10, 40]] };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseReleased") {
            // Reproduce Chromium blocking mouseReleased until the confirm() dialog is answered!
            setTimeout(() => {
              const runDialog = guest.listeners.get("-run-dialog") as ((...args: unknown[]) => void) | undefined;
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
    action(port, ref, 201, "click", { target: { kind: "ref", elementRef: { backendNodeId: 42 } } }),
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
  const answered = await action(port, ref, 202, "dialog", { accept: true });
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

  const ports = inputPorts(store, 822, {
    probeDraggableAtPoint: async () => ({ draggable: false, text: "" }),
    cdp: async () => ({
      devtoolsOpen: () => false,
      onEvent: (fn) => {
        eventListeners.add(fn);
        return () => eventListeners.delete(fn);
      },
      onDetach: () => () => undefined,
      send: async (method, params) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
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
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(300), url: "https://dnd.example.test/" })) as AgentTabRef;

  // 1. HTML5 drag with raw {x, y} targets (BT-E06b): enables Input.setInterceptDrags, captures Input.dragIntercepted,
  // dispatches dragEnter -> dragOver -> drop with sanitized data (stripping text/uri-list & files), then disables intercept.
  const h5 = await action(port, ref, 301, "drag", { from: { x: 20, y: 30 }, to: { x: 220, y: 30 }, steps: 4 });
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
  const pointerDrag = await action(port, ref, 302, "drag", { from: { x: 10, y: 10 }, to: { x: 110, y: 10 }, steps: 4 });
  assert.equal(pointerDrag.kind, "ok");
  assert.equal(cdpCalls.filter((c) => c.method === "Input.dispatchDragEvent").length, 0);
  assert.equal(cdpCalls.filter((c) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === "mouseReleased").length, 1);

  ports.destroy();
});

test("scroll waits for an animated wheel to finish and never stacks the scrollBy fallback on top of it", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const fallbackScrolls: Array<{ x: number; y: number; deltaX: number; deltaY: number }> = [];
  let wheelSamples = 0;
  let wheelDelta = 0;
  let wheelMovesContainer = false;
  let wheelInert = false;
  let innerMode: "normal" | "hang" | "flaky" = "normal";
  let flakyReads = 0;
  let fallbackY = 0;
  // The first read after dispatch still sees the old position.
  const animated = () => wheelInert || !wheelDelta ? 0 : wheelDelta * Math.min(1, wheelSamples++ / 4);
  const windowY = () => (wheelMovesContainer ? 0 : animated()) + fallbackY;
  const containerTop = () => (wheelMovesContainer ? animated() : 0);
  const ports = inputPorts(store, 702, {
    scrollByAt: async (_id, input) => {
      fallbackScrolls.push(input);
      fallbackY += input.deltaY;
      return "ok";
    },
    scrollOffsetsAt: async () => {
      if (innerMode === "hang") return await new Promise<never>(() => undefined);
      if (innerMode === "flaky" && (flakyReads++ % 2 === 0)) return "unavailable";
      return { left: 0, top: containerTop() };
    },
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method, params) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        if (method === "Page.getLayoutMetrics") {
          return { cssLayoutViewport: { pageX: 0, pageY: windowY(), clientWidth: 1000, clientHeight: 800 } };
        }
        if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseWheel") {
          wheelSamples = 0;
          wheelDelta = Number(params["deltaY"]);
        }
        return {};
      },
    }),
  });
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(60), url: "https://example.com/" })) as AgentTabRef;
  const scroll = (n: number) => action(port, ref, n, "scroll", { deltaY: 1200 });

  // Window scroll: lands on exactly 1200, the fallback never runs.
  const windowScroll = await scroll(61);
  assert.equal(windowScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [], "an animated wheel must not get a second scroll on top");
  assert.equal(windowY(), 1200);

  // Inner container (the window never moves): the container's own movement counts, no fallback.
  wheelDelta = 0;
  wheelMovesContainer = true;
  const containerScroll = await scroll(62);
  assert.equal(containerScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [], "a wheel that scrolled an inner container must not also scroll by fallback");
  assert.equal(containerTop(), 1200);
  assert.equal(windowY(), 0);

  // A page whose offsets read never answers cannot hold the op (it would never return); the inert wheel falls back once.
  wheelDelta = 0;
  wheelMovesContainer = false;
  wheelInert = true;
  innerMode = "hang";
  fallbackScrolls.length = 0;
  const hungRead = await scroll(63);
  assert.equal(hungRead.kind, "ok");
  assert.equal(fallbackScrolls.length, 1, "nothing moved, so the fallback runs once");

  // Reads that fail every other time never count as movement: the inert wheel still falls back once.
  innerMode = "flaky";
  fallbackScrolls.length = 0;
  const flaky = await scroll(64);
  assert.equal(flaky.kind, "ok");
  assert.equal(fallbackScrolls.length, 1, "a failed read is not movement");

  ports.destroy();
});

test("B012: inner container scroll confirms observed:scroll_changed with window.scrollY === 0, CSS {x,y} skips DPR scale, and frameId is forwarded", async () => {
  const { recordScreenshotScale } = await import("./ScreenTabVerify.ts");
  const store = createTabStore(makeTestPort("darwin").port);
  let innerTop = 0;
  let wheelMovesInner = true;
  const seenWheelCoords: Array<{ x: number; y: number }> = [];
  const seenFallbackCalls: Array<{ x: number; y: number; deltaX: number; deltaY: number; frameId?: string }> = [];
  const seenOffsetCalls: Array<{ x: number; y: number; frameId?: string }> = [];

  const ports = inputPorts(store, 709, {
    scrollByAt: async (_id, input) => {
      seenFallbackCalls.push(input as { x: number; y: number; deltaX: number; deltaY: number; frameId?: string });
      innerTop += input.deltaY;
      return "ok";
    },
    scrollOffsetsAt: async (_id, point) => {
      seenOffsetCalls.push(point as { x: number; y: number; frameId?: string });
      return { left: 0, top: innerTop };
    },
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method, params) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        if (method === "Page.getLayoutMetrics") {
          return { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 1000, clientHeight: 800 } };
        }
        if (method === "DOM.getContentQuads") {
          return { quads: [[100, 100, 300, 100, 300, 300, 100, 300]] };
        }
        if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseWheel") {
          seenWheelCoords.push({ x: Number(params["x"]), y: Number(params["y"]) });
          if (wheelMovesInner) innerTop += Number(params["deltaY"]);
        }
        return {};
      },
    }),
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(70), url: "https://example.com/" })) as AgentTabRef;
  // Simulate a 2x Retina screenshot having been captured on this tab.
  recordScreenshotScale(port, ref, 2000, 1600, 1000, 800);

  // 1. Explicit CSS { x: 450, y: 770 } must NOT be divided by 2x DPR, and inner scroll confirms observed:scroll_changed!
  const cssScroll = await action(port, ref, 71, "scroll", { x: 450, y: 770, deltaY: 300 });
  assert.equal(cssScroll.kind, "ok");
  assert.deepEqual(seenWheelCoords[0], { x: 450, y: 770 }, "explicit CSS {x,y} must not be DPR-scaled");
  assert.deepEqual(
    (cssScroll.value as { _verification?: unknown })?._verification,
    { verdict: "confirmed", evidence: ["observed:scroll_changed"] },
    "inner container scroll must confirm even when window.scrollY === 0",
  );

  // 2. Fallback scroll on an iframe ref forwards frameId and still confirms observed:scroll_changed!
  wheelMovesInner = false;
  seenFallbackCalls.length = 0;
  seenOffsetCalls.length = 0;
  const iframeFallback = await action(port, ref, 72, "scroll", { target: { kind: "ref", elementRef: { backendNodeId: 55, frameId: "frame-child-1" } }, deltaY: 240 });
  assert.equal(iframeFallback.kind, "ok");
  assert.equal(seenOffsetCalls[0]?.frameId, "frame-child-1");
  assert.equal(seenFallbackCalls[0]?.frameId, "frame-child-1");
  assert.deepEqual(
    (iframeFallback.value as { _verification?: unknown })?._verification,
    { verdict: "confirmed", evidence: ["observed:scroll_changed"] },
  );

  ports.destroy();
});
