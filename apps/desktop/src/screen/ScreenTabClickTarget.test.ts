// Live retro 2026-12-11 (B2-1): a click on a ref that is clipped by its scroll container, outside the viewport or
// covered is refused before any mouse event goes out (nothing sent), instead of an unknown, possibly landed outcome.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { CLICK_TARGET_SCRIPT, FRAME_HOST_SCRIPT } from "../preview/automation/ClickTargetProbe.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-click-target";
const reqId = (n: number) => `${EPOCH}.click-target:${n}`;

type ProbeAnswer = "visible" | "not_in_viewport" | "occluded" | "unknown" | "unavailable";

async function setup(opts: { readonly probe?: ProbeAnswer; readonly quadTop?: number; readonly scrollMoves?: boolean; readonly frameId?: string }) {
  const store = createTabStore(makeTestPort("darwin").port);
  const sent: Array<{ readonly method: string; readonly params: Record<string, unknown> }> = [];
  const probes: Array<{ readonly backendNodeId: number; readonly point?: { readonly x: number; readonly y: number }; readonly hostPoint?: { readonly x: number; readonly y: number }; readonly frameId?: string }> = [];
  let top = opts.quadTop ?? 100;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-click",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const state: DesktopPreviewTabState = {
          tabId: runtimeTabId, webContentsId: 701, navStatus: { kind: "Success", url, title: "List" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
          audioMuted: false, audible: false, controller: "none", capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
        };
        store.set(runtimeTabId, state);
        store.emitIfCurrent(runtimeTabId, state);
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
      ...(opts.probe !== undefined
        ? {
            probeClickTarget: async (_tabId: string, backendNodeId: number, probeOpts?: { readonly frameId?: string; readonly point?: { readonly x: number; readonly y: number }; readonly hostPoint?: { readonly x: number; readonly y: number } }) => {
              probes.push({ backendNodeId, ...(probeOpts?.point ? { point: probeOpts.point } : {}), ...(probeOpts?.hostPoint ? { hostPoint: probeOpts.hostPoint } : {}), ...(probeOpts?.frameId ? { frameId: probeOpts.frameId } : {}) });
              return opts.probe as ProbeAnswer;
            },
          }
        : {}),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method: string, params: Record<string, unknown>) => {
          sent.push({ method, params });
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "Page.getLayoutMetrics") return { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 800, clientHeight: 600 } };
          if (method === "DOM.scrollIntoViewIfNeeded" && opts.scrollMoves) top -= 40;
          if (method === "DOM.getContentQuads") return { quads: [[10, top, 110, top, 110, top + 20, 10, top + 20]] };
          return {};
        },
      }),
    },
  });
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(1), url: "https://example.com/list" })) as AgentTabRef;
  const click = (n: number) =>
    serveExtendedTabOp({
      port, op: "click", id: reqId(n), tabRef: ref,
      request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 77, ...(opts.frameId ? { frameId: opts.frameId } : {}) } } },
      deadline: Date.now() + 60_000, now: () => Date.now(), maxReplyBytes: 65_536,
    });
  const mouseEvents = () => sent.filter((each) => each.method === "Input.dispatchMouseEvent").length;
  return { click, mouseEvents, probes, sent, destroy: () => ports.destroy() };
}

test("a click on a ref its scroll container clips is refused not_in_viewport and no mouse event goes out", async () => {
  const h = await setup({ probe: "not_in_viewport" });
  const outcome = await h.click(2);
  assert.deepEqual(outcome, { kind: "refused", reason: "not_in_viewport" });
  assert.equal(h.mouseEvents(), 0, "no mousemove, press or release after the hit test refused");
  assert.deepEqual(h.probes, [{ backendNodeId: 77, point: { x: 60, y: 110 } }], "the probe checks the exact point the click would use");
  h.destroy();
});

test("a click on a covered ref is refused occluded and nothing is sent", async () => {
  const h = await setup({ probe: "occluded" });
  assert.deepEqual(await h.click(2), { kind: "refused", reason: "occluded" });
  assert.equal(h.mouseEvents(), 0);
  h.destroy();
});

