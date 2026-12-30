import { strict as assert } from "node:assert";
import { test } from "node:test";
import { buildSyntheticHtml5DragExpression } from "../preview/automation/AutomationLeaseHelpers.ts";
import { createAutomationDomHelpers, DRAGGABLE_AT_POINT_SCRIPT } from "../preview/automation/AutomationDomHelpers.ts";

type Transfer = { setData(k: string, v: string): void; getData(k: string): string; files: unknown[] };
type Drag = { type: string; dataTransfer: Transfer };

function runDrag(elementFromPoint: (x: number) => unknown, text: string, y = 20) {
  class FakeEvent {
    type: string;
    constructor(type: string) {
      this.type = type;
    }
  }
  const expr = buildSyntheticHtml5DragExpression({ x: 10, y }, { x: 200, y }, text);
  const run = new Function("document", "Event", "DragEvent", `return (${expr});`);
  return run({ elementFromPoint }, FakeEvent, FakeEvent) as { ok: boolean };
}

test("NEW-P2-DRAG-HTML5-NOOP: buildSyntheticHtml5DragExpression fires full drag sequence, blocks uri-list/files, and blanks self/descendant password", () => {
  for (const [source, text, expected] of [
    ["src", "Task 1", "Task 1"], ["pwd", "TopSecret123", ""], ["card", "ChildSecret999", ""],
  ] as const) {
    const events: Array<[string, string, string, number]> = [];
    const node = (name: string) => ({
      closest: () => null,
      matches: (sel: string) => name === "pwd" && sel.includes("password"),
      querySelector: (sel: string) => name === "card" && sel.includes("password") ? {} : null,
      dispatchEvent({ type, dataTransfer }: Drag) {
        if (type === "dragstart") {
          dataTransfer.setData("text/uri-list", "file:///etc/passwd");
          dataTransfer.setData("Files", "/etc/passwd");
        }
        events.push([`${name}:${type}`, dataTransfer.getData("text/plain"), dataTransfer.getData("text/uri-list"), dataTransfer.files.length]);
        return true;
      },
    });
    const src = node(source);
    const dst = node("dst");
    runDrag((x) => x < 100 ? src : dst, text);
    const sequence = [`${source}:dragstart`, "dst:dragenter", "dst:dragover", "dst:drop", `${source}:dragend`];
    assert.deepEqual(events, sequence.map((event) => [event, expected, "", 0]));
  }
});

test("probeDraggableAtPoint runs only in an isolated world, so page-defined getters never run during the probe", async () => {
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  let pageWorldCodeRan = false;
  const probe = (isolated: boolean) => createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params: Record<string, unknown> = {}) => {
      sent.push({ method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame" } } };
      if (isolated && method === "Page.createIsolatedWorld") return { executionContextId: 77 };
      if (isolated && method === "Runtime.evaluate" && params["contextId"] === 77) return { result: { value: { draggable: true, text: "Card A" } } };
      if (method === "Runtime.evaluate" || method === "Runtime.callFunctionOn") pageWorldCodeRan = true;
      return {};
    },
  }) as never);
  const probed = await probe(true).probeDraggableAtPoint("tab-1", 40.4, 60.6, 400);
  assert.deepEqual(probed, { draggable: true, text: "Card A" });
  assert.equal(pageWorldCodeRan, false, "the probe must never evaluate in the page's world");
  const params = (method: string) => sent.find((c) => c.method === method)?.params;
  assert.equal(params("Page.createIsolatedWorld")?.["frameId"], "main-frame");
  assert.equal(params("Runtime.evaluate")?.["contextId"], 77);
  assert.match(String(params("Runtime.evaluate")?.["expression"]), /\)\(40, 61\)$/);
  assert.equal(sent.some((c) => c.method === "Runtime.callFunctionOn"), false);
  assert.equal(await probe(false).probeDraggableAtPoint("tab-1", 1, 1, 400), "unavailable");
  assert.equal(pageWorldCodeRan, false);
});

function element(textContent: string, draggable?: string, parentNode: object | null = null, sensitive = false) {
  return {
    nodeType: 1, parentNode, textContent,
    getAttribute: (name: string) => name === "draggable" ? draggable ?? null : null,
    matches: (sel: string) => sensitive && sel.includes("password"),
    querySelector: () => null,
  };
}

function shadowHost(parent: object | null, elementFromPoint: (x: number) => object) {
  const host = element("", undefined, parent);
  const shadowRoot = { nodeType: 11, parentNode: null, host, elementFromPoint };
  return Object.assign(host, { shadowRoot });
}

test("the draggable probe script finds draggable ancestors through open shadow roots and blanks sensitive sources", () => {
  const probe = new Function("document", `return (${DRAGGABLE_AT_POINT_SCRIPT})(5, 5);`);
  const run = (node: object | null) => probe({ elementFromPoint: () => node });
  const card = element("  Card A  ", "TRUE");
  assert.deepEqual(run(element("Card A", undefined, card)), { draggable: true, text: "Card A" });

  // Hit the inner span, then walk back out through the host to the draggable list.
  const host = shadowHost(element("Card B", "true"), (): object => inner);
  const inner = element("Card B", undefined, host.shadowRoot);
  assert.deepEqual(run(host), { draggable: true, text: "Card B" });
  assert.deepEqual(run(element("x", "false")), { draggable: false, text: "" });
  assert.deepEqual(run(null), { draggable: false, text: "" });
  assert.deepEqual(run(element("hunter2", "true", null, true)), { draggable: true, text: "" });
});

test("synthetic HTML5 drag carries dragstart setData to drop getData and reorders cards inside a shadow root", () => {
  const order = ["card-a", "card-b", "card-c"];
  const host = shadowHost(null, (x): object => x < 100 ? a : c);
  const card = (id: string) => ({
    ...element(id, "true", host.shadowRoot),
    dispatchEvent({ type, dataTransfer }: Drag) {
      if (id === "card-a" && type === "dragstart") dataTransfer.setData("text/plain", id);
      if (id === "card-c" && type === "drop") {
        const moved = dataTransfer.getData("text/plain");
        order.splice(order.indexOf(moved), 1);
        order.splice(order.indexOf("card-c") + 1, 0, moved);
      }
      return true;
    },
  });
  const a = card("card-a");
  const c = card("card-c");
  assert.equal(runDrag(() => host, "", 10).ok, true);
  assert.deepEqual(order, ["card-b", "card-c", "card-a"]);
});
