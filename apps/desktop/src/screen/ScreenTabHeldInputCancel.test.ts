// P3-09: a person taking the tab (any trusted Escape or click there flips the controller to human), a host Stop or a
// passed deadline between an agent press and its release must let go of what the agent holds, as GOAT 1 does
// (apps/server/src/preview/actionChannel.ts resetPressedInput: Input.cancelDragging, then mouseReleased at the press
// point; actionClick.ts, pointerInput.ts dragBetween), and a refusal names the takeover instead of a lost lease.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import type { CdpLease } from "../preview/automation/AutomationPort.ts";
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
    tabId,
    webContentsId: 77,
    navStatus: { kind: "Success", url: URL, title: "Held" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller,
    capturing: false,
    updatedAt: "2026-12-09T00:00:00.000Z",
  };
}

function observeSources() {
  const strings = ["", "#document", "BODY", URL, "frame-1"];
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
    frameTree: { frame: { id: "frame-1", url: URL }, childFrames: [] },
    title: "Held",
    cookies: [],
  };
}

/** One agent tab over a fake CDP session; `onSend` runs after each CDP call is recorded, before it answers. */
function harness(options?: {
  readonly inject?: <T>(tabId: string, run: () => Promise<T>, opts?: { readonly kind?: string }) => Promise<T>;
  /** Holds a CDP call open until the returned promise settles (the call is already recorded as sent). */
  readonly hold?: (call: Sent) => Promise<void> | undefined;
  /** A direct guest key path (unfocused webview); its answer decides whether the send falls back to CDP. */
  readonly direct?: (tabId: string, method: string, params: Record<string, unknown>) => Promise<boolean>;
}) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const sent: Sent[] = [];
  let onSend: ((call: Sent) => void) | null = null;
  const cdpListeners = new Set<(method: string, params: unknown) => void>();
  let runtimeId = "";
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
      ...(options?.inject ? { withAgentInputInjection: options.inject } : {}),
      ...(options?.direct ? { dispatchDirectInput: options.direct } : {}),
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
    /** Another port on the same thread, as a reconnect makes. */
    newPort: () => ports.portFor(THREAD),
    sent,
    onSend: (fn: ((call: Sent) => void) | null) => (onSend = fn),
    /** The person takes the tab, as a trusted Escape or click in it does. */
    takeOver: () => setState(runtimeId, makeState(runtimeId, "human")),
    /** Chromium reports that a pointer move started a real HTML5 drag (Input.setInterceptDrags). */
    intercept: () => {
      for (const l of [...cdpListeners]) l("Input.dragIntercepted", { data: { items: [{ mimeType: "text/plain", data: "card", title: "" }], dragOperationsMask: 1 } });
    },
    destroy: () => ports.destroy(),
  };
}

const isMouse = (type: string) => (c: Sent) => c.method === "Input.dispatchMouseEvent" && c.params["type"] === type;
const isKey = (type: string) => (c: Sent) => c.method === "Input.dispatchKeyEvent" && c.params["type"] === type;
/** Lets the lease's fire-and-forget release reach the fake session. */
const settle = () => new Promise<void>((resolve) => setImmediate(resolve));

async function openTab(h: ReturnType<typeof harness>) {
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: URL }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  return opened.tabRef!;
}

test("a takeover between an agent mouse press and its release lets go of the button at the press point", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  h.onSend((call) => {
    if (isMouse("mousePressed")(call)) h.takeOver();
  });
  const clicked = await serveRequest(h.port, reqId(2), { op: "click", tabRef, target: { kind: "point", point: { x: 40, y: 30 } } }, 60_000, () => 0);
  await settle();
  // The press landed, so the outcome is unknown, never a refusal claiming nothing was sent.
  assert.deepEqual(clicked, { kind: "unknown", reason: "lost_channel" });
  const afterPress = h.sent.slice(h.sent.findIndex(isMouse("mousePressed")) + 1);
  assert.deepEqual(
    afterPress.filter((c) => c.method.startsWith("Input.")),
    [
      { method: "Input.cancelDragging", params: {} },
      { method: "Input.dispatchMouseEvent", params: { type: "mouseReleased", x: 40, y: 30, button: "left", buttons: 0, clickCount: 1 } },
    ],
    "the held left button is released once, at the press point",
  );
  h.destroy();
});

