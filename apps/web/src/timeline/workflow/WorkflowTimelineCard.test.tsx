// @vitest-environment jsdom
import type { HostSnapshot } from "@goat2/client";
import type { OrchestrationV2TurnItem } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TimelineRowCtx, type TimelineRowSharedState } from "../../components/chat/timelineRowContext.ts";
import { demoWorkflowRun } from "../../host/demoWorkflow.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { TimelineThreadContext } from "../threadContext.ts";
import { WorkflowTimelineCard } from "./WorkflowTimelineCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../useOpenNativeAgent.ts", () => ({
  useOpenNativeAgent: () => vi.fn(),
}));

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
});

type SubagentItem = Extract<OrchestrationV2TurnItem, { type: "subagent" }>;

function subagentItem(status: SubagentItem["status"], prompt: string): SubagentItem {
  const now = DateTime.makeUnsafe("2026-12-29T00:00:00.000Z");
  return {
    id: "wf-item-1",
    threadId: "t1",
    runId: "r1",
    status,
    title: "Workflow",
    startedAt: now,
    completedAt: status === "completed" ? now : null,
    updatedAt: now,
    type: "subagent",
    origin: "provider_native",
    subagentId: "wf-task-1",
    driver: "antigravity",
    prompt,
    result: null,
  } as unknown as SubagentItem;
}

describe("WorkflowTimelineCard subscription hygiene", () => {
  it("subscribes zero times for completed workflows with prompt and keeps stable subscribe identity across active re-renders", () => {
    let subscribeCalls = 0;
    const listeners = new Set<() => void>();
    const snapshot = {
      connection: "open",
      fromCache: false,
      outbox: [],
      state: { threads: { t1: { liveWork: { items: [] }, endingWork: [] } }, cards: {}, bots: {} },
    } as unknown as HostSnapshot;
    const client = {
      getSnapshot: () => snapshot,
      setDocumentHidden: () => {},
      subscribe: (cb: () => void) => {
        subscribeCalls += 1;
        listeners.add(cb);
        return () => listeners.delete(cb);
      },
    } as unknown as HostClient;

    const rowCtx = {
      timestampFormat: "24-hour",
      workGroupViewState: { expandedEntries: new Set<string>() },
      onToggleWorkEntry: vi.fn(),
    } as unknown as TimelineRowSharedState;

    const container = document.createElement("div");
    document.body.append(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const renderWith = (item: SubagentItem, workflow: ReturnType<typeof demoWorkflowRun>) => {
      act(() => {
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
            <TimelineThreadContext.Provider value={"t1" as never}>
              <TimelineRowCtx value={rowCtx}>
                <WorkflowTimelineCard item={item} workflow={workflow} />
              </TimelineRowCtx>
            </TimelineThreadContext.Provider>
          </HostProvider>,
        );
      });
    };

    // Completed workflow with prompt already present -> 0 live subscriptions.
    renderWith(subagentItem("completed", "export const meta = {};"), demoWorkflowRun("finished"));
    expect(subscribeCalls).toBe(0);
    expect(listeners.size).toBe(0);

    // Running workflow -> subscribes once per hook, and re-rendering does NOT unsubscribe/resubscribe.
    const runningWorkflow = demoWorkflowRun("running");
    const runningItem = subagentItem("running", "export const meta = {};");
    renderWith(runningItem, runningWorkflow);
    const afterFirstActive = subscribeCalls;
    expect(afterFirstActive).toBe(3);

    renderWith({ ...runningItem, title: "Workflow (updated)" }, { ...runningWorkflow });
    expect(subscribeCalls).toBe(afterFirstActive);
  });
});
