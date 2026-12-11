// Live retro 2026-12-11 (B2-2): a read-only tab.evaluate reads confirmed only when V8's side-effect check proved it
// changed nothing; anything the check refuses runs the ordinary way once more and stays unverifiable.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createAutomationDomHelpers } from "./AutomationDomHelpers.ts";
import { serveExtendedTabOp } from "../../screen/ScreenTabOps.ts";

function helpersAnswering(firstPass: Record<string, unknown>) {
  const sent: Array<Record<string, unknown>> = [];
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method: string, params: Record<string, unknown> = {}) => {
      if (method !== "Runtime.evaluate") return {};
      sent.push(params);
      return params["throwOnSideEffect"] === true ? firstPass : { result: { value: "ordinary" } };
    },
  }) as never);
  return { helpers, sent };
}

test("an expression that completes under the side-effect check runs once and is marked read-only", async () => {
  const h = helpersAnswering({ result: { type: "string", value: "Title" } });
  assert.deepEqual(await h.helpers.evaluateExpression("tab-1", "document.title", 5_000), { value: "Title", readOnly: true });
  assert.equal(h.sent.length, 1, "a proven read is never evaluated a second time");
  assert.equal(h.sent[0]?.["throwOnSideEffect"], true);
  assert.equal(h.sent[0]?.["awaitPromise"], false);
});

test("a side effect, an exception or a promise is not proof: the ordinary evaluation answers, unmarked", async () => {
  for (const firstPass of [
    { exceptionDetails: { exception: { className: "EvalError" } }, result: { type: "object", subtype: "error" } },
    { exceptionDetails: { exception: { className: "TypeError" } }, result: { type: "object", subtype: "error" } },
    { result: { type: "object", subtype: "promise" } },
  ]) {
    const h = helpersAnswering(firstPass);
    assert.deepEqual(await h.helpers.evaluateExpression("tab-1", "document.body.remove()", 5_000), { value: "ordinary" });
    assert.equal(h.sent.length, 2);
    assert.equal(h.sent[1]?.["throwOnSideEffect"], undefined, "the second run is the ordinary evaluation");
  }
});

test("the evaluate op carries confirmed only for a proven read-only result", async () => {
  const run = (readOnly: boolean) =>
    serveExtendedTabOp({
      port: {
        evaluate: async (requestId: string) => ({
          receipt: { kind: "dispatched", requestId, at: 0 },
          result: "Title",
          ...(readOnly ? { readOnly: true as const } : {}),
        }),
      } as never,
      op: "evaluate",
      id: "req-1",
      tabRef: { threadId: "env:t", tabId: "tab-1", generation: 1 },
      request: { op: "evaluate", expression: "document.title" },
      deadline: Date.now() + 10_000,
      now: () => Date.now(),
      maxReplyBytes: 65_536,
    });
  const proven = await run(true);
  assert.equal(proven.kind, "ok");
  assert.deepEqual((proven as { value?: unknown }).value, {
    result: "Title",
    _verification: { verdict: "confirmed", evidence: ["observed:side_effect_free"] },
  });
  assert.deepEqual((await run(false) as { value?: unknown }).value, { result: "Title" });
});