test("a takeover between an agent keyDown and its keyUp releases the key", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  h.onSend((call) => {
    if (isKey("keyDown")(call)) h.takeOver();
  });
  const pressed = await serveRequest(h.port, reqId(3), { op: "press_key", tabRef, key: "a" }, 60_000, () => 0);
  await settle();
  assert.deepEqual(pressed, { kind: "unknown", reason: "lost_channel" });
  const ups = h.sent.filter(isKey("keyUp"));
  assert.equal(ups.length, 1, "exactly one keyUp lets go of the key");
  assert.deepEqual(ups[0]?.params, { type: "keyUp", key: "a", code: "KeyA", windowsVirtualKeyCode: 65, nativeVirtualKeyCode: 65 });
  h.destroy();
});

test("a host Stop or passed deadline partway through a click releases the button it pressed", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  let clock = 0;
  h.onSend((call) => {
    if (isMouse("mousePressed")(call)) clock = 120_000;
  });
  const clicked = await serveRequest(h.port, reqId(4), { op: "click", tabRef, target: { kind: "point", point: { x: 12, y: 9 } } }, 60_000, () => clock);
  await settle();
  assert.equal(clicked.kind, "unknown");
  const releases = h.sent.filter(isMouse("mouseReleased"));
  assert.deepEqual(releases.map((c) => c.params), [{ type: "mouseReleased", x: 12, y: 9, button: "left", buttons: 0, clickCount: 1 }]);
  assert.ok(h.sent.some((c) => c.method === "Input.cancelDragging"), "an active drag is cancelled first");
  h.destroy();
});

test("a takeover partway through a pointer drag releases the button at the press point and sends no more moves", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  let moves = 0;
  h.onSend((call) => {
    if (isMouse("mouseMoved")(call) && call.params["buttons"] === 1 && ++moves === 2) h.takeOver();
  });
  const dragged = await serveRequest(
    h.port,
    reqId(5),
    { op: "drag", tabRef, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 210, y: 10 } }, html5: false },
    60_000,
    () => 0,
  );
  await settle();
  assert.equal(dragged.kind, "unknown");
  const tail = h.sent.slice(h.sent.findIndex((c) => isMouse("mouseMoved")(c) && c.params["buttons"] === 1) + 2);
  assert.deepEqual(
    tail.filter((c) => c.method.startsWith("Input.") && c.method !== "Input.setInterceptDrags"),
    [
      { method: "Input.cancelDragging", params: {} },
      { method: "Input.dispatchMouseEvent", params: { type: "mouseReleased", x: 10, y: 10, button: "left", buttons: 0, clickCount: 1 } },
    ],
  );
  h.destroy();
});

test("a completed click releases its button once and sends no extra reset", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  const clicked = await serveRequest(h.port, reqId(6), { op: "click", tabRef, target: { kind: "point", point: { x: 5, y: 6 } } }, 60_000, () => 0);
  await settle();
  assert.equal(clicked.kind, "ok");
  assert.equal(h.sent.filter(isMouse("mouseReleased")).length, 1);
  assert.equal(h.sent.filter((c) => c.method === "Input.cancelDragging").length, 0);
  h.destroy();
});

test("an intercepted HTML5 drop consumes the press: no reset follows it, but a takeover before the drop cancels the drag", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  const drag = (n: number) =>
    serveRequest(
      h.port,
      reqId(n),
      { op: "drag", tabRef, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 210, y: 10 } } },
      60_000,
      () => 0,
    );
  h.onSend((call) => {
    if (isMouse("mouseMoved")(call) && call.params["buttons"] === 1) h.intercept();
  });
  const dropped = await drag(8);
  await settle();
  assert.equal(dropped.kind, "ok");
  const afterDrop = h.sent.slice(h.sent.findIndex((c) => c.method === "Input.dispatchDragEvent" && c.params["type"] === "drop") + 1);
  assert.deepEqual(afterDrop.filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c)), [], "Chromium's drag already ended");

  h.sent.length = 0;
  h.onSend((call) => {
    if (isMouse("mouseMoved")(call) && call.params["buttons"] === 1) h.intercept();
    if (call.method === "Input.dispatchDragEvent" && call.params["type"] === "dragEnter") h.takeOver();
  });
  const cut = await drag(9);
  await settle();
  assert.equal(cut.kind, "unknown");
  assert.equal(h.sent.some((c) => c.method === "Input.dispatchDragEvent" && c.params["type"] === "drop"), false, "no drop after the takeover");
  assert.ok(h.sent.some((c) => c.method === "Input.cancelDragging"), "the intercepted drag is cancelled");
  h.destroy();
});

