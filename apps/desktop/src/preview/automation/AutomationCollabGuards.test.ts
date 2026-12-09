// Compare-and-write: a person's edit made while the agent yielded is never overwritten blindly.
import assert from "node:assert/strict";
import { test } from "node:test";
import { refusal } from "./AutomationPort.ts";
import { createAutomationCollabGuards } from "./AutomationCollabGuards.ts";

const TAB = "tab-1";
const emptyField = (backendNodeId: number) => ({ backendNodeId, field: { kind: "text", filled: false } });

test("a field the person typed into after the agent saw it empty is refused, nothing sent; a new request id then goes through", async () => {
  const guards = createAutomationCollabGuards();
  guards.markObserved(TAB, [emptyField(7), emptyField(8), { backendNodeId: 9, field: { kind: "password", filled: false } }]);
  guards.noteHumanEpisode(TAB);
  // The fresh observe after the person finished sees the field filled; the frozen value still holds.
  guards.markObserved(TAB, [{ backendNodeId: 7, field: { kind: "text", filled: true } }, emptyField(8)]);
  const asked: Array<[number, string]> = [];
  const page = new Map<number, string>([[7, "typed by the person"], [8, ""]]);
  const match = (node: number) => async (expected: string) => {
    asked.push([node, expected]);
    return { matches: page.get(node) === expected };
  };
  const refused = await guards.verifyHumanEdit(TAB, 7, "r1", match(7));
  assert.equal(refused?.reason, "user_edited_field");
  assert.equal(refused?.nothingSent, true);
  assert.equal((await guards.verifyHumanEdit(TAB, 7, "r1", match(7)))?.reason, "user_edited_field", "a resend of the refused id stays refused");
  assert.equal(await guards.verifyHumanEdit(TAB, 7, "r2", match(7)), null, "a new request id goes through");
  assert.equal(await guards.verifyHumanEdit(TAB, 8, "r3", match(8)), null, "an untouched field goes through");
  assert.equal(await guards.verifyHumanEdit(TAB, 9, "r4", match(9)), null, "password fields are never baselined");
  assert.deepEqual(asked, [[7, ""], [8, ""]]);
});

test("a write without an element ref after a person's episode is refused once; the agent's own write clears it", async () => {
  const guards = createAutomationCollabGuards();
  const never = async (): Promise<{ readonly matches: boolean }> => { throw new Error("nothing to compare without a node"); };
  assert.equal(await guards.verifyHumanEdit(TAB, null, "a1", never), null, "no episode: typing at the focus goes ahead");
  guards.noteHumanEpisode(TAB);
  assert.equal((await guards.verifyHumanEdit(TAB, null, "a2", never))?.reason, "user_edited_field");
  assert.equal((await guards.verifyHumanEdit(TAB, null, "a2", never))?.reason, "user_edited_field", "same id: same answer");
  assert.equal(await guards.verifyHumanEdit(TAB, null, "a3", never), null, "the next write goes through");
  guards.noteHumanEpisode(TAB);
  guards.noteAgentFieldWrite(TAB, 4, "agent text");
  assert.equal(await guards.verifyHumanEdit(TAB, null, "a4", never), null, "a verified ref write since the episode clears it");
});

test("without a person's episode no field is checked, and the agent's own writes become the baseline", async () => {
  const guards = createAutomationCollabGuards();
  let calls = 0;
  const match = async () => { calls += 1; return { matches: false }; };
  guards.markObserved(TAB, [emptyField(7)]);
  assert.equal(await guards.verifyHumanEdit(TAB, 7, "b1", match), null);
  assert.equal(calls, 0);
  guards.noteAgentFieldWrite(TAB, 7, "agent text");
  guards.noteHumanEpisode(TAB);
  const asked: string[] = [];
  assert.equal(await guards.verifyHumanEdit(TAB, 7, "b2", async (expected: string) => { asked.push(expected); return { matches: true }; }), null);
  assert.deepEqual(asked, ["agent text"]);
  guards.noteAgentFieldWrite(TAB, 7, null);
  guards.noteHumanEpisode(TAB);
  assert.equal(await guards.verifyHumanEdit(TAB, 7, "b3", match), null, "an append-only type leaves the value unknown: nothing to compare");
});

test("a sensitive field that cannot be compared goes through; other check failures are returned", async () => {
  const guards = createAutomationCollabGuards();
  guards.markObserved(TAB, [emptyField(1), emptyField(2)]);
  guards.noteHumanEpisode(TAB);
  assert.equal(await guards.verifyHumanEdit(TAB, 1, "c1", async () => refusal("redaction_refused", "sensitive")), null);
  const failed = await guards.verifyHumanEdit(TAB, 2, "c2", async () => refusal("tab_closed", "gone"));
  assert.equal(failed?.reason, "tab_closed");
  guards.clearTab(TAB);
  assert.equal(await guards.verifyHumanEdit(TAB, 2, "c3", async () => ({ matches: false })), null);
});
