import { describe, expect, it } from "vitest";

import {
  activeThreadSortKey,
  generateSpreadPinOrderKeys,
  pinOrderKeyBetween,
  planPinnedReorder,
  resolveSettledThreadTimestamp,
  sortActiveThreadsByOrderKey,
  sortThreads,
  type ThreadSortInput,
} from "./threadSort.ts";

type TestThread = { readonly id: string } & ThreadSortInput;

function makeThread(overrides: Partial<TestThread> = {}): TestThread {
  return {
    id: "thread-1",
    createdAt: "2026-03-09T10:00:00.000Z",
    updatedAt: "2026-03-09T10:00:00.000Z",
    messages: [],
    latestUserMessageAt: null,
    ...overrides,
  };
}

describe("resolveSettledThreadTimestamp", () => {
  const settled = "2026-03-09T10:00:00.000Z";
  const message = "2026-03-09T11:00:00.000Z";
  const updatedAt = "2026-03-09T12:00:00.000Z";
  it.each([
    [settled, message, settled],
    ["invalid", message, message],
    [null, null, updatedAt],
  ])("uses settlement then user activity then update time (%s)", (settledAt, latestUserMessageAt, expected) => {
    expect(resolveSettledThreadTimestamp({ settledAt, latestUserMessageAt, latestRun: null, updatedAt })).toBe(expected);
  });
});

describe("sortThreads", () => {
  const at = (minute: string) => `2026-03-09T10:${minute}:00.000Z`;

  it.each(["created_at", "updated_at"] as const)(
    "preserves references, input order and descending id ties for %s",
    (sortOrder) => {
      const threads = Object.freeze([
        makeThread({ id: "a" }),
        makeThread({ id: "z" }),
        makeThread({ id: "invalid-a", createdAt: "invalid", updatedAt: "invalid" }),
        makeThread({ id: "invalid-z", createdAt: "invalid", updatedAt: "invalid" }),
      ]);
      const sorted = sortThreads(threads, sortOrder);
      expect(sorted).toEqual([threads[1], threads[0], threads[3], threads[2]]);
      expect(sorted[0]).toBe(threads[1]);
      expect(threads[0]?.id).toBe("a");
    },
  );

  it("falls back to updatedAt and createdAt when user timestamps are invalid", () => {
    const threads = [
      makeThread({ id: "a", latestUserMessageAt: "bad", updatedAt: at("05") }),
      makeThread({ id: "b", latestUserMessageAt: "bad", createdAt: "invalid", updatedAt: "invalid" }),
      makeThread({ id: "c", latestUserMessageAt: "bad", createdAt: at("06"), updatedAt: "invalid" }),
    ];
    expect(sortThreads(threads, "updated_at").map((thread) => thread.id)).toEqual(["c", "a", "b"]);
  });

  it("falls back to the latest valid user message when latestUserMessageAt is invalid", () => {
    const messages = [
      { role: "user", createdAt: at("05") },
      { role: "assistant", createdAt: at("30") },
      { role: "user", createdAt: at("20") },
    ] as const;
    const sorted = sortThreads([
      makeThread({ id: "thread-1", latestUserMessageAt: "invalid", messages }),
      makeThread({ id: "thread-2", createdAt: at("15"), updatedAt: at("15") }),
    ], "updated_at");
    expect(sorted.map((thread) => thread.id)).toEqual(["thread-1", "thread-2"]);
  });

  it("orders last user message by what the user wrote, not agent messages in the user role", () => {
    const sorted = sortThreads([
      makeThread({ id: "agent-posted", latestUserAuthoredMessageAt: at("00"), latestUserMessageAt: at("30") }),
      makeThread({ id: "user-wrote", latestUserAuthoredMessageAt: at("10"), latestUserMessageAt: at("10") }),
    ], "updated_at");
    expect(sorted.map((thread) => thread.id)).toEqual(["user-wrote", "agent-posted"]);
  });
});

describe("planPinnedReorder with hidden rows", () => {
  it("keeps hidden slots available when inserting between visible neighbors", () => {
    const midpoint = pinOrderKeyBetween("f", "t")!;
    const keysById = new Map([
      ["a", "f"],
      ["b", "t"],
      ["moved", "z"],
      ["snoozed", midpoint],
    ]);
    const assignments = planPinnedReorder({
      orderedIds: ["a", "moved", "b"],
      keysById,
      movedId: "moved",
    });
    expect(assignments).toHaveLength(1);
    const key = assignments[0]!.orderKey;
    expect(key > "f" && key < "t").toBe(true);
    expect(key).not.toBe(midpoint);
    expect(assignments[0]!.id).toBe("moved");
  });

  it("materializes keyless rows without overwriting hidden slots", () => {
    const reserved = generateSpreadPinOrderKeys(6);
    const keysById = new Map<string, string | null>([
      ["a", null],
      ["b", null],
      ["c", null],
      ...reserved.map((key, i) => [`hidden-${i}`, key] as const),
    ]);
    const assignments = planPinnedReorder({ orderedIds: ["c", "a", "b"], keysById, movedId: "c" });
    expect(assignments.map(({ id }) => id)).toEqual(["c", "a", "b"]);
    const keys = assignments.map(({ orderKey }) => orderKey);
    expect(keys).toEqual([...keys].sort());
    expect(new Set(keys).size).toBe(3);
    expect(keys.every((key) => !reserved.includes(key))).toBe(true);
  });
});