test("a takeover while the intercepted drop is in flight sends no reset after the drop", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  h.onSend((call) => {
    if (isMouse("mouseMoved")(call) && call.params["buttons"] === 1) h.intercept();
    if (call.method === "Input.dispatchDragEvent" && call.params["type"] === "drop") h.takeOver();
  });
  await serveRequest(
    h.port,
    reqId(10),
    { op: "drag", tabRef, from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 210, y: 10 } } },
    60_000,
    () => 0,
  );
  await settle();
  const dropAt = h.sent.findIndex((c) => c.method === "Input.dispatchDragEvent" && c.params["type"] === "drop");
  assert.ok(dropAt >= 0, "the drop went out");
  assert.deepEqual(
    h.sent.slice(dropAt + 1).filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c)),
    [],
    "the drop consumed the press",
  );
  h.destroy();
});

test("a release still waiting to reach the page goes out before the next lease's input", async () => {
  let openGate: () => void = () => undefined;
  const gate = new Promise<void>((resolve) => (openGate = resolve));
  // The release runs in a kind "any" injection window; here its wake is slow, every other input goes at once.
  const h = harness({ inject: async (_tabId, run, opts) => (opts?.kind === "any" ? gate.then(run) : run()) });
  const tabRef = await openTab(h);
  let clock = 0;
  h.onSend((call) => {
    if (isMouse("mousePressed")(call) && call.params["x"] === 12) clock = 120_000;
  });
  const first = await serveRequest(h.port, reqId(11), { op: "click", tabRef, target: { kind: "point", point: { x: 12, y: 9 } } }, 60_000, () => clock);
  assert.equal(first.kind, "unknown");
  clock = 0;
  const second = serveRequest(h.port, reqId(12), { op: "click", tabRef, target: { kind: "point", point: { x: 80, y: 70 } } }, 60_000, () => clock);
  setImmediate(openGate);
  assert.equal((await second).kind, "ok");
  await settle();
  const releaseAt = h.sent.findIndex((c) => isMouse("mouseReleased")(c) && c.params["buttons"] === 0 && c.params["x"] === 12);
  const nextPressAt = h.sent.findIndex((c) => isMouse("mousePressed")(c) && c.params["x"] === 80);
  assert.ok(releaseAt >= 0 && nextPressAt >= 0, "both went out");
  assert.ok(releaseAt < nextPressAt, `the old button is released (at ${releaseAt}) before the next press (at ${nextPressAt})`);
  h.destroy();
});

test("a lease that supersedes one whose press is still in flight waits for that press to be let go first", async () => {
  let landPress: () => void = () => undefined;
  const pressInFlight = new Promise<void>((resolve) => (landPress = resolve));
  const h = harness({ hold: (call) => (isMouse("mousePressed")(call) && call.params["x"] === 12 ? pressInFlight : undefined) });
  const tabRef = await openTab(h);
  const leaseA = (await h.port.cdp(tabRef)) as CdpLease;
  const pressA = leaseA.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 12, y: 9, button: "left", clickCount: 1 }, reqId(20));
  await settle();
  // Another request on the same tab takes a new lease while A's press is still on its way to the page.
  const leaseB = h.port.cdp(tabRef);
  setImmediate(landPress);
  const b = (await leaseB) as CdpLease;
  await b.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 80, y: 70, button: "left", clickCount: 1 }, reqId(21));
  await pressA;
  await settle();
  const releaseAt = h.sent.findIndex((c) => isMouse("mouseReleased")(c) && c.params["x"] === 12);
  const pressBAt = h.sent.findIndex((c) => isMouse("mousePressed")(c) && c.params["x"] === 80);
  assert.ok(releaseAt >= 0, "A's press is let go");
  assert.ok(releaseAt < pressBAt, `A's button is released (at ${releaseAt}) before B's press (at ${pressBAt})`);
  b.end();
  h.destroy();
});

