// Red-first regression tests for BT-E05 (synchronous evaluate JS throw) and BD-216-R1 (evaluate preserves redaction_refused).
import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import type { AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { rendererTab } from "../preview/automation/testing/browserTab.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";

type Evaluate = NonNullable<AutomationTabSource["evaluateExpression"]>;

async function openEvalTab(t: TestContext, name: string, evaluateExpression: Evaluate, cookie?: () => string | undefined) {
  const epoch = newAutomationEpoch();
  const reqId = (n: number) => `${epoch}.ev:${n}`;
  const url = `https://${name}.example.test/`;
  const { ports } = rendererTab(epoch, `tab-${name}`, 510, name, {
    evaluateExpression,
    observeSources: async () => {
      const value = cookie?.();
      return {
        title: name,
        frameTree: { frame: { id: "F1", url } },
        snapshot: {
          documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }],
          strings: [url, "F1"],
        },
        ax: [],
        cookies: value ? [{ name: "sid", value, httpOnly: true }] : [],
      };
    },
  }, undefined, true);
  t.after(() => ports.destroy());
  const port = ports.portFor(`env-${name}:thread-1`);
  const opened = await serveRequest(port, reqId(1), { op: "open", url }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const tabRef = opened.tabRef as AgentTabRef;
  return (n: number, expression: string) =>
    serveRequest(port, reqId(n), { op: "evaluate", tabRef, expression }, 60_000, () => 0);
}

test("BT-E05 & BD-216-R1: evaluate distinguishes SyntaxError/runtime throw from lost_channel, does not latch unknown-effect, and preserves redaction_refused", async (t) => {
  let response: Record<string, unknown>;
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method) => method === "Runtime.evaluate" ? response : {},
  }));
  const evaluate = await openEvalTab(t, "eval", helpers.evaluateExpression, () => "zebra42horse");

  // A SyntaxError without a stack is a parse failure. With a stack, side effects may have committed.
  for (const [n, expression, className, message, frame, kind] of [
    [2, "const x = ;", "SyntaxError", "Unexpected token ';'", null, "refused"],
    [21, 'submitOrder(); JSON.parse("{bad")', "SyntaxError", "Expected property name or '}' in JSON at position 1",
      { functionName: "parse", columnNumber: 0 }, "unknown"],
    [3, "document.querySelector('#missing').click()", "TypeError", "Cannot read properties of null",
      { functionName: "", columnNumber: 35 }, "unknown"],
  ] as const) {
    const exception = { type: "object", subtype: "error", className };
    response = {
      result: exception,
      exceptionDetails: {
        text: `Uncaught ${className}: ${message}`, exception,
        ...(frame && { stackTrace: { callFrames: [{ ...frame, url: "", lineNumber: 0 }] } }),
      },
    };
    assert.deepEqual(await evaluate(n, expression), { kind, reason: "evaluation_failed" }, expression);
  }

  // No unknown-effect latch. Splitting the cookie across results must still trigger redaction.
  response = { result: { value: "zebra42 unrelated words" } };
  assert.equal((await evaluate(4, "'zebra42 unrelated words'")).kind, "ok");
  response = { result: { value: "horse trailing words" } };
  const second = await evaluate(5, "document.querySelector('#checkout').click(); 'horse trailing words'");
  assert.deepEqual(second, { kind: "unknown", reason: "redaction_refused" });

  // Only the post-evaluate refresh exceeds the cookie history cap.
  let calls = 0;
  const cap = await openEvalTab(t, "cap", async () => ({ value: "submitted" }), () => ++calls >= 2 ? "x".repeat(20_000) : undefined);
  assert.deepEqual(await cap(61, "submitOrder(); 'submitted'"), { kind: "unknown", reason: "redaction_history_lost" });
});

async function readResult(t: TestContext, expression: string, value: unknown) {
  const evaluate = await openEvalTab(t, "eval-cut", async () => ({ value, readOnly: true as const }));
  const reply = await evaluate(2, expression);
  assert.equal(reply.kind, "ok");
  return reply.value as Record<string, unknown>;
}

const digits = (n: number) => Array.from({ length: n }, (_, i) => String(i % 10)).join("");

test("a string result over the per-string cap answers truncated with total and returned character counts", async (t) => {
  const value = await readResult(t, "document.body.innerHTML", digits(10_000));
  assert.equal(value["truncated"], true, JSON.stringify(value).slice(0, 200));
  assert.equal(value["totalChars"], 10_000);
  assert.equal(value["returnedChars"], 4_096);
  assert.ok(String(value["result"]).startsWith(digits(4_096)));
});

test("values dropped by the node cap are counted as omittedValues", async (t) => {
  const value = await readResult(t, "ids()", Array.from({ length: 5_000 }, (_, i) => i));
  assert.equal(value["truncated"], true);
  assert.equal(value["omittedValues"], 5_000 - 4_096);
  assert.equal((value["result"] as unknown[]).length, 4_096);
});

test("values cut by the depth cap are counted as omittedValues", async (t) => {
  let deep: unknown = "leaf";
  for (let i = 0; i < 40; i += 1) deep = { next: deep };
  const value = await readResult(t, "tree()", deep);
  assert.equal(value["truncated"], true);
  assert.equal(value["omittedValues"], 1);
});

test("an uncut result carries no truncation fields", async (t) => {
  const value = await readResult(t, "state()", { title: "Short", items: [1, 2, 3] });
  assert.deepEqual(value["result"], { title: "Short", items: [1, 2, 3] });
  for (const key of ["truncated", "totalChars", "returnedChars", "omittedValues"]) assert.equal(key in value, false, key);
});
