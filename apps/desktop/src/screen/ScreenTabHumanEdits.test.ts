// set_value / type_text / select refuse before touching the page when the person changed the field.
import assert from "node:assert/strict";
import { test } from "node:test";
import { newAutomationEpoch, refusal, type AgentTabRef, type AutomationPort } from "../preview/automation/AutomationPort.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const tabRef: AgentTabRef = { threadKey: "env:t", tabId: "tab-1", generation: 1 } as AgentTabRef;

function guardedPort(touched: string[]): AutomationPort {
  const base: Partial<AutomationPort> = {
    verifyHumanEdits: async (_ref, node) => (node === 7 ? refusal("user_edited_field", "edited") : null),
  };
  return new Proxy(base, {
    get(target, key) {
      if (key in target) return target[key as keyof typeof target];
      if (key === "then") return undefined;
      return () => {
        touched.push(String(key));
        throw new Error(`page touched through ${String(key)}`);
      };
    },
  }) as AutomationPort;
}

for (const [op, request] of [
  ["set_value", { target: { kind: "ref", elementRef: { backendNodeId: 7 } }, text: "agent" }],
  ["type_text", { target: { kind: "ref", elementRef: { backendNodeId: 7 } }, text: "agent" }],
  ["select", { target: { kind: "ref", elementRef: { backendNodeId: 7 } }, value: "b" }],
] as const) {
  test(`${op} on a field the person changed is refused with nothing sent`, async () => {
    const touched: string[] = [];
    const outcome = await serveExtendedTabOp({
      port: guardedPort(touched),
      op,
      id: `${newAutomationEpoch()}.c:1`,
      tabRef,
      request: request as Record<string, unknown>,
      deadline: Date.now() + 5_000,
      now: () => Date.now(),
      maxReplyBytes: 64_000,
    });
    assert.deepEqual(outcome, { kind: "refused", reason: "user_edited_field" });
    assert.deepEqual(touched, []);
  });
}
