import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createClearStorageAction, parseStorageKinds, STORAGE_KINDS } from "./AutomationClearStorage.ts";
import type { InspectContext } from "./AutomationInspectActions.ts";

const ref = { threadId: "thread", tabId: "tab", generation: 1 };
function fixture(url = "https://example.test/path?q=1", control = true, dialog = false) {
  const sent: Array<[string, Record<string, unknown>]> = [];
  const ctx = {
    live: () => control ? { tab: { url }, state: { navStatus: { kind: "Success", url } } } : { kind: "refused", reason: "user_in_control" },
    tabs: { hasOpenDialog: () => dialog, cdp: async () => ({ send: async (method: string, params: Record<string, unknown>) => { sent.push([method, params]); if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "frame" } } }; if (method === "Page.createIsolatedWorld") return { executionContextId: 7 }; return { result: { value: true } }; } }) },
    effect: async (_id: string, _fingerprint: string, _ref: unknown, run: () => Promise<void>) => { await run(); return { kind: "dispatched", requestId: "req" }; },
  } as unknown as InspectContext;
  return { sent, clear: createClearStorageAction(ctx) };
}
test("clears only the live origin and maps all storage types", async () => {
  const { sent, clear } = fixture();
  const result = await clear("req", ref, STORAGE_KINDS);
  assert.equal(result.receipt.kind, "dispatched");
  assert.equal(result.origin, "https://example.test");
  assert.equal(sent[2]?.[0], "Runtime.evaluate");
  assert.match(String(sent[2]?.[1].expression), /sessionStorage\.clear/);
  assert.deepEqual(sent[3], ["Storage.clearDataForOrigin", { origin: "https://example.test", storageTypes: "cookies,local_storage,indexeddb,cache_storage,service_workers" }]);
});
test("rejects unsafe pages, takeover, open dialogs and malformed kinds", async () => {
  for (const [url, control, dialog, reason] of [["file:///tmp/a", true, false, "params_not_allowed"], ["https://example.test", false, false, "user_in_control"], ["https://example.test", true, true, "unavailable"]] as const) {
    const { clear, sent } = fixture(url, control, dialog);
    const { receipt } = await clear("req", ref, ["cookies"]);
    assert.equal("reason" in receipt && receipt.reason, reason);
    assert.equal(sent.length, 0);
  }
  assert.deepEqual(parseStorageKinds(undefined), STORAGE_KINDS);
  for (const input of [[], ["cookies", "cookies"], ["other"], "cookies"]) assert.equal(parseStorageKinds(input), null);
});
