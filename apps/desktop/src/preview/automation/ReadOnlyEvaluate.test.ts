import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createAutomationDomHelpers } from "./AutomationDomHelpers.ts";
import { serveExtendedTabOp } from "../../screen/ScreenTabOps.ts";

async function evaluate(firstPass: unknown, expression: string) {
  const sent: Record<string, unknown>[] = [];
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false, isDevToolsOpened: () => false,
    send: async (method: string, params: Record<string, unknown> = {}) => {
      if (method !== "Runtime.evaluate") return {};
      sent.push(params);
      return params.throwOnSideEffect === true ? firstPass : { result: { value: "ordinary" } };
    },
  }) as never);
  return { result: await helpers.evaluateExpression("tab-1", expression, 5_000), sent };
}

test("an expression that completes under the side-effect check runs once and is marked read-only", async () => {
  const { result, sent } = await evaluate({ result: { type: "string", value: "Title" } }, "document.title");
  assert.deepEqual(result, { value: "Title", readOnly: true });
  assert.equal(sent.length, 1);
  assert.equal(sent[0]?.throwOnSideEffect, true);
  assert.equal(sent[0]?.awaitPromise, false);
});

test("a side effect, an exception or a promise is not proof: the ordinary evaluation answers, unmarked", async () => {
  for (const className of ["EvalError", "TypeError", null]) {
    const first = className
      ? { exceptionDetails: { exception: { className } }, result: { type: "object", subtype: "error" } }
      : { result: { type: "object", subtype: "promise" } };
    const { result, sent } = await evaluate(first, "document.body.remove()");
    assert.deepEqual(result, { value: "ordinary" });
    assert.equal(sent.length, 2);
    assert.equal(sent[1]?.throwOnSideEffect, undefined);
  }
});

test("the evaluate op carries confirmed only for a proven read-only result", async () => {
  for (const readOnly of [true, false]) {
    const result = "Title";
    const reply = await serveExtendedTabOp({
      port: { evaluate: async (requestId: string) => ({
        receipt: { kind: "dispatched", requestId, at: 0 }, result, ...(readOnly ? { readOnly } : {}),
      }) } as never,
      op: "evaluate", id: "req-1", tabRef: { threadId: "env:t", tabId: "tab-1", generation: 1 },
      request: { op: "evaluate", expression: "document.title" },
      deadline: Date.now() + 10_000, now: Date.now, maxReplyBytes: 65_536,
    });
    // discipline-allow: test-wall-clock request deadline uses Date.now on preceding line
    assert.equal(reply.kind, "ok");
    const _verification = { verdict: "confirmed", evidence: ["observed:side_effect_free"] };
    // discipline-allow: test-wall-clock request deadline uses Date.now above
    assert.deepEqual(reply.value, readOnly ? { result, _verification } : { result });
  }
});
