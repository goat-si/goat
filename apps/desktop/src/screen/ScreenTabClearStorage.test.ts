import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { AutomationPort } from "../preview/automation/AutomationPort.ts";
import { serveRequest } from "./ScreenRelay.ts";

const ref = { threadId: "thread", tabId: "tab", generation: 1 };
test("clear_storage dispatches ordered storage kinds and rejects malformed requests", async () => {
  const calls: unknown[] = [];
  const port = { clearStorage: async (_id: string, _ref: unknown, kinds: unknown) => {
    calls.push(kinds);
    return { receipt: { kind: "dispatched", requestId: "req" }, origin: "https://example.test" };
  } } as unknown as AutomationPort;
  const invoke = (storages?: unknown) => serveRequest(port, "req", { op: "clear_storage", tabRef: ref, ...(storages !== undefined ? { storages } : {}) }, Date.now() + 10000, Date.now);
  const result = await invoke(["indexed_db", "cookies"]);
  assert.equal(result.kind, "ok");
  assert.deepEqual(calls, [["indexed_db", "cookies"]]);
  assert.deepEqual("value" in result && result.value, { cleared: ["indexed_db", "cookies"], origin: "https://example.test" });
  assert.equal((await invoke(["cookies", "cookies"]) as { reason?: string }).reason, "params_not_allowed");
  assert.equal((await invoke([]) as { reason?: string }).reason, "params_not_allowed");
});
