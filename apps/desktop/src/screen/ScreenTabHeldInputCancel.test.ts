// P3-09: takeover, host Stop/deadline, HTML5 drag cancel, and lease/reconnect races must release held mouse/key input cleanly.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { cancelRelayRequest, type CdpLease } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { HELD_RELEASE_WAIT_MS } from "../preview/automation/AutomationHeldInput.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-held-input";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
const URL = "https://held.example.test/";

type Sent = { readonly method: string; readonly params: Record<string, unknown> };

function makeState(tabId: string, controller: DesktopPreviewTabState["controller"]): DesktopPreviewTabState {
  return {
    tabId, webContentsId: 77, navStatus: { kind: "Success", url: URL, title: "Held" },
    canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false,
    colorScheme: "system", audioMuted: false, audible: false, controller, capturing: false,
    updatedAt: "2026-12-09T00:00:00.000Z",
  };
}

function observeSources() {
  const strings = ["", "#document", "BODY", URL, "frame-1"];
  return {
    snapshot: {
      strings,
      documents: [{ documentURL: 3, frameId: 4, nodes: { parentIndex: [-1, 0], nodeType: [9, 1], nodeName: [1, 2], backendNodeId: [1, 2], attributes: [[], []] }, layout: { nodeIndex: [], bounds: [], styles: [], text: [] } }],
    },
    ax: [],
    frameTree: { frame: { id: "frame-1", url: URL }, childFrames: [] },
    title: "Held",
    cookies: [],
  };
}

function harness(options?: { readonly hold?: (call: Sent) => Promise<void> | undefined }) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const sent: Sent[] = [];
  let onSend: ((call: Sent) => void) | null = null;
  const cdpListeners = new Set<(method: string, params: unknown) => void>();
  let runtimeId = "";
  let dialog = false;
  const waiters = new Set<() => void>();
  const setDialog = (open: boolean) => { dialog = open; for (const waiter of [...waiters]) waiter(); };
  const waitForDialog = (open: boolean) => ({ cancel: () => undefined, promise: new Promise<never>((resolve) => waiters.add(() => { if (dialog === open) resolve(undefined as never); })) });
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "held-1",
    renderer: {
      open: ({ threadKey, tabId }) => {
        runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(runtimeId, makeState(runtimeId, "agent")));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => observeSources(),
      hasOpenDialog: () => dialog,
      waitForDialogOpen: () => waitForDialog(true),
      waitForDialogClosed: () => waitForDialog(false),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: (l: (method: string, params: unknown) => void) => (cdpListeners.add(l), () => cdpListeners.delete(l)),
        onDetach: () => () => undefined,
        send: async (method: string, params?: Record<string, unknown>) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          const call = { method, params: params ?? {} };
          sent.push(call);
          onSend?.(call);
          await options?.hold?.(call);
          return {};
        },
      }),
    },
  });
  return {
    port: ports.portFor(THREAD),
    newPort: () => ports.portFor(THREAD),
    sent,
    onSend: (fn: ((call: Sent) => void) | null) => (onSend = fn),
    setDialog,
    takeOver: () => setState(runtimeId, makeState(runtimeId, "human")),
    intercept: () => {
      for (const l of [...cdpListeners]) l("Input.dragIntercepted", { data: { items: [{ mimeType: "text/plain", data: "card", title: "" }], dragOperationsMask: 1 } });
    },
    destroy: () => ports.destroy(),
  };
}

const isMouse = (type: string) => (c: Sent) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === type;
const isKey = (type: string) => (c: Sent) => c.method === "Input.dispatchKeyEvent" && c.params["type"] === type;
const settle = () => new Promise<void>((resolve) => setImmediate(resolve));

async function openTab(h: ReturnType<typeof harness>) {
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: URL }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  return opened.tabRef!;
}

test("takeover between press and release lets go of the button and returns unknown", async () => {
  const h = harness();
  const ref = await openTab(h);
  h.onSend((call) => { if (isMouse("mousePressed")(call)) h.takeOver(); });
  assert.deepEqual(await serveRequest(h.port, reqId(2), { op: "click", tabRef: ref, target: { kind: "point", point: { x: 40, y: 30 } } }, 60_000, () => 0), { kind: "unknown", reason: "lost_channel" });
  await settle();
  assert.deepEqual(
    h.sent.slice(h.sent.findIndex(isMouse("mousePressed")) + 1).filter((c) => c.method.startsWith("Input.")),
    [{ method: "Input.cancelDragging", params: {} }, { method: "Input.dispatchMouseEvent", params: { type: "mouseReleased", x: 40, y: 30, button: "left", buttons: 0, clickCount: 1 } }],
  );
  h.destroy();
});

