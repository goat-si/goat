import { strict as assert } from "node:assert";
import { test } from "node:test";
import { buildSyntheticHtml5DragExpression } from "../preview/automation/AutomationLeaseHelpers.ts";

test("NEW-P2-DRAG-HTML5-NOOP: buildSyntheticHtml5DragExpression fires full drag sequence, blocks uri-list/files, and blanks self/descendant password", () => {
  const events: Array<{ type: string; target: string; plain: string; uriList: string; filesLen: number }> = [];
  const makeNode = (name: string, sensitiveSelf: boolean, sensitiveDescendant = false) => ({
    closest: () => null,
    matches: (sel: string) => sensitiveSelf && sel.includes("password"),
    querySelector: (sel: string) => (sensitiveDescendant && sel.includes("password") ? {} : null),
    dispatchEvent(ev: {
      type: string;
      dataTransfer?: { setData: (k: string, v: string) => void; getData: (k: string) => string; files: unknown[] };
    }) {
      if (ev.type === "dragstart" && ev.dataTransfer) {
        ev.dataTransfer.setData("text/uri-list", "file:///etc/passwd");
        ev.dataTransfer.setData("Files", "/etc/passwd");
      }
      events.push({
        type: ev.type,
        target: name,
        plain: ev.dataTransfer?.getData("text/plain") ?? "",
        uriList: ev.dataTransfer?.getData("text/uri-list") ?? "",
        filesLen: ev.dataTransfer?.files.length ?? -1,
      });
      return true;
    },
  });

  const runInMockDom = (expr: string, srcNode: unknown, dstNode: unknown) => {
    const fn = new Function("document", "Event", "DragEvent", `return (${expr});`);
    class FakeEvent {
      type: string;
      constructor(type: string) {
        this.type = type;
      }
    }
    return fn({ elementFromPoint: (x: number) => (x < 100 ? srcNode : dstNode) }, FakeEvent, FakeEvent);
  };

  // 1. Normal draggable node receives dragstart -> dragenter -> dragover -> drop -> dragend with text/plain only.
  const srcNormal = makeNode("src", false);
  const dst = makeNode("dst", false);
  runInMockDom(buildSyntheticHtml5DragExpression({ x: 10, y: 20 }, { x: 200, y: 20 }, "Task 1"), srcNormal, dst);
  assert.deepEqual(
    events.map((e) => `${e.target}:${e.type}`),
    ["src:dragstart", "dst:dragenter", "dst:dragover", "dst:drop", "src:dragend"],
  );
  for (const ev of events) {
    assert.equal(ev.plain, "Task 1");
    assert.equal(ev.uriList, "");
    assert.equal(ev.filesLen, 0);
  }

  // 2. Draggable node that ITSELF is a password input blanks drag text cleanly.
  events.length = 0;
  const srcPasswordSelf = makeNode("pwd", true, false);
  runInMockDom(buildSyntheticHtml5DragExpression({ x: 10, y: 20 }, { x: 200, y: 20 }, "TopSecret123"), srcPasswordSelf, dst);
  assert.equal(events.length, 5);
  for (const ev of events) {
    assert.equal(ev.plain, "", "self-node password must blank drag text");
  }

  // 3. Draggable container with a sensitive descendant input also blanks drag text cleanly.
  events.length = 0;
  const srcPasswordChild = makeNode("card", false, true);
  runInMockDom(buildSyntheticHtml5DragExpression({ x: 10, y: 20 }, { x: 200, y: 20 }, "ChildSecret999"), srcPasswordChild, dst);
  assert.equal(events.length, 5);
  for (const ev of events) {
    assert.equal(ev.plain, "", "descendant password must blank drag text");
  }
});

test("probeDraggableAtPoint runs only in an isolated world, so page-defined getters never run during the probe", async () => {
  const { createAutomationDomHelpers } = await import("../preview/automation/AutomationDomHelpers.ts");
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  let pageWorldCodeRan = false;
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params: Record<string, unknown> = {}) => {
      sent.push({ method, params });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 77 };
      if (method === "Runtime.evaluate" && params["contextId"] === 77) return { result: { value: { draggable: true, text: "Card A" } } };
      // A hostile page overrides prototype getters; any page-world evaluation would run them.
      if (method === "Runtime.evaluate" || method === "Runtime.callFunctionOn") pageWorldCodeRan = true;
      return {};
    },
  }) as never);
  const probed = await helpers.probeDraggableAtPoint("tab-1", 40.4, 60.6, 400);
  assert.deepEqual(probed, { draggable: true, text: "Card A" });
  assert.equal(pageWorldCodeRan, false, "the probe must never evaluate in the page's world");
  const world = sent.find((c) => c.method === "Page.createIsolatedWorld");
  assert.equal(world?.params["frameId"], "main-frame");
  const evaluate = sent.find((c) => c.method === "Runtime.evaluate");
  assert.equal(evaluate?.params["contextId"], 77);
  assert.match(String(evaluate?.params["expression"]), /\)\(40, 61\)$/);
  assert.equal(sent.some((c) => c.method === "Runtime.callFunctionOn"), false);

  // No frame or no isolated world: unavailable, still nothing in the page world.
  const noWorld = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string) => {
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main-frame" } } };
      if (method === "Runtime.evaluate") pageWorldCodeRan = true;
      return {};
    },
  }) as never);
  assert.equal(await noWorld.probeDraggableAtPoint("tab-1", 1, 1, 400), "unavailable");
  assert.equal(pageWorldCodeRan, false);
});