test("a takeover that ends the lease before its first input is refused as user_in_control, not as a lost lease", async () => {
  const h = harness();
  const tabRef = await openTab(h);
  h.onSend((call) => {
    if (call.method === "Emulation.setFocusEmulationEnabled") h.takeOver();
  });
  const clicked = await serveRequest(h.port, reqId(7), { op: "click", tabRef, target: { kind: "point", point: { x: 5, y: 6 } } }, 60_000, () => 0);
  await settle();
  assert.deepEqual(clicked, { kind: "refused", reason: "user_in_control" });
  assert.equal(h.sent.filter((c) => c.method.startsWith("Input.")).length, 0, "nothing reached the page");
  h.destroy();
});


test("a press that lands after the next lease stopped waiting for it never lets go of that lease's button", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let landPress: () => void = () => undefined;
  const pressInFlight = new Promise<void>((resolve) => (landPress = resolve));
  const h = harness({ hold: (call) => (isMouse("mousePressed")(call) && call.params["x"] === 12 ? pressInFlight : undefined) });
  const tabRef = await openTab(h);
  const leaseA = (await h.port.cdp(tabRef)) as CdpLease;
  const pressA = leaseA.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 12, y: 9, button: "left", clickCount: 1 }, reqId(30));
  await settle();
  // A's press is stuck on its way to the page; B waits for it at most HELD_RELEASE_WAIT_MS (before and after superseding A).
  let leased = false;
  const leaseB = h.port.cdp(tabRef).then((lease) => ((leased = true), lease));
  for (let i = 0; i < 5 && !leased; i += 1) {
    await settle();
    t.mock.timers.tick(HELD_RELEASE_WAIT_MS);
    await settle();
  }
  assert.ok(leased, "B stops waiting once the bound passes");
  const b = (await leaseB) as CdpLease;
  await b.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 80, y: 70, button: "left", clickCount: 1 }, reqId(31));
  const pressBAt = h.sent.findIndex((c) => isMouse("mousePressed")(c) && c.params["x"] === 80);
  // Now A's press finally lands, after B's press.
  landPress();
  await pressA;
  await settle();
  const after = h.sent.slice(pressBAt + 1).filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c));
  assert.deepEqual(after, [], "the outlived press's release waits: B's button stays held");
  b.end();
  await settle();
  const released = h.sent.slice(pressBAt + 1).filter((c) => isMouse("mouseReleased")(c) && c.params["buttons"] === 0);
  assert.equal(released.length, 1, "when B ends, the button is let go once");
  h.destroy();
});

test("a takeover while an agent press waits for its injection wake keeps the press off the page", async () => {
  let openWake: () => void = () => undefined;
  let gated = false;
  const h = harness({
    inject: async (_tabId, run, opts) => {
      if (opts?.kind === "any" || !gated) return run();
      await new Promise<void>((resolve) => (openWake = resolve));
      return run();
    },
  });
  const tabRef = await openTab(h);
  const lease = (await h.port.cdp(tabRef)) as CdpLease;
  gated = true;
  const press = lease.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 15, y: 25, button: "left", clickCount: 1 }, reqId(40));
  await settle();
  h.takeOver();
  openWake();
  const answer = await press;
  await settle();
  assert.deepEqual("kind" in answer ? { kind: answer.kind, reason: answer.reason } : answer, { kind: "refused", reason: "user_in_control" });
  assert.equal(h.sent.filter(isMouse("mousePressed")).length, 0, "the press never reached the page");
  assert.equal(h.sent.filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c)).length, 0, "nothing to let go of");
  h.destroy();
});

