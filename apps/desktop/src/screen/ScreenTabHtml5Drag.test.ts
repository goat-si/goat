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