describe("generateSpreadPinOrderKeys", () => {
  it.each([0, 1, 650, 675, 676, 1_001, 2_000])(
    "leaves unique, insertable keys for %i threads",
    (count) => {
      const keys = generateSpreadPinOrderKeys(count);
      expect(keys).toHaveLength(count);
      expect(new Set(keys).size).toBe(count);
      expect([...keys].sort()).toEqual(keys);
      for (let index = 0; index < keys.length; index += 1) {
        const before = keys[index - 1] ?? null;
        const after = keys[index]!;
        expect(after).toMatch(/^[a-z]*[b-z]$/);
        const between = pinOrderKeyBetween(before, after);
        expect(between).not.toBeNull();
        expect(between! < after).toBe(true);
        if (before !== null) expect(between! > before).toBe(true);
      }
    },
  );
});

describe("sortActiveThreadsByOrderKey", () => {
  it("moves user prompts up while streaming and automatic wakes keep their places", () => {
    const older = {
      id: "older",
      createdAt: "2026-03-01T00:00:00Z",
      updatedAt: "2026-03-04T00:00:00Z",
      latestUserMessageAt: "2026-03-04T00:00:00Z",
      latestUserAuthoredMessageAt: null as string | null | undefined,
    };
    const newer = { id: "newer", createdAt: "2026-03-02T00:00:00Z" };
    const ids = (thread: typeof older) =>
      sortActiveThreadsByOrderKey([thread, newer]).map((item) => item.id);
    expect(ids(older)).toEqual(["newer", "older"]);
    expect(ids({ ...older, latestUserAuthoredMessageAt: "2026-03-03T00:00:00Z" })).toEqual([
      "older",
      "newer",
    ]);
    expect(ids({ ...older, latestUserAuthoredMessageAt: undefined })).toEqual(["older", "newer"]);
  });

  it("keeps new and reopened threads ahead of the saved order", () => {
    const sorted = sortActiveThreadsByOrderKey([
      { id: "arranged-first", createdAt: "2026-03-09T09:00:00.000Z", activeOrderKey: "f" },
      { id: "new", createdAt: "2026-03-09T11:00:00.000Z", activeOrderKey: null },
      {
        id: "arranged-last", createdAt: "2026-03-09T12:00:00.000Z",
        unsettledAt: "2026-03-09T13:00:00.000Z", activeOrderKey: "t",
      },
      { id: "reopened", createdAt: "2026-03-01T09:00:00.000Z", unsettledAt: "2026-03-09T12:00:00.000Z" },
    ]);
    expect(sorted.map((thread) => thread.id)).toEqual([
      "reopened",
      "new",
      "arranged-first",
      "arranged-last",
    ]);
  });

  it("places an arranged thread between unarranged ones without arranging them", () => {
    const newer = { id: "newer", createdAt: "2026-03-09T12:00:00.000Z" };
    const older = { id: "older", createdAt: "2026-03-09T10:00:00.000Z", unsettledAt: null };
    const arranged = {
      id: "arranged",
      createdAt: "2026-03-01T09:00:00.000Z",
      activeOrderKey: pinOrderKeyBetween(activeThreadSortKey(newer), activeThreadSortKey(older)),
    };
    const brandNew = { id: "brand-new", createdAt: "2026-03-10T09:00:00.000Z" };
    const saved = { id: "saved", createdAt: "2026-03-11T09:00:00.000Z", activeOrderKey: "b" };
    expect(
      sortActiveThreadsByOrderKey([saved, older, arranged, newer, brandNew]).map(
        (thread) => thread.id,
      ),
    ).toEqual(["brand-new", "newer", "arranged", "older", "saved"]);
  });

  it("breaks equal order keys and timestamps by thread then environment", () => {
    for (const activeOrderKey of [null, "m"]) {
      const threads = [
        { id: "thread-b", environmentId: "env-a" },
        { id: "thread-a", environmentId: "env-b" },
        { id: "thread-a", environmentId: "env-a" },
      ].map((thread) => ({
        ...thread,
        createdAt: "2026-03-09T10:00:00.000Z",
        activeOrderKey,
      }));
      expect(
        sortActiveThreadsByOrderKey(threads).map(
          (thread) => `${thread.id}:${thread.environmentId}`,
        ),
      ).toEqual(["thread-a:env-a", "thread-a:env-b", "thread-b:env-a"]);
    }
  });

  it("materializes a large active list without changing the requested order", () => {
    const threads = Array.from({ length: 1_200 }, (_, index) => ({
      id: String(index),
      createdAt: "2026-03-09T10:00:00.000Z",
      activeOrderKey: null as string | null,
    }));
    const orderedIds = threads.map((thread) => thread.id).toReversed();
    const assignments = planPinnedReorder({
      orderedIds,
      movedId: orderedIds[0]!,
      keysById: new Map(threads.map((thread) => [thread.id, thread.activeOrderKey])),
    });
    const keys = new Map(assignments.map((assignment) => [assignment.id, assignment.orderKey]));
    const updated = threads.map((thread) => ({ ...thread, activeOrderKey: keys.get(thread.id) }));
    expect(sortActiveThreadsByOrderKey(updated).map((thread) => thread.id)).toEqual(orderedIds);
  });
});
