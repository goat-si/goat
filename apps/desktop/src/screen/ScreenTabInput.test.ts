import assert from "node:assert/strict";
import { test } from "node:test";
import { editingCommand, tapEditingKey } from "./ScreenTabInput.ts";
import { newAutomationEpoch, refusal, type AutomationPort } from "../preview/automation/AutomationPort.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";
import { serveRequest } from "./ScreenRelay.ts";

test("an editing key is let go of also when its press failed, may have landed, or threw", async () => {
  const press = { key: "Backspace", command: "deleteBackward", id: "down", releaseId: "up" };
  const sent: Array<unknown> = [];
  const answering = (down: () => object) => async (params: Record<string, unknown>, id: string) => {
    sent.push([params["type"], params["key"], params["commands"], id]);
    return id === "down" ? down() : { receipt: "up" };
  };
  const both = [["rawKeyDown", "Backspace", ["deleteBackward"], "down"], ["keyUp", "Backspace", undefined, "up"]];

  const unknown = { kind: "unknown", reason: "lost_channel" };
  for (const reply of [{ receipt: "down" }, unknown]) {
    assert.deepEqual(await tapEditingKey(answering(() => ({ ...reply })), press), reply);
    assert.deepEqual(sent.splice(0), both);
  }
  await assert.rejects(tapEditingKey(answering(() => { throw new Error("gone"); }), press), /gone/);
  assert.deepEqual(sent.splice(0), both);
  assert.deepEqual(await tapEditingKey(async (_params, id) => (id === "up" ? unknown : { receipt: "down" }), press), unknown, "a failed release is told");
});

test("only select all, undo and redo chords name a command: no clipboard chord, no Alt, no plain key", () => {
  const [alt, ctrl, meta, shift] = [1, 2, 4, 8];
  assert.deepEqual(
    [["a", ctrl], ["A", meta], ["z", ctrl], ["z", meta | shift], ["Z", ctrl | shift], ["y", ctrl]].map(([key, bits]) => editingCommand(key as string, bits as number)),
    ["selectAll", "selectAll", "undo", "redo", "redo", "redo"],
  );
  for (const [key, bits] of [["a", 0], ["a", shift], ["a", ctrl | alt], ["a", ctrl | meta], ["a", ctrl | shift], ["y", meta], ["c", ctrl], ["v", meta], ["x", ctrl], ["Enter", ctrl]] as const) {
    assert.equal(editingCommand(key, bits), null, `${key} ${bits}`);
  }
});

const tabRef = { threadId: "env:t", tabId: "tab-1", generation: 1 };
const field = { kind: "ref", elementRef: { backendNodeId: 7 } };

function guardedPort(touched: string[]): AutomationPort {
  const base: Partial<AutomationPort> = {
    verifyHumanEdits: async (_ref, node) => (node === 7 || node === null ? refusal("user_edited_field", "edited") : null),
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
  ["set_value", { target: field, text: "agent" }],
  ["type_text", { target: field, text: "agent" }],
  ["select", { target: field, value: "b" }],
  ["type_text", { text: "typed at the focus" }],
  ["set_value", { target: { kind: "selector", selector: "#name" }, text: "agent" }],
] as const) {
  test(`${op} ${JSON.stringify(request).slice(0, 48)}: a field the person may have changed is refused with nothing sent`, async () => {
    const touched: string[] = [];
    const outcome = await serveExtendedTabOp({
      port: guardedPort(touched), op, id: `${newAutomationEpoch()}.c:1`, tabRef, request,
      deadline: Date.now() + 5_000, now: Date.now, maxReplyBytes: 64_000,
    });
    // discipline-allow: test-wall-clock request deadline uses Date.now on preceding line
    assert.deepEqual(outcome, { kind: "refused", reason: "user_edited_field" });
    assert.deepEqual(touched, []);
  });
}

test("clear_storage dispatches ordered storage kinds and rejects malformed requests", async () => {
  const calls: unknown[] = [];
  const clearStorage = async (_id: string, _ref: unknown, kinds: unknown) => {
    calls.push(kinds);
    return { receipt: { kind: "dispatched", requestId: "req" }, origin: "https://example.test" };
  };
  const port = { clearStorage } as unknown as AutomationPort;
  const invoke = (storages: string[]) => serveRequest(port, "req", { op: "clear_storage", tabRef, storages }, Date.now() + 10_000, Date.now);
  const result = await invoke(["indexed_db", "cookies"]);
  assert.equal(result.kind, "ok");
  assert.deepEqual(calls, [["indexed_db", "cookies"]]);
  assert.deepEqual("value" in result && result.value, { cleared: ["indexed_db", "cookies"], origin: "https://example.test" });
  for (const invalid of [["cookies", "cookies"], []]) {
    assert.equal((await invoke(invalid) as { reason?: string }).reason, "params_not_allowed");
  }
});
