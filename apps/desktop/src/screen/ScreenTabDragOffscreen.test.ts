import assert from "node:assert/strict";
import { test } from "node:test";
import type { AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import { serveRequest } from "./ScreenRelay.ts";

const ref = { threadId: "env:t", tabId: "tab", generation: 1 };
const id = (n: number) => `0123456789abcdef0123456789abcdef.host0123456789abcdef-1:${n}`;

// A horizontal list in a 1000 px wide viewport: card 11 sits at page x 900, card 22 at 1700. Scrolling card 22 into
// view moves the list by `scrollBy`, so card 11 moves left with it (off the viewport when the list moves past 900).
function horizontalList(scrollBy: number) {
  let scrollX = 0;
  const pageX: Record<number, number> = { 11: 900, 22: 1700 };
  const mouse: Array<[unknown, unknown, unknown]> = [];
  const lease = {
    async send(method: string, params: Record<string, unknown>, requestId?: string) {
      const receipt = requestId ? { receipt: { kind: "dispatched", requestId, ref, at: 1 } } : {};
      if (method === "DOM.scrollIntoViewIfNeeded") {
        const x = (pageX[params["backendNodeId"] as number] ?? 0) - scrollX;
        if (x < 0 || x >= 1000) scrollX += scrollBy;
        return { result: {}, ...receipt };
      }
      if (method === "DOM.getContentQuads") {
        const x = (pageX[params["backendNodeId"] as number] ?? 0) - scrollX;
        return { result: { quads: [[x - 10, 90, x + 10, 90, x + 10, 110, x - 10, 110]] } };
      }
      if (method === "Page.getLayoutMetrics") return { result: { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 1000, clientHeight: 800 } } };
      if (method === "Input.dispatchMouseEvent") mouse.push([params["type"], params["x"], params["y"]]);
      return { result: {}, ...receipt };
    },
    end() {},
  } as unknown as CdpLease;
  const port = { async cdp() { return lease; } } as unknown as AutomationPort;
  const drag = (n: number) =>
    serveRequest(port, id(n), { op: "drag", tabRef: ref, html5: false, steps: 2, from: { kind: "ref", elementRef: { backendNodeId: 11 } }, to: { kind: "ref", elementRef: { backendNodeId: 22 } } }, 10_000, () => 0);
  return { drag, mouse };
}

test("drag re-reads its start after scrolling the end into view and presses where the start is now", async () => {
  const list = horizontalList(800);
  const result = await list.drag(1);
  assert.equal(result.kind, "ok");
  const pressed = list.mouse.find(([type]) => type === "mousePressed");
  assert.deepEqual(pressed, ["mousePressed", 100, 100], "card 11 moved from x 900 to x 100 with the list");
  const released = list.mouse.find(([type]) => type === "mouseReleased");
  assert.deepEqual(released, ["mouseReleased", 900, 100]);
});

test("drag whose start scrolled out of view while its end scrolled in is refused before any mouse event", async () => {
  const list = horizontalList(1000);
  const result = await list.drag(2);
  assert.deepEqual(result, { kind: "refused", reason: "scrolled_not_in_viewport" });
  assert.deepEqual(list.mouse, [], "no dead drag went out");
});
