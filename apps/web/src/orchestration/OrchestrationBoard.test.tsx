// @vitest-environment jsdom
// P15-6: the Live Orchestration Board over one thread group across three machines (the "orchestration" demo scene's
// cards): members by machine with live status, tokens and cost, the needs-you reason, open pull requests, and the stop
// each member gets (force stop on this machine, the ordinary relayed stop on another).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard, ThreadGroup } from "@goat2/contracts-rs";
import { threadKey } from "@goat2/client";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { withOrchestration, ORCHESTRATION_LEAD, ORCHESTRATION_MACHINES } from "../host/demoOrchestration.ts";
import type { FakeWorld } from "../host/fakeHost.ts";
import { boardView, forceStopRequest } from "../features/orchestration/index.ts";
import { OpenOrchestrationBoard, OrchestrationBoard } from "./OrchestrationBoard.tsx";

const mocks = vi.hoisted(() => ({ confirm: vi.fn(async () => true) }));
vi.mock("../confirmDialog.ts", () => ({ confirmWithDialogFallback: mocks.confirm }));
// The dialog shell (base-ui, gt-react) is the kit's and has its own browser tests; here it is plain elements.
vi.mock("../components/ui/dialog.tsx", async () => {
  const { createElement } = await import("react");
  const plain = (tag: string) => ({ children, ...props }: { children?: React.ReactNode }) => createElement(tag, props, children);
  return { Dialog: ({ children }: { children?: React.ReactNode }) => children, DialogPopup: plain("div"), DialogHeader: plain("div"), DialogTitle: plain("h2"), DialogDescription: plain("p"), DialogPanel: plain("div") };
});
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function scene(): { group: ThreadGroup; cards: Record<string, ThreadCard> } {
  const world = { threads: {} } as unknown as FakeWorld;
  const [group] = withOrchestration(world);
  const cards: Record<string, ThreadCard> = {};
  for (const { card } of Object.values(world.threads)) cards[threadKey(card.id, card.machine ?? null)] = card;
  return { group: group!, cards };
}

