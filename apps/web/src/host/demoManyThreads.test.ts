import { describe, expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { withManyThreads } from "./demoManyThreads.ts";

describe("many threads scene", () => {
  it("adds 500 threads across four projects and the requested sections", () => {
    const world = withManyThreads(demoWorld());
    const threads = Object.values(world.threads).filter((t) => t.card.id.startsWith("many-thread-"));
    expect(threads).toHaveLength(500);
    expect(new Set(threads.map((t) => t.card.projectId)).size).toBe(4);
    expect(threads.filter(({ card }) => card.status === "running" || card.status === "needs_you" || card.unread)).toHaveLength(20);
    expect(threads.filter(({ card }) => card.pinnedAt)).toHaveLength(30);
    expect(threads.filter(({ card }) => card.snoozedUntil)).toHaveLength(20);
    expect(threads.filter(({ card }) => card.settledAt)).toHaveLength(430);
    expect(threads.every(({ lines }) => lines.some((l) => l.type === "input.accepted") && lines.some((l) => l.type === "run.finished"))).toBe(true);
  });
});
