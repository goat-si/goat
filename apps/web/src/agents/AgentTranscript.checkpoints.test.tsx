// @vitest-environment jsdom
// A subagent transcript is a read view of the child thread: it never reads the child's checkpoint list, so it can never
// show "Checkpoints didn't load · Retry" (seen on a running remote child thread on another machine).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h("div", { "data-mock-legend-list": "" },
      props.data.map((item, index) => h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index }))),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null);
  },
}));
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { AgentTranscript } from "./AgentTranscript.tsx";
import type { AgentEntry } from "./model.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList;
}

function makeCard(id: string): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return { ...base, id, kind: "user", projectId: "proj-1", sideChatOf: undefined } as unknown as ThreadCard;
}

function twoTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  return [
    makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Explain architecture", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["u-1"], generation: 1, engineRef: null }),
    makeLine(3, t1, { type: "item.completed", runId: "r-1", engineLocator: null, item: makeItem(threadId, "r-1", "a-1", t1, { type: "assistant_message", messageId: "a-1", text: "Architecture overview.", streaming: false }) }),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    makeLine(5, t2, { type: "input.accepted", inputId: "u-2", text: "Add helper", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["u-2"], generation: 1, engineRef: null }),
    makeLine(7, t3, { type: "item.completed", runId: "r-2", engineLocator: null, item: makeItem(threadId, "r-2", "a-2", t3, { type: "assistant_message", messageId: "a-2", text: "Added helper.", streaming: false }) }),
    makeLine(8, t3, { type: "run.finished", runId: "r-2", outcome: "completed" }),
  ];
}

/** The thread's checkpoint list read (scope turn, no run): the read that feeds the "Checkpoints didn't load" banner. */
function turnListReads(client: HostClient): number {
  return vi.mocked(client.vcsDiff).mock.calls.filter(([input]) => input.scope === "turn" && input.runId === undefined).length;
}

describe("AgentTranscript checkpoints", () => {
  let container: HTMLDivElement;
  let root: Root;
  beforeEach(() => {
    useCheckpointRollbackStore.getState().resetForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  it("never reads the child thread's checkpoint list or shows the load banner", async () => {
    const world = demoWorld();
    const card = makeCard("child-1");
    const childLines = twoTurnLines(card.id);
    world.threads[card.id] = { card, lines: childLines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockRejectedValue(new Error("no such thread"));
    const agent = {
      key: `thread:${card.id}`, origin: "app_owned", parentThreadId: "parent-1", childThreadId: card.id, viewThreadId: card.id,
      itemId: null, runId: null, driver: null, subagentId: null, title: "Child", task: "Add helper", providerInstanceId: null,
      model: null, effort: null, lifecycle: "running", needsYou: false, createdAt: 1, updatedAt: 1, summary: null,
      canOpen: true, canStop: true, canOpenDetail: true,
    } as AgentEntry;
    await act(async () => {
      root.render(createElement(HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(AgentTranscript, {
          agent,
          data: { kind: "available", activity: null, finalResponse: null, thread: { lines: childLines, streaming: {}, running: {}, streamKinds: {}, cwd: "/repo" } },
          onOpenThread: vi.fn(),
        }),
      }));
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(turnListReads(client)).toBe(0);
    expect(container.querySelector("[data-checkpoint-load-error]")).toBeNull();
    expect(container.textContent).not.toContain("Checkpoints didn't load");
    expect(container.textContent).toContain("Added helper.");
  });
});