test("a key press that lands after the next lease stopped waiting is let go only when that lease ends", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let landKey: () => void = () => undefined;
  const keyInFlight = new Promise<void>((resolve) => (landKey = resolve));
  const h = harness({ hold: (call) => (isKey("keyDown")(call) && call.params["key"] === "a" ? keyInFlight : undefined) });
  const tabRef = await openTab(h);
  const leaseA = (await h.port.cdp(tabRef)) as CdpLease;
  const keyA = leaseA.send("Input.dispatchKeyEvent", { type: "keyDown", key: "a", code: "KeyA" }, reqId(50));
  await settle();
  let leased = false;
  const leaseB = h.port.cdp(tabRef).then((lease) => ((leased = true), lease));
  for (let i = 0; i < 5 && !leased; i += 1) {
    await settle();
    t.mock.timers.tick(HELD_RELEASE_WAIT_MS);
    await settle();
  }
  const b = (await leaseB) as CdpLease;
  await b.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Shift", code: "ShiftLeft" }, reqId(51));
  landKey();
  await keyA;
  await settle();
  assert.equal(h.sent.filter((c) => isKey("keyUp")(c)).length, 0, "no key is let go while B is live");
  b.end();
  await settle();
  const ups = h.sent.filter((c) => isKey("keyUp")(c)).map((c) => c.params["code"]).sort();
  assert.deepEqual(ups, ["KeyA", "ShiftLeft"], "when B ends, its key and the outlived one are let go");
  h.destroy();
});

test("a takeover while a key waits on the direct guest path keeps it off the page and off the CDP fallback", async () => {
  let openProbe: () => void = () => undefined;
  const h = harness({
    direct: async (_tabId, method) => {
      if (method !== "Input.dispatchKeyEvent") return false;
      // The focus probe is still answering; then the guest is found focused, so the key falls back to CDP.
      await new Promise<void>((resolve) => (openProbe = resolve));
      return false;
    },
  });
  const tabRef = await openTab(h);
  const lease = (await h.port.cdp(tabRef)) as CdpLease;
  const key = lease.send("Input.dispatchKeyEvent", { type: "keyDown", key: "x", code: "KeyX" }, reqId(60));
  await settle();
  h.takeOver();
  openProbe();
  const answer = await key;
  await settle();
  assert.deepEqual("kind" in answer ? { kind: answer.kind, reason: answer.reason } : answer, { kind: "refused", reason: "user_in_control" });
  assert.equal(h.sent.filter(isKey("keyDown")).length, 0, "the key never reached the page");
  h.destroy();
});

test("a late press of a disconnected port waits for the live lease of the port that replaced it", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let landPress: () => void = () => undefined;
  const pressInFlight = new Promise<void>((resolve) => (landPress = resolve));
  const h = harness({ hold: (call) => (isMouse("mousePressed")(call) && call.params["x"] === 12 ? pressInFlight : undefined) });
  const tabRef = await openTab(h);
  const leaseA = (await h.port.cdp(tabRef)) as CdpLease;
  const pressA = leaseA.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 12, y: 9, button: "left", clickCount: 1 }, reqId(70));
  await settle();
  // The connection drops and comes back: the old port ends its lease, a new port leases the same tab.
  h.port.dispose();
  const port2 = h.newPort();
  let leased = false;
  const leaseB = port2.cdp(tabRef).then((lease) => ((leased = true), lease));
  for (let i = 0; i < 5 && !leased; i += 1) {
    await settle();
    t.mock.timers.tick(HELD_RELEASE_WAIT_MS);
    await settle();
  }
  const b = (await leaseB) as CdpLease;
  await b.send("Input.dispatchMouseEvent", { type: "mousePressed", x: 80, y: 70, button: "left", clickCount: 1 }, reqId(71));
  const pressBAt = h.sent.findIndex((c) => isMouse("mousePressed")(c) && c.params["x"] === 80);
  landPress();
  await pressA;
  await settle();
  assert.deepEqual(h.sent.slice(pressBAt + 1).filter((c) => c.method === "Input.cancelDragging" || isMouse("mouseReleased")(c)), [], "B's button stays held");
  b.end();
  await settle();
  assert.equal(h.sent.slice(pressBAt + 1).filter((c) => isMouse("mouseReleased")(c)).length, 1, "when B ends, the button is let go once");
  h.destroy();
});
