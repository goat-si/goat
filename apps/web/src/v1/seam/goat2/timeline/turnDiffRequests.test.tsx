// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, item, line } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";
import { useTurnDiffFromHost } from "./turnDiffFromHost.ts";
import { TimelineIsGitRepoContext } from "./threadContext.ts";
import { backgroundDiff } from "./backgroundDiff.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("background turn diff reads", () => {
  it("stops retrying a persistently busy host after three attempts", async () => {
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const requests = vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("too many diff reads in flight on this connection"));
    await expect(backgroundDiff(client, { threadId: "t", scope: "turn", ignoreWhitespace: true }, new AbortController().signal)).rejects.toThrow("too many diff reads");
    expect(requests).toHaveBeenCalledTimes(3);
  });
  it("bounds reads when 100 turns mount and skips known non-Git threads", async () => {
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const requests = vi.spyOn(client, "vcsDiff")
      .mockRejectedValueOnce(new Error("too many diff reads in flight on this connection"))
      .mockImplementation(() => new Promise(() => {}));
    await new Promise((resolve) => setTimeout(resolve, 30));
    const t = "2026-12-01T00:00:00.000Z";
    const lines = Array.from({ length: 100 }, (_, i) => [
      line(i * 3 + 1, t, { type: "run.started", runId: `r-${i}`, inputIds: [], generation: 1, engineRef: null }),
      line(i * 3 + 2, t, { type: "item.completed", runId: `r-${i}`, engineLocator: null, item: item("t", `r-${i}`, `a-${i}`, t, { type: "assistant_message", messageId: `a-${i}`, text: "Done", streaming: false }) }),
      line(i * 3 + 3, t, { type: "run.finished", runId: `r-${i}`, outcome: "completed" }),
    ]).flat();
    const projected = projectGoat2Lines("t", lines);
    const summaries = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs));
    expect(summaries).toHaveLength(100);
    function Turn({ index }: { index: number }) { useTurnDiffFromHost(summaries[index]!, "t"); return null; }
    const container = document.createElement("div");
    const root = createRoot(container);
    const render = (isGitRepo: boolean) => createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(TimelineIsGitRepoContext.Provider, { value: isGitRepo, children: summaries.map((_, index) => createElement(Turn, { key: index, index })) }) });
    await act(async () => { root.render(render(false)); });
    expect(requests).not.toHaveBeenCalled();
    await act(async () => { root.render(render(true)); });
    expect(requests.mock.calls.length).toBeGreaterThan(0);
    expect(requests.mock.calls.length).toBeLessThanOrEqual(4);
    expect(container.querySelector('[role="alert"]')).toBeNull();
    await act(async () => { root.unmount(); });
  });
});