test("when the scroll into view moved the page, a still clipped target reports the scroll and no click", async () => {
  const h = await setup({ probe: "not_in_viewport", scrollMoves: true });
  assert.deepEqual(await h.click(2), { kind: "refused", reason: "scrolled_not_in_viewport" });
  assert.equal(h.mouseEvents(), 0, "the click never went out");
  assert.equal(h.sent.filter((each) => each.method === "DOM.scrollIntoViewIfNeeded").length, 1, "the scroll did");
  h.destroy();
});

test("a frame target is checked inside its frame and against the top document at the click point", async () => {
  const h = await setup({ probe: "occluded", frameId: "child-frame" });
  assert.deepEqual(await h.click(2), { kind: "refused", reason: "occluded" });
  assert.deepEqual(h.probes, [{ backendNodeId: 77, frameId: "child-frame", hostPoint: { x: 60, y: 110 } }]);
  assert.equal(h.mouseEvents(), 0);
  h.destroy();
  const below = await setup({ probe: "unknown", frameId: "child-frame", quadTop: 900 });
  assert.deepEqual(await below.click(2), { kind: "refused", reason: "not_in_viewport" }, "the top-level viewport check covers frames too");
  below.destroy();
});

test("a visible ref is clicked as before", async () => {
  const h = await setup({ probe: "visible" });
  const outcome = await h.click(2);
  assert.equal(outcome.kind, "ok");
  assert.equal(h.mouseEvents(), 3, "move, press and release");
  h.destroy();
});

test("without the probe, a click point outside the layout viewport is refused not_in_viewport unsent", async () => {
  const below = await setup({ quadTop: 900 });
  assert.deepEqual(await below.click(2), { kind: "refused", reason: "not_in_viewport" });
  assert.equal(below.mouseEvents(), 0);
  below.destroy();
  const unknown = await setup({ probe: "unavailable", quadTop: -300 });
  assert.deepEqual(await unknown.click(2), { kind: "refused", reason: "not_in_viewport" }, "an unavailable probe falls back to the viewport check");
  unknown.destroy();
  const inside = await setup({ probe: "unknown", quadTop: 100 });
  assert.equal((await inside.click(2)).kind, "ok", "an unknown hit test inside the viewport keeps today's click");
  assert.equal(inside.mouseEvents(), 3);
  inside.destroy();
});

// --- The isolated-world script itself, against a minimal fake DOM. ---

test("probeClickTarget resolves the node into an isolated world, so page-defined getters never run during the probe", async () => {
  const { createAutomationDomHelpers } = await import("../preview/automation/AutomationDomHelpers.ts");
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params: Record<string, unknown> = {}) => {
      sent.push({ method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 91 };
      if (method === "DOM.resolveNode") return params["executionContextId"] === 91 ? { object: { objectId: "iso-77" } } : { object: { objectId: "page-77" } };
      if (method === "Runtime.callFunctionOn") return { result: { value: params["objectId"] === "iso-77" ? "not_in_viewport" : "visible" } };
      return {};
    },
  }) as never);
  assert.equal(await helpers.probeClickTarget("tab-1", 77, { point: { x: 60, y: 900 } }), "not_in_viewport");
  const call = sent.find((c) => c.method === "Runtime.callFunctionOn");
  assert.equal(call?.params["objectId"], "iso-77", "the hit test runs on the isolated-world handle");
  assert.deepEqual(call?.params["arguments"], [{ value: 60 }, { value: 900 }]);
  assert.equal(sent.some((c) => c.method === "Runtime.evaluate"), false, "nothing is evaluated in the page's world");
  assert.deepEqual(sent.at(-1), { method: "Runtime.releaseObject", params: { objectId: "iso-77" } });
  // A frame target names its own frame and hit-tests its box center.
  sent.length = 0;
  await helpers.probeClickTarget("tab-1", 77, { frameId: "child-frame" });
  assert.equal(sent.find((c) => c.method === "Page.createIsolatedWorld")?.params["frameId"], "child-frame");
  assert.deepEqual(sent.find((c) => c.method === "Runtime.callFunctionOn")?.params["arguments"], [{ value: null }, { value: null }]);
});

