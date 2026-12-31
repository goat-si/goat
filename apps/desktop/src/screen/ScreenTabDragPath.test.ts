import assert from "node:assert/strict";
import { test } from "node:test";
import type { AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import { runWithDragIntercept } from "../preview/automation/AutomationLeaseHelpers.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { executeDragSequence } from "./ScreenTabDrag.ts";
import { parsePointArray } from "./ScreenTabInput.ts";

const ref = { threadId: "env:t", tabId: "tab", generation: 1 };
const id = (n: number) => `0123456789abcdef0123456789abcdef.host0123456789abcdef-1:${n}`;
const dispatched = (requestId: string) => ({ kind: "dispatched" as const, requestId, ref, at: 1 });

const from = { x: 100, y: 100 };
const card = (backendNodeId: number) => ({ kind: "ref", elementRef: { backendNodeId } });
const cards = { from: card(11), to: card(22), steps: 2 };

// In a horizontal list, scrolling card 22 into view can move card 11 out of the viewport.
async function drag(n: number, request: object, { scrollBy = 0, dropped = true } = {}) {
  let scrollX = 0;
  const pageX: Record<number, number> = { 11: 900, 22: 1700, 33: 1200 };
  const mouse: Array<[unknown, unknown, unknown]> = [];
  const lease = {
    async send(method: string, params: Record<string, unknown>, requestId?: string) {
      if (method === "Page.getLayoutMetrics" && !("path" in request)) return { result: { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 1000, clientHeight: 800 } } };
      if (method === "DOM.scrollIntoViewIfNeeded" || method === "DOM.getContentQuads") {
        const x = (pageX[Number(params["backendNodeId"])] ?? 0) - scrollX;
        if (method === "DOM.getContentQuads") return { result: { quads: [[x - 10, 90, x + 10, 90, x + 10, 110, x - 10, 110]] } };
        if (x < 0 || x >= 1000) scrollX += scrollBy;
      }
      if (method === "Input.dispatchMouseEvent") mouse.push([params["type"], params["x"], params["y"]]);
      return { result: {}, ...(requestId ? { receipt: dispatched(requestId) } : {}) };
    },
    withDragIntercept: scrollBy || "path" in request ? undefined : (run: (state: unknown) => Promise<unknown>) =>
      run({
        wasIntercepted: () => false,
        dispatchIntercepted: async () => ({ result: {} }),
        dispatchSyntheticHtml5Drag: async (_from: unknown, _to: unknown, _text: string, requestId: string) =>
          ({ result: { dropped }, receipt: dispatched(requestId) }),
      }),
    end() {},
  };
  // The list draws its rows into other elements once it has scrolled.
  const querySelector = async (_ref: unknown, selector: string) => ({ backendNodeId: selector.endsWith("nth=1") ? null : scrollX === 0 ? 11 : 33 });
  const port = { cdp: async () => lease, querySelector } as unknown as AutomationPort;
  const result = await serveRequest(port, id(n), { op: "drag", tabRef: ref, html5: false, ...request }, 10_000, () => 0);
  return { result, mouse };
}

test("drag with steps and a three point path sends each waypoint", async () => {
  const path = [{ x: 1, y: 2 }, { x: 12, y: 15 }, { x: 20, y: 3 }];
  const { result, mouse } = await drag(1, { path, steps: 4 });
  assert.equal(result.kind, "ok");
  assert.deepEqual(mouse, [
    ["mouseMoved", 1, 2], ["mousePressed", 1, 2], ["mouseMoved", 12, 15], ["mouseMoved", 20, 3], ["mouseReleased", 20, 3],
  ]);
});

test("drag path parsing preserves screenshot coordinate spaces", () => {
  const points = [{ x: 1, y: 2, coordinateSpace: "screenshot" }, { x: 3, y: 4 }];
  assert.deepEqual(parsePointArray(structuredClone(points)), points);
});

test("drag re-reads its start after scrolling the end into view and presses where the start is now", async () => {
  const { result, mouse } = await drag(1, cards, { scrollBy: 800 });
  assert.equal(result.kind, "ok");
  assert.deepEqual(mouse.find(([type]) => type === "mousePressed"), ["mousePressed", 100, 100], "card 11 moved from x 900 to x 100");
  assert.deepEqual(mouse.find(([type]) => type === "mouseReleased"), ["mouseReleased", 900, 100]);
});

