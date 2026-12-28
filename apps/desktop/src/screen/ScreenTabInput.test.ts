import assert from "node:assert/strict";
import { test } from "node:test";
import { editingCommand, tapEditingKey } from "./ScreenTabInput.ts";

test("an editing key is let go of also when its press failed, may have landed, or threw", async () => {
  const press = { key: "Backspace", command: "deleteBackward", id: "down", releaseId: "up" };
  const sent: Array<unknown> = [];
  const answering = (down: () => object) => async (params: Record<string, unknown>, id: string) => {
    sent.push([params["type"], params["key"], params["commands"], id]);
    return id === "down" ? down() : { receipt: "up" };
  };
  const both = [["rawKeyDown", "Backspace", ["deleteBackward"], "down"], ["keyUp", "Backspace", undefined, "up"]];

  assert.deepEqual(await tapEditingKey(answering(() => ({ receipt: "down" })), press), { receipt: "down" });
  assert.deepEqual(sent.splice(0), both);
  const unknown = { kind: "unknown", reason: "lost_channel" };
  assert.deepEqual(await tapEditingKey(answering(() => unknown), press), unknown);
  assert.deepEqual(sent.splice(0), both);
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
