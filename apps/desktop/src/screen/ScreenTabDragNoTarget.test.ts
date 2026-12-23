import assert from "node:assert/strict";
import { test } from "node:test";
import type { AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import { runWithDragIntercept } from "../preview/automation/AutomationLeaseHelpers.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { executeDragSequence } from "./ScreenTabDrag.ts";

const ref = { threadId: "env:t", tabId: "tab", generation: 1 };
const id = (n: number) => `0123456789abcdef0123456789abcdef.host0123456789abcdef-1:${n}`;
const dispatched = (requestId: string) => ({ kind: "dispatched" as const, requestId, ref, at: 1 });

function syntheticDrag(pageAnswer: unknown) {
  return runWithDragIntercept({
    session: {
      send: async (method: string) => (method === "Runtime.evaluate" ? { result: { value: pageAnswer } } : {}),
      onEvent: () => () => undefined,
    } as never,
    admit: () => null,
    reserve: () => ({ kind: "new" }) as never,
    settle: (_id: string, receipt: unknown) => receipt as never,
    checkMutationAllowed: () => null,
    latchUnknown: () => undefined,
    ref,
    now: () => 1,
    run: async (state: { readonly dispatchSyntheticHtml5Drag?: (from: unknown, to: unknown, text: string, requestId: string) => Promise<unknown> }) => (state.dispatchSyntheticHtml5Drag ? state.dispatchSyntheticHtml5Drag({ x: 1, y: 1 }, { x: 5, y: 5 }, "", id(1)) : null),
  } as never);
}

test("the synthetic HTML5 drag reports when the page found nothing to drag from or drop on", async () => {
  const none = (await syntheticDrag({ ok: false })) as { result: { dropped?: boolean } };
  assert.equal(none.result.dropped, false);
  const ran = (await syntheticDrag({ ok: true })) as { result: { dropped?: boolean } };
  assert.equal(ran.result.dropped, true);
});

// A 1000 x 800 viewport; the lease records mouse events and answers the synthetic drag with `dropped`.
function dragLease(dropped: boolean) {
  const mouse: unknown[] = [];
  const lease = {
    async send(method: string, params: Record<string, unknown>, requestId?: string) {
      if (method === "Page.getLayoutMetrics") return { result: { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 1000, clientHeight: 800 } } };
      if (method === "Input.dispatchMouseEvent") mouse.push(params["type"]);
      return { result: {}, ...(requestId ? { receipt: dispatched(requestId) } : {}) };
    },
    withDragIntercept: (run: (state: unknown) => Promise<unknown>) =>
      run({
        wasIntercepted: () => false,
        dispatchIntercepted: async () => ({ result: {} }),
        dispatchSyntheticHtml5Drag: async (_from: unknown, _to: unknown, _text: string, requestId: string) => ({ result: { dropped }, receipt: dispatched(requestId) }),
      }),
    end() {},
  } as unknown as CdpLease;
  const port = { async cdp() { return lease; } } as unknown as AutomationPort;
  return { port, mouse };
}

test("an HTML5 drag whose page found no source or target answers suspected_noop, not a plain ok", async () => {
  const { port, mouse } = dragLease(false);
  const result = await serveRequest(port, id(2), { op: "drag", tabRef: ref, html5: true, from: { x: 100, y: 100 }, to: { x: 300, y: 100 } }, 10_000, () => 0);
  assert.equal(result.kind, "ok");
  assert.deepEqual((result as { value?: { _verification?: unknown } }).value?._verification, { verdict: "suspected_noop", evidence: ["observed:no_drag_target"] });
  assert.ok(mouse.includes("mouseReleased"), "the button is let go");
  const ok = await serveRequest(dragLease(true).port, id(3), { op: "drag", tabRef: ref, html5: true, from: { x: 100, y: 100 }, to: { x: 300, y: 100 } }, 10_000, () => 0);
  assert.equal((ok as { value?: { _verification?: { verdict?: string } } }).value?._verification?.verdict, undefined);
});

test("a coordinate drag that ends outside the viewport is refused before any mouse event", async () => {
  const { port, mouse } = dragLease(true);
  const result = await serveRequest(port, id(4), { op: "drag", tabRef: ref, html5: false, from: { x: 100, y: 100 }, to: { x: 1400, y: 100 } }, 10_000, () => 0);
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
  const drag = sent.filter((step) => step.method === "Input.dispatchDragEvent").map((step) => [step.params["type"], step.params["x"], step.params["y"]]);
  assert.deepEqual(drag, [["dragEnter", 200, 90], ["dragOver", 200, 90], ["drop", 200, 90]]);
});