test("a frame target the frame calls visible is still occluded when a top-document overlay covers the click point", async () => {
  const { createAutomationDomHelpers } = await import("../preview/automation/AutomationDomHelpers.ts");
  const calls: Array<{ frame: string | undefined; method: string; params: Record<string, unknown> }> = [];
  let topHit = "occluded";
  const helpers = createAutomationDomHelpers(async (_tabId: string, frameId?: string) => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params: Record<string, unknown> = {}) => {
      calls.push({ frame: frameId, method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "top-frame" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: frameId ? 5 : 6 };
      if (method === "DOM.resolveNode") return { object: { objectId: "iso-node" } };
      if (method === "Runtime.callFunctionOn") return { result: { value: "visible" } };
      if (method === "Runtime.evaluate" && params["contextId"] === 6) return { result: { value: topHit } };
      return {};
    },
  }) as never);
  assert.equal(await helpers.probeClickTarget("tab-1", 77, { frameId: "child-frame", hostPoint: { x: 300, y: 200 } }), "occluded");
  const top = calls.find((c) => c.method === "Runtime.evaluate");
  assert.equal(top?.frame, undefined, "the overlay check runs in the top document");
  assert.match(String(top?.params["expression"]), /\)\(300, 200\)$/);
  topHit = "visible";
  assert.equal(await helpers.probeClickTarget("tab-1", 77, { frameId: "child-frame", hostPoint: { x: 300, y: 200 } }), "visible");
});

test("the frame-host script accepts only a frame element at the point", () => {
  const run = (hit: { tagName: string } | null, x = 10, y = 10) =>
    (new Function("window", "document", `return (${FRAME_HOST_SCRIPT});`) as (w: unknown, d: unknown) => (x: number, y: number) => string)(
      { innerWidth: 800, innerHeight: 600 },
      { elementFromPoint: () => hit },
    )(x, y);
  assert.equal(run({ tagName: "IFRAME" }), "visible");
  assert.equal(run({ tagName: "BUTTON" }), "occluded", "a dialog button over the frame");
  assert.equal(run({ tagName: "IFRAME" }, 10, 900), "not_in_viewport");
});

interface FakeEl {
  nodeType: number; tagName: string; isConnected: boolean; parentNode: FakeEl | null; shadowRoot?: null;
  rect: { left: number; top: number; right: number; bottom: number; width: number; height: number };
  overflow: string; getBoundingClientRect(): FakeEl["rect"];
}
const el = (parent: FakeEl | null, left: number, top: number, width: number, height: number, overflow = "visible"): FakeEl => {
  const rect = { left, top, right: left + width, bottom: top + height, width, height };
  return { nodeType: 1, tagName: "DIV", isConnected: true, parentNode: parent, rect, overflow, getBoundingClientRect: () => rect };
};
function runScript(target: FakeEl, hit: FakeEl | null, point: { x: number; y: number } | null) {
  const fakeWindow = { innerWidth: 800, innerHeight: 600 };
  const fakeDocument = { elementFromPoint: () => hit };
  const getComputedStyle = (node: FakeEl) => ({ overflowX: node.overflow, overflowY: node.overflow });
  const build = new Function("window", "document", "getComputedStyle", `return (${CLICK_TARGET_SCRIPT});`) as (
    w: unknown, d: unknown, g: unknown,
  ) => (this: FakeEl, px: number | null, py: number | null) => string;
  return build(fakeWindow, fakeDocument, getComputedStyle).call(target, point?.x ?? null, point?.y ?? null);
}

test("the hit-test script tells visible, clipped, offscreen and covered targets apart", () => {
  const body = el(null, 0, 0, 800, 2000);
  const list = el(body, 0, 100, 300, 200, "auto");
  const shownRow = el(list, 0, 120, 300, 30);
  const clippedRow = el(list, 0, 350, 300, 30);
  const label = el(shownRow, 10, 125, 50, 20);
  const overlay = el(body, 0, 0, 800, 600);
  assert.equal(runScript(shownRow, label, null), "visible", "a hit inside the target");
  assert.equal(runScript(label, shownRow, null), "visible", "a hit on an unclipped ancestor (pointer-events: none child)");
  assert.equal(runScript(clippedRow, body, null), "not_in_viewport", "the scroll container clips the row; the hit is an ancestor");
  assert.equal(runScript(shownRow, overlay, null), "occluded", "an unrelated element covers the row");
  assert.equal(runScript(clippedRow, overlay, null), "not_in_viewport", "clipped wins over covered");
  assert.equal(runScript(shownRow, shownRow, { x: 50, y: 700 }), "not_in_viewport", "a point below the viewport");
  assert.equal(runScript(el(body, 0, 0, 0, 0), body, null), "unknown", "a box-less node keeps today's path");
});

