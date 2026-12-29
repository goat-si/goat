import assert from "node:assert/strict";
import { describe, it, test } from "node:test";
import * as GuestProtocol from "../GuestProtocol.ts";
import { agentInputOptionsForCdp, createGuestInput, HUMAN_INPUT_IDLE_MS } from "../Input.ts";
import { state } from "./testing/automationPorts.test.harness.ts";
import { createTabStore } from "../TabLife.ts";
import { composePopupAttachCleanup } from "../TabLifePopupHelpers.ts";
import {
  makeListenedWebContents,
  makeTestHostWebContents,
  makeTestPort,
} from "../../test-fixtures/previewTestkit.ts";
import { createAutomationLiveControl } from "./AutomationLiveControl.ts";
import { syntheticPopupTabState } from "./AutomationPopupBridge.ts";
import { readObservationCookies } from "./ObservationMetadata.ts";
import { buildObservationDraft, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { collectSafeInProcessFrameUrls, createOopifRouter, type FlattenedDebugger } from "./OopifRouting.ts";
import type { AutomationPort, AgentTabRef } from "./AutomationPort.ts";
import { recordScreenshotScale, toCssPoint, toLayoutCssPoint } from "../../screen/ScreenTabVerify.ts";
import { serveReadPageOp } from "../../screen/ScreenTabExtras.ts";

const url = "https://example.com/";
function tabState(tabId: string, webContentsId: number, title: string, controller: "human" | "agent", updatedAt: string) {
  return state(tabId, { webContentsId, navStatus: { kind: "Success", url, title }, controller, updatedAt });
}

type InputListener = (event: object, input: object) => void;

function guestInput(id: number) {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const input = createGuestInput({ port: kit.port, store, wallNow: kit.port.now });
  const guest = makeListenedWebContents(id);
  kit.setFromId(() => guest.webContents);
  const wc = guest.webContents as unknown as Electron.WebContents;
  return { kit, store, input, guest, wc };
}

describe("B7: co-driving residual races (wheel, popup input, cleanup)", () => {
  it("classifies mouseWheel CDP dispatch as wheel echo and absorbs only matching wheel echoes", async () => {
    const point = { kind: "wheel", x: 120, y: 240 } as const;
    const options = { kind: "wheel", echo: point } as const;
    const wheel = { type: "mouseWheel", x: 120, y: 240, deltaY: 180 };
    assert.deepEqual(agentInputOptionsForCdp("Input.dispatchMouseEvent", wheel), options);

    const { kit, store, input, guest, wc } = guestInput(77);
    const id = "tab_wheel";
    store.set(id, tabState(id, 77, "Wheel", "agent", store.nowIso()));
    Object.assign(wc, { hostWebContents: makeTestHostWebContents() });
    const detach = input.attach(id, wc);
    const listener = guest.ipcListeners.get(GuestProtocol.HUMAN_INPUT_CHANNEL) as InputListener | undefined;
    assert.ok(listener, "human-input listener must be attached");
    const controller = () => store.get().get(id)?.controller;
    const send = (event: object, delay = 0) => listener({}, { ...event, sentAt: kit.port.now() + delay });
    await input.withAgentInputInjection(id, async () => { send(point); }, options);
    assert.equal(controller(), "agent");

    // A real click during the wheel grace period still wins.
    send({ kind: "pointer", x: 300, y: 300, button: 0 }, 5);
    assert.equal(controller(), "human");
    assert.equal(input.isHumanControlling(id), true);
    kit.clock.advance(HUMAN_INPUT_IDLE_MS + 50);
    assert.equal(controller(), "none");
    assert.equal(input.isHumanControlling(id), false);
    send({ kind: "wheel", x: 500, y: 500 });
    assert.equal(controller(), "human");
    kit.clock.advance(HUMAN_INPUT_IDLE_MS + 50);

    // Five steps coalesce into exactly one echo.
    for (let i = 0; i < 5; i += 1) {
      await input.withAgentInputInjection(id, async () => undefined, options);
    }
    kit.clock.advance(300);
    send(point);
    assert.equal(controller(), "none");
    send(point, 1);
    assert.equal(controller(), "human");
    detach();
  });
  it("notes remote live-view wheel echoes so paired remote scrolling never self-revokes takeover", async () => {
    const noted: unknown[] = [];
    let settled: boolean | undefined;
    const sentCdp: Array<{ method: string; params?: Record<string, unknown> }> = [];
    const liveTab = {
      threadKey: "t-live", tabId: "tab-live", generation: 1, surfaceGeneration: 1,
      controller: "human", remoteHumanTakeover: true, closed: false, url, lastTouchAt: 0,
    };
    const liveState = tabState("tab-live", 91, "Live", "human", "2026-12-12T00:00:00.000Z");
    const liveControl = createAutomationLiveControl({
      threadKey: "t-live",
      isDisposed: () => false,
      agentTabs: new Map([["tab-live", liveTab as never]]),
      getSession: async () => ({
        devtoolsOpen: () => false,
        send: async (method: string, params?: Record<string, unknown>) => {
          sentCdp.push({ method, ...(params ? { params } : {}) });
          return {};
        },
        onEvent: () => () => undefined,
        close: () => undefined,
      }),
      tabs: {
        state: () => liveState,
        noteRemoteInput: (_tabId: string, echo: unknown) => {
          noted.push(echo);
          return (dispatched: boolean) => {
            settled = dispatched;
          };
        },
      } as never,
      endLease: () => undefined,
      emit: () => undefined,
      onTabControllerChanged: () => undefined,
      now: () => 10_000,
    } as never);
    const res = await liveControl.humanInput(
      { threadId: "t-live", tabId: "tab-live", generation: 1 },
      { type: "wheel", x: 150, y: 260, deltaX: 0, deltaY: 120, modifiers: 0 },
    );
    assert.ok(!("kind" in res), "wheel input should succeed under remote takeover");
    assert.deepEqual(noted, [{ kind: "wheel", x: 150, y: 260 }]);
    assert.equal(settled, true);
    assert.equal(sentCdp[0]?.method, "Input.dispatchMouseEvent");
    assert.equal(sentCdp[0]?.params?.["type"], "mouseWheel");
  });
  it("tracks human control on preload-less managed popups via main-process events and detaches cleanly", () => {
    const { kit, input, guest, wc } = guestInput(88);
    const id = "tab_main:popup:1";
    const controllerEvents: Array<[string, "human" | "none"]> = [];
    const unsubscribe = input.subscribePopupController((tab, ctrl) => controllerEvents.push([tab, ctrl]));
    const detach = input.attach(id, wc);
    const beforeMouse = guest.listeners.get("before-mouse-event") as InputListener | undefined;
    const beforeInput = guest.listeners.get("before-input-event") as InputListener | undefined;
    assert.ok(beforeMouse && beforeInput);
    const popup = {
      tabId: id, openerTabId: "tab_main", webContents: wc, url: "https://popup.example/login",
      title: "Popup", adopted: true, hidden: false, createdAt: "2026-12-12T00:00:00.000Z",
    } as unknown as Parameters<typeof syntheticPopupTabState>[0];
    const human = () => input.isHumanControlling(id);
    const controller = () => syntheticPopupTabState(popup, human() ? "human" : "agent")?.controller;
    assert.equal(human(), false);
    assert.equal(controller(), "agent");
    beforeMouse({ preventDefault: () => undefined }, { type: "mouseDown", button: "left", x: 10, y: 20 });
    assert.equal(human(), true);
    assert.deepEqual(controllerEvents, [[id, "human"]]);
    assert.equal(controller(), "human");
    kit.clock.advance(HUMAN_INPUT_IDLE_MS + 50);
    assert.equal(human(), false);
    assert.deepEqual(controllerEvents, [[id, "human"], [id, "none"]]);
    beforeInput({ preventDefault: () => undefined }, {
      type: "keyDown", key: "a", code: "KeyA", isComposing: false, meta: false, control: false, alt: false, shift: false,
    });
    assert.equal(human(), true);

    const order: string[] = [];
    const cleanup = composePopupAttachCleanup(
      () => order.push("disposeDialogs"),
      { detachControlSession: async () => { order.push("detachControl"); } },
      88,
      () => {
        order.push("detachInput");
        detach();
      },
    );
    cleanup();
    unsubscribe();
    assert.deepEqual(order, ["disposeDialogs", "detachInput", "detachControl"]);
    assert.equal(human(), false);
  });
});

test("B6 Canvas DPR & pinch-zoom visualViewport: toCssPoint scales screenshot coords accurately", () => {
  const port = {} as AutomationPort;
  const tabRef: AgentTabRef = { threadId: "t1", tabId: "tab-canvas", generation: 2 };
  const record = (scale: number, offsetX: number, offsetY: number) =>
    recordScreenshotScale(port, tabRef, 2880, 1800, 1440, 900, {
      scale, offsetX, offsetY, width: 1440 / scale, height: 900 / scale,
    });
  record(1, 0, 0);
  const point = { x: 400, y: 300 };
  assert.deepEqual(toCssPoint(port, tabRef, { ...point, coordinateSpace: "screenshot" }), { x: 200, y: 150 });
  assert.deepEqual(toCssPoint(port, tabRef, { ...point, coordinateSpace: "css" }), point);

  // Only layout hit testing includes the pinch-zoom viewport offset.
  record(2, 120, 80);
  const center = { x: 1440, y: 900, coordinateSpace: "screenshot" } as const;
  assert.deepEqual(toCssPoint(port, tabRef, center), { x: 360, y: 225 });
  assert.deepEqual(toLayoutCssPoint(port, tabRef, center), { x: 480, y: 305 });
});

test("B6 Lit / nested open + closed Shadow DOM with <slot>: buildObservationDraft and tab.read() return complete composed text", async () => {
  const strings = [""];
  const s = (value: string) => strings.push(value) - 1;
  const url = "https://lit.example/";
  const title = "Lit Page";
  const viewport = { width: 1280, height: 800 };
  const names = [
    "#document", "MY-CARD", "#document-fragment", "H2", "#text", "SLOT", "SPAN", "#text",
    "CLOSED-HOST", "#document-fragment", "BUTTON", "#text",
  ];
  const nodeIndex = [1, 3, 4, 6, 7, 8, 10, 11];
  const nodeValue = [-1, -1, -1, -1, s("Lit Header"), -1, -1, s("Slotted Light Content"), -1, -1, -1, s("Closed Action")];
  const nodes = {
    parentIndex: [-1, 0, 1, 2, 3, 2, 1, 6, 0, 8, 9, 10],
    nodeType: [9, 1, 11, 1, 3, 1, 1, 3, 1, 11, 1, 3],
    nodeName: names.map(s), nodeValue, attributes: names.map(() => []),
    backendNodeId: [1, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20],
    shadowRootType: { index: [2, 9], value: [s("open"), s("closed")] },
  };
  const layout = {
    nodeIndex, text: nodeIndex.map((i) => nodeValue[i]!),
    styles: nodeIndex.map(() => ["visible", "block", "1", "0", "normal", "none", "auto"].map(s)),
    bounds: [
      [0, 0, 400, 200], [10, 10, 200, 30], [10, 10, 200, 30], [10, 50, 250, 24],
      [10, 50, 250, 24], [10, 90, 200, 40], [10, 90, 120, 36], [10, 90, 120, 36],
    ],
  };
  const document = { frameId: s("main"), documentURL: s(url), title: s(title), nodes, layout };
  const tabRef = { threadId: "t1", tabId: "tab-lit", generation: 1 };
  const { draft } = buildObservationDraft({
    ref: tabRef, surfaceGeneration: 1, title, viewport, ax: [], isSensitiveField: () => false,
    frameTree: { frame: { id: "main", url } },
    snapshot: { strings, documents: [document] },
  });
  const port = {
    observe: async () => ({
      version: 1, ref: tabRef, surfaceGeneration: 1, url, title, viewport: { ...viewport, scrollX: 0, scrollY: 0 },
      frames: draft.frames, elements: draft.elements, omitted: { total: 0, byReason: {} }, truncated: false,
    }),
  } as unknown as AutomationPort;
  const read = await serveReadPageOp({
    port, tabRef, id: "req-read", request: { op: "read_page", tabRef },
    deadline: Date.now() + 5_000, now: Date.now, maxReplyBytes: 256 * 1024,
  });
  assert.equal(read.kind, "ok");
  const texts = draft.elements.map((e) => e.text ?? e.name ?? "").join(" | ");
  const { text } = read.value as { text: string };
  for (const expected of ["Lit Header", "Slotted Light Content", "Closed Action"]) {
    assert.ok(texts.includes(expected), texts);
    assert.ok(text.includes(expected), text);
  }
});

function frameSnapshot(frames: Array<{ id: string; url: string }>): DomSnapshot {
  const strings = [""];
  const documents = frames.map(({ id, url }) => ({
    documentURL: strings.push(url) - 1, frameId: strings.push(id) - 1,
    nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] },
  }));
  return { strings, documents };
}

