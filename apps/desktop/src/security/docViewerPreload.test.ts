import assert from "node:assert/strict";
import { it } from "node:test";
import { docViewerBridge } from "./docViewerPreload.ts";

it("bridges the document viewer channels and hands the page only well-formed events", async () => {
  const invoked: Array<readonly unknown[]> = [];
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const bridge = docViewerBridge({
    invoke: async (...args: unknown[]) => {
      invoked.push(args);
      return "goat2-doc-viewer://doc/" + "a".repeat(32);
    },
    on: (channel: string, listener: (event: unknown, payload: unknown) => void) => listeners.set(channel, listener),
    removeListener: (channel: string) => listeners.delete(channel),
  } as unknown as Parameters<typeof docViewerBridge>[0]);
  assert.equal(await bridge.open(42 as unknown as string), null);
  assert.equal(await bridge.open("<p>x</p>"), "goat2-doc-viewer://doc/" + "a".repeat(32));
  await bridge.close("goat2-doc-viewer://doc/" + "a".repeat(32));
  assert.deepEqual(invoked, [
    ["goat2:doc-viewer-open", "<p>x</p>"],
    ["goat2:doc-viewer-close", "goat2-doc-viewer://doc/" + "a".repeat(32)],
  ]);
  const heard: unknown[] = [];
  const off = bridge.onEvent((event) => heard.push(event));
  const emit = listeners.get("goat2:doc-viewer-event");
  emit?.({}, null);
  emit?.({}, { url: 7, message: {} });
  emit?.({}, { url: "goat2-doc-viewer://doc/x", message: { type: "goat.docViewer.blocked", count: 1, scripts: 0 } });
  assert.deepEqual(heard, [{ url: "goat2-doc-viewer://doc/x", message: { type: "goat.docViewer.blocked", count: 1, scripts: 0 } }]);
  off();
  assert.equal(listeners.has("goat2:doc-viewer-event"), false);
});