test("drag looks its end up after its start was scrolled into view", async () => {
  const { result, mouse } = await drag(5, { from: card(22), to: { kind: "selector", selector: "[data-row='7']" }, steps: 1 }, { scrollBy: 800 });
  assert.equal(result.kind, "ok");
  assert.deepEqual(mouse.at(-1), ["mouseReleased", 400, 100]);
});

test("drag whose start scrolled out of view while its end scrolled in is refused before any mouse event", async () => {
  const { result, mouse } = await drag(2, cards, { scrollBy: 1000 });
  assert.deepEqual(result, { kind: "refused", reason: "scrolled_not_in_viewport" });
  assert.deepEqual(mouse, [], "no dead drag went out");
});

test("the synthetic HTML5 drag reports when the page found nothing to drag from or drop on", async () => {
  for (const ok of [false, true]) {
    const answer = await runWithDragIntercept({
      session: {
        send: async (method: string) => method === "Runtime.evaluate" ? { result: { value: { ok } } } : {},
        onEvent: () => () => undefined,
      } as never,
      admit: () => null,
      reserve: () => ({ kind: "new" }) as never,
      settle: (_id: string, receipt: unknown) => receipt as never,
      checkMutationAllowed: () => null,
      latchUnknown: () => undefined,
      ref,
      now: () => 1,
      run: async (state: { dispatchSyntheticHtml5Drag: (from: unknown, to: unknown, text: string, id: string) => Promise<unknown> }) =>
        state.dispatchSyntheticHtml5Drag({ x: 1, y: 1 }, { x: 5, y: 5 }, "", id(1)),
    } as never);
    assert.equal((answer as { result: { dropped?: boolean } }).result.dropped, ok);
  }
});

test("an HTML5 drag whose page found no source or target answers suspected_noop, not a plain ok", async () => {
  const request = { from, to: { x: 300, y: 100 }, html5: true };
  const { result, mouse } = await drag(2, request, { dropped: false });
  assert.equal(result.kind, "ok");
  assert.deepEqual((result.value as { _verification?: unknown })?._verification, {
    verdict: "suspected_noop", evidence: ["observed:no_drag_target"],
  });
  assert.ok(mouse.some(([type]) => type === "mouseReleased"), "the button is let go");
  const { result: ok } = await drag(3, request);
  assert.equal((ok as { value?: { _verification?: { verdict?: string } } }).value?._verification?.verdict, undefined);
});

test("a coordinate drag that ends outside the viewport is refused before any mouse event", async () => {
  const { result, mouse } = await drag(4, { from, to: { x: 1400, y: 100 } });
  assert.deepEqual(result, { kind: "refused", reason: "not_in_viewport" });
  assert.deepEqual(mouse, []);
});

test("a drag holds the left button on every move, so Chromium starts it, and enters at the drop point", async () => {
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  const outcome = await executeDragSequence({
    lease: {} as CdpLease,
    waypoints: [{ x: 10, y: 20 }, { x: 60, y: 20 }, { x: 200, y: 90 }],
    html5Drag: { text: "card" },
    allowIntercept: true,
    id: "final",
    stepId: (suffix) => suffix,
    sendStep: async (method, params, requestId) => {
      sent.push({ method, params });
      return { receipt: dispatched(requestId) };
    },
    noteEffect: () => ({ receipt: dispatched("noted") }),
  });
  assert.equal(outcome.kind, "ok");
  const mouse = sent.filter((step) => step.method === "Input.dispatchMouseEvent").map((step) => step.params);
  assert.deepEqual(mouse.map((params) => [params["type"], params["button"], params["buttons"]]), [
    ["mouseMoved", undefined, undefined],
    ["mousePressed", "left", 1],
    ["mouseMoved", "left", 1],
    ["mouseMoved", "left", 1],
    ["mouseReleased", "left", undefined],
  ]);
  // The fallback without interception: the source is not a drop target.
  const dragEvents = sent.filter((step) => step.method === "Input.dispatchDragEvent").map((step) => [step.params["type"], step.params["x"], step.params["y"]]);
  assert.deepEqual(dragEvents, [["dragEnter", 200, 90], ["dragOver", 200, 90], ["drop", 200, 90]]);
});