beforeEach(() => {
  setWebLocaleForTest("en");
  mocks.confirm.mockClear();
});
afterEach(() => {
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("boardView", () => {
  it("lays one group out by machine, this machine first, and adds up its members", () => {
    const { group, cards } = scene();
    const view = boardView(group, cards);
    expect(view.machines.map((m) => [m.local ? "this" : m.name, m.members.map((x) => x.threadId)])).toEqual([
      ["this", [ORCHESTRATION_LEAD, "t-orch-store"]],
      ["Build Box", ["t-orch-ci"]],
      ["Studio Mac", ["t-orch-board"]],
    ]);
    expect(view.running).toBe(2);
    expect(view.needsYou).toBe(1);
    expect(view.idle).toBe(1);
    expect(view.usedTokens).toBe(182_400 + 96_200 + 140_900 + 38_700);
    expect(view.costs.USD).toBeCloseTo(1.84 + 0.71 + 1.12 + 0.29);
    expect(view.openPullRequests).toBe(1);
    // A remote member keeps its machine, so focus and stop reach it there.
    const remote = view.machines[1]!.members[0]!;
    expect(remote.key).toBe(threadKey("t-orch-ci", ORCHESTRATION_MACHINES.build));
    expect(remote.local).toBe(false);
  });

  it("fences a force stop to the run the board shows", () => {
    const { group, cards } = scene();
    const lead = boardView(group, cards).machines[0]!.members[0]!;
    expect(forceStopRequest(lead, "why")).toEqual({ op: "force_stop", input: { threadId: ORCHESTRATION_LEAD, reason: "why", runId: "run-orch-lead" } });
  });
});

describe("OrchestrationBoard", () => {
  it("reads the members the host held back, so the totals cover every member", async () => {
    const { group, cards } = scene();
    const { "t-orch-store": _held, ...sent } = cards;
    const lookupProjectCards = vi.fn(async (_keys: readonly string[]) => true);
    const client = {
      watchThreadGroups: (cb: (feed: { supported: boolean; live: boolean; groups: ThreadGroup[]; refusal: null }) => void) => { cb({ supported: true, live: true, groups: [group], refusal: null }); return () => {}; },
      subscribe: () => () => {}, getSnapshot: (() => { const snapshot = { state: { cards: sent } }; return () => snapshot; })(),
      changeOrchestration: vi.fn(async () => ({ ok: true })), command: vi.fn(async () => ({ ok: true })),
      projectPages: { partial: true }, lookupProjectCards,
    };
    const root = createRoot(document.body.appendChild(document.createElement("div")));
    await act(async () => root.render(createElement(OpenOrchestrationBoard, { groupId: group.groupId, client, onOpenThread: () => {}, onError: () => {} })));
    expect(lookupProjectCards.mock.calls).toEqual([[["t-orch-store"]]]);
    act(() => root.unmount());
  });

  it("shows each member's state and stops a member the way its machine allows", async () => {
    const { group, cards } = scene();
    const client = {
      watchThreadGroups: () => () => {},
      subscribe: () => () => {},
      getSnapshot: () => ({ state: { cards } }),
      changeOrchestration: vi.fn(async () => ({ ok: true })),
      command: vi.fn(async () => ({ ok: true })),
    };
    const opened: string[] = [];
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => root.render(createElement(OrchestrationBoard, { group, cards, client, onClose: () => {}, onOpenThread: (key: string) => opened.push(key), onError: () => {} })));
    const board = document.querySelector("[data-orchestration-board='tg-rollout']");
    expect(board).not.toBeNull();
    expect(document.querySelectorAll("[data-board-machine]")).toHaveLength(3);
    const summary = document.querySelector("[data-board-summary]")?.textContent ?? "";
    expect(summary).toContain("Running 2");
    expect(summary).toContain("Needs you 1");
    expect(summary).toContain("Open PRs 1");
    expect(summary).toMatch(/Cost \$3\.96/);
    expect(document.querySelector("[data-board-needs-you]")?.textContent).toContain("Show remote members first");
    expect(document.querySelector("[data-board-pr]")?.getAttribute("href")).toBe("https://github.com/goat-si/goat/pull/5571");

    // This machine's running lead: force stop, fenced to its run.
    const lead = document.querySelector<HTMLButtonElement>("[data-board-stop='" + ORCHESTRATION_LEAD + "']");
    expect(lead?.dataset.boardStopKind).toBe("force");
    await act(async () => lead?.click());
    expect(client.changeOrchestration).toHaveBeenCalledWith({ op: "force_stop", input: { threadId: ORCHESTRATION_LEAD, reason: "Force stopped from the orchestration board", runId: "run-orch-lead" } });

    // Build Box's running worker: the ordinary stop, sent to its machine.
    const ciKey = threadKey("t-orch-ci", ORCHESTRATION_MACHINES.build);
    const remote = document.querySelector<HTMLButtonElement>("[data-board-stop='" + CSS.escape(ciKey) + "']");
    expect(remote?.dataset.boardStopKind).toBe("stop");
    await act(async () => remote?.click());
    expect(client.command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t-orch-ci", machine: ORCHESTRATION_MACHINES.build });
    expect(mocks.confirm).toHaveBeenCalledTimes(2);

    // An idle member has nothing to stop; Open focuses any member.
    expect(document.querySelector("[data-board-stop='t-orch-store']")).toBeNull();
    act(() => document.querySelector<HTMLButtonElement>("[data-board-focus='t-orch-store']")?.click());
    expect(opened).toEqual(["t-orch-store"]);
    act(() => root.unmount());
  });

  it("says so when the group is gone", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const client = { watchThreadGroups: () => () => {}, subscribe: () => () => {}, getSnapshot: () => ({ state: { cards: {} } }), changeOrchestration: vi.fn(), command: vi.fn() };
    act(() => root.render(createElement(OrchestrationBoard, { group: null, cards: {}, client, onClose: () => {}, onOpenThread: () => {}, onError: () => {} })));
    expect(document.body.textContent).toContain("This thread group was deleted.");
    act(() => root.unmount());
  });
});