describe("P0 #1 (BD-216 / BD-201): Cookie httpOnly preservation & cross-origin frame cookies", () => {
  it("preserves boolean httpOnly on readObservationCookies and supports multiple frame URLs", async () => {
    const urls = ["https://top.example/app", "https://widget.example/embed"];
    const cookies = [
      { name: "sid", value: "AbCdEf1234567890", httpOnly: true },
      { name: "theme", value: "dark-mode-pref", httpOnly: false },
      { name: "legacy", value: "xyz1234567890" },
    ];
    const sentUrls: unknown[] = [];
    const res = await readObservationCookies(async (method, params) => {
      assert.equal(method, "Network.getCookies");
      sentUrls.push(params["urls"]);
      return { cookies: structuredClone(cookies) };
    }, [...urls]);
    assert.equal(res.cookiesComplete, true);
    assert.deepEqual(sentUrls[0], urls);
    assert.deepEqual(res.cookies, cookies);
  });
  it("collects cookies from stitched non-sensitive OOPIF sessions and safe in-process child frame URLs", async () => {
    const frame = { id: "main", url: "https://top.example/" };
    const widget = { id: "child-inproc", parentId: "main", url: "https://widget.example/frame" };
    const sensitive = { id: "child-sens", parentId: "main", url: "https://accounts.google.com/auth" };
    const tree: FrameTreeNode = { frame, childFrames: [{ frame: widget }, { frame: sensitive }] };
    const safeUrls = collectSafeInProcessFrameUrls(frameSnapshot([frame, widget, sensitive]), tree);
    assert.ok(safeUrls.includes(widget.url));
    assert.ok(!safeUrls.includes(sensitive.url));

    const child = { id: "oopif-frame-1", parentId: "main", url: "https://embed.example/panel" };
    const cookie = { name: "embed_sid", value: "OopifSecretCookie98765", httpOnly: true };
    const router = createOopifRouter();
    let msgListener: ((event: unknown, method: string, params: unknown, sessionId?: string) => void) | undefined;
    const dbg: FlattenedDebugger = {
      on(_ev, listener) {
        msgListener = listener;
      },
      off() {
        msgListener = undefined;
      },
      async sendCommand(method, params, sessionId) {
        if (method === "Target.setAutoAttach" && params?.["autoAttach"] === true) {
          msgListener?.({}, "Target.attachedToTarget", {
            sessionId: "oopif-sess-1",
            targetInfo: { targetId: child.id, type: "iframe", url: child.url, parentFrameId: frame.id },
          });
          return {};
        }
        if (method === "DOM.getFrameOwner") return { backendNodeId: 10 };
        if (method === "DOM.describeNode") return { node: { attributes: ["id", "embed"] } };
        if (method === "DOM.getBoxModel") return { model: { content: [0, 0, 200, 0, 200, 100, 0, 100] } };
        if (sessionId === "oopif-sess-1") {
          if (method === "DOMSnapshot.captureSnapshot") return frameSnapshot([child]);
          if (method === "Accessibility.getFullAXTree") return { nodes: [] };
          if (method === "Page.getFrameTree") return { frameTree: { frame: child } };
        }
        if (method === "Network.getCookies") return { cookies: [{ ...cookie }] };
        return {};
      },
    };
    const stitcher = router.createOopifStitcher("tab-oopif", dbg, { frame, childFrames: [{ frame: child }] });
    const stitched = await stitcher({
      ref: { threadId: "thr-oopif", tabId: "tab-oopif", generation: 1 },
      surfaceGeneration: 1, url: frame.url, title: "Top", elements: [],
      frames: [
        { frameId: frame.id, parentFrameId: null, url: frame.url },
        { frameId: child.id, parentFrameId: frame.id, omitted: "cross_origin" },
      ],
    });
    assert.deepEqual(stitched.cookies, [cookie]);
  });
});
