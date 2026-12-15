import { expect, it } from "vitest";
import { canNestThread, hasDisplayParent, isParentRow } from "./threadParent.ts";

type Card = Parameters<typeof canNestThread>[0];
const node = (id: string, extra: Partial<Card> = {}): Card => ({
  id, archivedAt: null, parent: null, ...extra,
});
const source = node("source");
const target = node("target");
const launch = (threadId: string, environmentId?: string) => ({ kind: "launch", threadId, environmentId });

it("follows the hidden owner's edge even if the subagent carries an override", () => {
  const child = node("child", { parent: { threadId: source.id }, organizedParentThreadId: null });
  const descendant = node("nested", { launchedBy: launch(child.id) });
  expect(canNestThread(source, descendant, () => child)).toBe(false);
  const detached = { ...descendant, organizedParentThreadId: null };
  expect(hasDisplayParent(detached)).toBe(false);
  expect(canNestThread(source, detached, () => undefined)).toBe(true);
  expect(canNestThread(source, { ...detached, organizedParentThreadId: source.id }, () => source)).toBe(false);
});

it("refuses hidden endpoints, self, missing ancestors, repeated IDs and chains longer than 256", () => {
  for (const hidden of [node("task", { parent: { threadId: "p" } }), node("side", { sideChatOf: "s" }), node("old", { archivedAt: "then" })]) {
    expect(isParentRow(hidden)).toBe(false);
    expect(canNestThread(hidden, target, () => undefined)).toBe(false);
    expect(canNestThread(source, hidden, () => undefined)).toBe(false);
  }
  expect(canNestThread(source, source, () => undefined)).toBe(false);
  const missing = node("a", { organizedParentThreadId: "b" });
  expect(canNestThread(source, missing, () => undefined)).toBe(false);
  expect(canNestThread(source, missing, () => node("b", { organizedParentThreadId: "b" }))).toBe(false);
  const chain = (id: string) => node(id, { organizedParentThreadId: id === "1" ? null : String(Number(id) - 1) });
  expect(canNestThread(source, chain("256"), chain)).toBe(true);
  expect(canNestThread(source, chain("257"), chain)).toBe(false);
});

it("resolves an explicitly local launch, refusing unverified or other-machine ancestry", () => {
  const launched = node("nested", { launchedBy: launch(target.id, "local") });
  expect(canNestThread(source, launched, () => target)).toBe(false);
  expect(canNestThread(source, launched, () => target, "local")).toBe(true);
  const remote = { machine: { nodeId: "remote", name: "Remote" } };
  expect(canNestThread({ ...source, ...remote }, { ...launched, ...remote }, () => target, "local")).toBe(false);
});
