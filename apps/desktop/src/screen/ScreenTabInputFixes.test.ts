// End-to-end regression tests for BD-207, BD-208, BD-209, BD-215, and multi-point drag
// across GuestInput + TabLife + AutomationPorts + ScreenTabOps.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createBrowserJavaScriptDialogs } from "../preview/BrowserJavaScriptDialogs.ts";
import { HUMAN_INPUT_CHANNEL } from "../preview/GuestProtocol.ts";
import { AGENT_INPUT_RELEASE_GRACE_MS, createGuestInput, HUMAN_INPUT_IDLE_MS } from "../preview/Input.ts";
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
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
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
  humanInput({} as never, { kind: "pointer", x: 400, y: 300, button: 0 } as never);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal((await port.tabStatus(ref) as { reason?: string }).reason, "user_in_control");

  kit.clock.advance(HUMAN_INPUT_IDLE_MS);
  await new Promise((resolve) => setImmediate(resolve));
  const recovered = await port.tabStatus(ref);
  assert.equal("kind" in recovered, false, "single isolated stray click must auto-recover to agent control after 750ms");
  assert.ok(events.some((e) => e.kind === "state" && e.controller === "agent" && e.reset === "returned"));

  // Real human click + typing (e.g. password / 2FA entry) MUST upgrade to sticky "human" and NEVER auto-revert after 750ms!
  humanInput({} as never, { kind: "pointer", x: 410, y: 310, button: 0 } as never);
  kit.clock.advance(300);
  humanInput({} as never, { kind: "key", key: "1", code: "Digit1" } as never);
  kit.clock.advance(HUMAN_INPUT_IDLE_MS + 500);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(
    (await port.tabStatus(ref) as { reason?: string }).reason,
    "user_in_control",
    "human click followed by keyboard typing must remain sticky human past 750ms idle",
  );

  // Explicit claimTab restores agent control once the user is idle.
  const claimed = await port.claimTab(reqId(3), ref);
  assert.equal(claimed.claimed, true);

  // Repeated clicks (e.g. focusing + interacting) also stay sticky "human" past 750ms idle.
  humanInput({} as never, { kind: "pointer", x: 420, y: 320, button: 0 } as never);
  kit.clock.advance(200);
  humanInput({} as never, { kind: "pointer", x: 425, y: 325, button: 0 } as never);
  kit.clock.advance(HUMAN_INPUT_IDLE_MS + 500);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(
    (await port.tabStatus(ref) as { reason?: string }).reason,
    "user_in_control",
    "repeated human clicks must remain sticky human past 750ms idle",
  );

  // Direct keyboard / IME composition input without clicking also stays sticky "human" past 750ms idle.
  assert.equal((await port.claimTab(reqId(4), ref)).claimed, true);
  humanInput({} as never, { kind: "composition" } as never);
  kit.clock.advance(HUMAN_INPUT_IDLE_MS + 500);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(
    (await port.tabStatus(ref) as { reason?: string }).reason,
    "user_in_control",
    "keyboard/composition takeover must remain sticky human past 750ms idle",
  );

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

test("BD-207 press_key target focus, BD-215 scroll coords & timeout/0px fallback, and Aside-parity multi-point/path drag", async () => {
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

  ports.destroy();
});