type FakeNode = {
  nodeType: number;
  parentNode: FakeNode | null;
  host?: FakeNode;
  shadowRoot?: FakeNode & { elementFromPoint: (x: number, y: number) => FakeNode | null };
  textContent?: string;
  attrs?: Record<string, string>;
  sensitive?: boolean;
  getAttribute?: (name: string) => string | null;
  matches?: (sel: string) => boolean;
  querySelector?: (sel: string) => unknown;
};

function element(attrs: Record<string, string>, text: string, parent: FakeNode | null, sensitive = false): FakeNode {
  return {
    nodeType: 1,
    parentNode: parent,
    textContent: text,
    attrs,
    getAttribute: (name) => attrs[name] ?? null,
    matches: (sel) => sensitive && sel.includes("password"),
    querySelector: () => null,
  };
}

test("the draggable probe script finds draggable ancestors through open shadow roots and blanks sensitive sources", async () => {
  const { DRAGGABLE_AT_POINT_SCRIPT } = await import("../preview/automation/AutomationDomHelpers.ts");
  const run = (doc: { elementFromPoint: (x: number, y: number) => FakeNode | null }) =>
    new Function("document", `return (${DRAGGABLE_AT_POINT_SCRIPT})(5, 5);`)(doc) as { draggable: boolean; text: string };

  // A card with draggable="TRUE" holding a span: the span is hit, the card is the source.
  const card = element({ draggable: "TRUE" }, "  Card A  ", null);
  const span = element({}, "Card A", card);
  assert.deepEqual(run({ elementFromPoint: () => span }), { draggable: true, text: "Card A" });

  // Inside an open shadow root: the host is hit, the probe walks in, then back out through the host.
  const list = element({ draggable: "true" }, "Card B", null);
  const host = element({}, "", list);
  const shadow = { nodeType: 11, parentNode: null, host } as FakeNode;
  const inner = element({}, "Card B", shadow);
  host.shadowRoot = Object.assign(shadow, { elementFromPoint: () => inner });
  assert.deepEqual(run({ elementFromPoint: () => host }), { draggable: true, text: "Card B" });

  // draggable="false", no draggable ancestor, or nothing hit: not draggable.
  assert.deepEqual(run({ elementFromPoint: () => element({ draggable: "false" }, "x", null) }), { draggable: false, text: "" });
  assert.deepEqual(run({ elementFromPoint: () => null }), { draggable: false, text: "" });

  // A draggable password field keeps its text out.
  assert.deepEqual(run({ elementFromPoint: () => element({ draggable: "true" }, "hunter2", null, true) }), { draggable: true, text: "" });
});

test("synthetic HTML5 drag carries dragstart setData to drop getData and reorders cards inside a shadow root", () => {
  const order = ["card-a", "card-b", "card-c"];
  const listeners = new Map<string, Map<string, (ev: { dataTransfer: { setData(k: string, v: string): void; getData(k: string): string } }) => void>>();
  const node = (id: string, draggable: boolean): FakeNode & { dispatchEvent: (ev: { type: string }) => boolean } => ({
    ...element(draggable ? { draggable: "true" } : {}, id, null),
    dispatchEvent(ev: { type: string }) {
      listeners.get(id)?.get(ev.type)?.(ev as never);
      return true;
    },
  });
  const a = node("card-a", true);
  const c = node("card-c", true);
  listeners.set("card-a", new Map([["dragstart", (ev) => ev.dataTransfer.setData("text/plain", "card-a")]]));
  listeners.set(
    "card-c",
    new Map([
      [
        "drop",
        (ev) => {
          const moved = ev.dataTransfer.getData("text/plain");
          order.splice(order.indexOf(moved), 1);
          order.splice(order.indexOf("card-c") + 1, 0, moved);
        },
      ],
    ]),
  );
  // Both cards live in one open shadow root; the document only sees its host.
  const host = element({}, "", null);
  const shadow = { nodeType: 11, parentNode: null, host } as FakeNode;
  a.parentNode = shadow;
  c.parentNode = shadow;
  host.shadowRoot = Object.assign(shadow, { elementFromPoint: (x: number) => (x < 100 ? a : c) });
  class FakeEvent {
    type: string;
    constructor(type: string) {
      this.type = type;
    }
  }
  const result = new Function("document", "Event", "DragEvent", `return (${buildSyntheticHtml5DragExpression({ x: 10, y: 10 }, { x: 200, y: 10 }, "")});`)(
    { elementFromPoint: () => host },
    FakeEvent,
    FakeEvent,
  ) as { ok: boolean };
  assert.equal(result.ok, true);
  assert.deepEqual(order, ["card-b", "card-c", "card-a"]);
});
