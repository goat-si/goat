import assert from "node:assert/strict";
import { test } from "node:test";
import type { AutomationPort, CdpLease } from "../preview/automation/AutomationPort.ts";
import { serveRequest } from "./ScreenRelay.ts";

const ref = { threadId: "env:t", tabId: "tab", generation: 1 };
test("drag with steps and a three point path sends each waypoint", async () => {
  const events: Array<Record<string, unknown>> = [];
  const lease = {
    async send(method: string, params: Record<string, unknown>, requestId?: string) {
      if (method === "Input.dispatchMouseEvent") events.push(params);
      return { result: {}, ...(requestId ? { receipt: { kind: "dispatched", requestId, ref, at: 1 } } : {}) };
    },
    end() {},
  } as unknown as CdpLease;
  const port = { async cdp() { return lease; } } as unknown as AutomationPort;
  const result = await serveRequest(port, "0123456789abcdef0123456789abcdef.host0123456789abcdef-1:1", { op: "drag", tabRef: ref, html5: false, steps: 4, path: [{ x: 1, y: 2 }, { x: 12, y: 15 }, { x: 20, y: 3 }] }, 10000, () => 0);
  assert.equal(result.kind, "ok");
  assert.deepEqual(events.map(event => [event.type, event.x, event.y]), [["mouseMoved", 1, 2], ["mousePressed", 1, 2], ["mouseMoved", 12, 15], ["mouseMoved", 20, 3], ["mouseReleased", 20, 3]]);
});

test("drag path parsing preserves screenshot coordinate spaces", async () => {
  const { parsePointArray } = await import("./ScreenTabInput.ts");
  assert.deepEqual(parsePointArray([{ x: 1, y: 2, coordinateSpace: "screenshot" }, { x: 3, y: 4 }]), [{ x: 1, y: 2, coordinateSpace: "screenshot" }, { x: 3, y: 4 }]);
});
