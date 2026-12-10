import { describe, expect, it } from "vitest";
import { line } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { setup, tick } from "./client.test-utils.ts";

describe("usage limit demo host", () => {
  it("dismisses all open usage limits and replays the limited run", async () => {
    const world = demoWorld();
    const thread = world.threads["t-main"]!;
    thread.lines.push(line(2, "2026-12-01T00:00:00Z", { type: "run.started", runId: "r-limit", inputIds: [], generation: 1, engineRef: null }));
    thread.lines.push(line(3, "2026-12-01T00:00:01Z", { type: "run.finished", runId: "r-limit", outcome: "failed" }));
    for (const [seq, id] of [[4, "usage_limit:1:r-limit"], [5, "usage_limit:2:r-limit"]] as const)
      thread.lines.push(line(seq, "2026-12-01T00:00:02Z", { type: "request.opened", requestId: id, runId: null, itemId: null, kind: "usage_limit", summary: "Limited" }));
    const { client, fake } = setup("open", world);
    await tick(5);
    expect((await client.command({ type: "resolve_request", threadId: "t-main", requestId: "usage_limit:1:r-limit", outcome: "accept" })).ok).toBe(false);
    expect((await client.command({ type: "resolve_request", threadId: "t-main", requestId: "usage_limit:1:r-limit", outcome: "cancel" })).ok).toBe(true);
    expect(fake.world.threads["t-main"]!.lines.filter((entry) => entry.type === "request.resolved" && entry.outcome === "cancel")).toHaveLength(2);
    expect((await client.command({ type: "retry_thread", threadId: "t-main", expectedRunId: "r-limit" })).ok).toBe(true);
  });

});