test("holdMs keeps a key or a button down, until a dialog, a stop or a takeover ends it", { timeout: 8_000 }, async () => {
  const h = harness();
  const tabRef = await openTab(h);
  const at = new Map<string, number>();
  let n = 2;
  let stopped = false;
  for (const [op, down, up] of [["click", isMouse("mousePressed"), isMouse("mouseReleased")], ["press_key", isKey("keyDown"), isKey("keyUp")]] as const) {
    const serve = (holdMs: number) => serveRequest(h.port, reqId(++n), { op, tabRef, target: { kind: "point", point: { x: 4, y: 3 } }, key: "a", holdMs }, 20_000, () => (stopped ? Infinity : 0));
    const releases = () => h.sent.filter(up).length;
    h.onSend((call) => at.set(up(call) ? "up" : down(call) ? "down" : "", performance.now()));
    assert.equal((await serve(120)).kind, "ok");
    assert.ok(at.get("up")! - at.get("down")! >= 110, op);
    for (const holdMs of [0, 10_001, 1.5]) assert.deepEqual(await serve(holdMs), { kind: "refused", reason: "params_not_allowed" });
    const endedBy = (end: () => void) => {
      h.sent.length = 0;
      h.onSend((call) => { if (down(call)) setImmediate(end); });
      return serve(9_000);
    };
    assert.equal((await endedBy(() => h.setDialog(true))).kind, "ok");
    assert.equal(releases(), 0, "the page takes no input behind the dialog");
    h.setDialog(false);
    await settle();
    assert.equal(releases(), 1);
    assert.equal((await endedBy(() => { stopped = true; cancelRelayRequest(reqId(n)); })).kind, op === "click" ? "unknown" : "ok");
    assert.equal(releases(), 1);
    stopped = false;
    if (op === "press_key") {
      assert.deepEqual(await endedBy(h.takeOver), { kind: "unknown", reason: "lost_channel" });
      assert.deepEqual(h.sent.filter(up).map((c) => c.params["code"]), ["KeyA"]);
    }
  }
  h.destroy();
});

test("a takeover before the input refuses user_in_control with zero Input sent", async () => {
  const h = harness();
  const ref = await openTab(h);
  h.onSend((call) => { if (call.method === "Emulation.setFocusEmulationEnabled") h.takeOver(); });
  assert.deepEqual(await serveRequest(h.port, reqId(7), { op: "click", tabRef: ref, target: { kind: "point", point: { x: 5, y: 6 } } }, 60_000, () => 0), { kind: "refused", reason: "user_in_control" });
  assert.equal(h.sent.filter((c) => c.method.startsWith("Input.")).length, 0);
  h.destroy();
});

test("intercepted HTML5 drop consumes press without reset, while takeover before drop cancels drag", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  const drag = (n: number) => serveRequest(h.port, reqId(n), { op: "drag", tabRef, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 210, y: 10 } } }, 60_000, () => 0);
  h.onSend((call) => { if (isMouse("mouseMoved")(call) && call.params["buttons"] === 1) h.intercept(); });
  assert.equal((await drag(8)).kind, "ok");
  await settle();
  const afterDrop = h.sent.slice(h.sent.findIndex((c) => c.method === "Input.dispatchDragEvent" && c.params["type"] === "drop") + 1);
  assert.deepEqual(afterDrop.filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c)), []);

  h.sent.length = 0;
  h.onSend((call) => {
    if (isMouse("mouseMoved")(call) && call.params["buttons"] === 1) h.intercept();
    if (call.method === "Input.dispatchDragEvent" && call.params["type"] === "dragEnter") h.takeOver();
  });
  assert.equal((await drag(9)).kind, "unknown");
  await settle();
  assert.equal(h.sent.some((c) => c.method === "Input.dispatchDragEvent" && c.params["type"] === "drop"), false);
  assert.ok(h.sent.some((c) => c.method === "Input.cancelDragging"));
  h.destroy();
});

test("late press from superseded lease or disconnected port never releases the replacement lease's held button", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  for (const disconnect of [false, true]) {
    let landPress: () => void = () => undefined;
    const pressInFlight = new Promise<void>((resolve) => (landPress = resolve));
    const h = harness({ hold: (call) => (isMouse("mousePressed")(call) && call.params["x"] === 12 ? pressInFlight : undefined) });
    const tabRef = await openTab(h);
    const leaseA = (await h.port.cdp(tabRef)) as CdpLease;
    const pressA = leaseA.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 12, y: 9, button: "left", clickCount: 1 }, reqId(30));
    await settle();
    let targetPort = h.port;
    if (disconnect) {
      h.port.dispose();
      targetPort = h.newPort();
    }
    let leased = false;
    const leaseB = targetPort.cdp(tabRef).then((lease) => ((leased = true), lease));
    for (let i = 0; i < 5 && !leased; i += 1) {
      await settle();
      t.mock.timers.tick(HELD_RELEASE_WAIT_MS);
      await settle();
    }
    assert.ok(leased);
    const b = (await leaseB) as CdpLease;
    await b.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 80, y: 70, button: "left", clickCount: 1 }, reqId(31));
    const pressBAt = h.sent.findIndex((c) => isMouse("mousePressed")(c) && c.params["x"] === 80);
    landPress();
    await pressA;
    await settle();
    assert.deepEqual(h.sent.slice(pressBAt + 1).filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c)), []);
    b.end();
    await settle();
    assert.equal(h.sent.slice(pressBAt + 1).filter((c) => isMouse("mouseReleased")(c)).length, 1);
    h.destroy();
  }
});
