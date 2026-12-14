import { describe, expect, it } from "vitest";
import { buildPersistenceControlCommand, persistenceEnabled, supportsPersistence, withPersistence, withoutPersistence } from "./persistence.ts";

const available = [
  { type: "boolean", id: "persistenceMode" },
  { type: "select", id: "reasoningEffort", currentValue: "medium", options: [{ id: "low" }, { id: "medium" }] },
] as const;
const selection = { instanceId: "local", model: "model", options: [{ id: "serviceTier", value: "default" }, { id: "reasoningEffort", value: "low" }] };

describe("thread persistence", () => {
  it("requires the dedicated capability and never opts in by default", () => {
    expect(supportsPersistence(undefined)).toBe(false);
    expect(supportsPersistence([available[1]])).toBe(false);
    expect(withPersistence(selection, [], true)).toBe(selection);
    expect(persistenceEnabled(selection)).toBe(false);
    expect(supportsPersistence(available)).toBe(true);
  });

  it("round trips a nondefault effort and tier without leaking into new chats", () => {
    const next = withPersistence(selection, available, true);
    expect(persistenceEnabled(next)).toBe(true);
    expect(withoutPersistence(next)).toEqual(selection);
    const off = withPersistence(next, [], false);
    expect(off.options).toEqual([...selection.options, { id: "persistenceMode", value: false }]);
    expect(persistenceEnabled(off)).toBe(false);
    expect(withoutPersistence(off)).toEqual(selection);
  });

  it("pins the ordinary default before enabling, and replaces a legacy persistent effort", () => {
    const legacy = { ...selection, options: [{ id: "reasoningEffort", value: "persistent" }] };
    expect(persistenceEnabled(legacy)).toBe(true);
    expect(withPersistence(legacy, available, false).options).toEqual([
      { id: "reasoningEffort", value: "medium" }, { id: "persistenceMode", value: false },
    ]);
    expect(withPersistence({ ...selection, options: [] }, available, true).options).toContainEqual({ id: "reasoningEffort", value: "medium" });
  });

  it("binds the observed run and owning machine", () => {
    const machine = { nodeId: "node", name: "desk" };
    expect(buildPersistenceControlCommand({ threadId: "t", action: "resume", expectedRunId: "r", machine })).toEqual({
      type: "persistence_control", action: "resume", threadId: "t", expectedRunId: "r", machine,
    });
  });
});
