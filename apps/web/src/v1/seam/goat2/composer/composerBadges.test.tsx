// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import { blankCard, item } from "../../../../host/fakeHost.ts";
import { ChildThreadApprovals, deriveChildThreadApprovals } from "./ChildThreadApprovals.tsx";
import { ComposerTasksBadge, deriveComposerTasks } from "./ComposerTasksBadge.tsx";
import { threadKey } from "../../../../host/threadIdentity.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-01T12:00:00.000Z";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
});

function render(node: React.ReactNode): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(node);
  });
  return container;
}

function makeCard(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    ...blankCard(id, "thread", `Thread ${id}`, T, {
      botId: null,
      parent: null,
      model: "m",
      cwd: "/tmp/repo",
    }),
    ...patch,
  };
}

describe("ChildThreadApprovals", () => {
  it("opens the remote child and excludes a local child with matching ids", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const parent = threadKey("parent", machine);
    const child = threadKey("child", machine);
    const cards = {
      parent: makeCard("parent"),
      child: makeCard("child", { title: "Local", parent: { threadId: "parent", byItemId: "i" }, status: "needs_you" }),
      [parent]: makeCard("parent", { machine }),
      [child]: makeCard("child", { machine, title: "Remote", parent: { threadId: "parent", byItemId: "i" }, status: "needs_you" }),
    };
    expect(deriveChildThreadApprovals(parent, cards)).toMatchObject([{ threadId: child, title: "Remote", kind: "approval" }]);
  });
  it("returns null when no child threads need input", () => {
    const cards = {
      parent: makeCard("parent"),
      childOk: makeCard("childOk", { parent: { threadId: "parent", byItemId: "i1" }, status: "running" }),
    };
    expect(deriveChildThreadApprovals("parent", cards)).toEqual([]);
    const host = render(
      <ChildThreadApprovals parentThreadId="parent" cards={cards} onOpenThread={vi.fn()} />,
    );
    expect(host.querySelector("[data-child-thread-approvals]")).toBeNull();
  });

  it("lists waiting child threads from cards and agents and opens the clicked child thread", () => {
    const onOpenThread = vi.fn();
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent"),
      childA: makeCard("childA", {
        title: "Database migration worker",
        parent: { threadId: "parent", byItemId: "i1" },
        status: "needs_you",
        openAsks: 1,
        needsYou: { kind: "approval", summary: "Run schema migration?" },
      }),
      archivedChild: makeCard("archivedChild", {
        title: "Archived worker",
        parent: { threadId: "parent", byItemId: "i2" },
        status: "needs_you",
        archivedAt: T,
      }),
    };
    const host = render(
      <ChildThreadApprovals
        parentThreadId="parent"
        cards={cards}
        agents={[
          {
            childThreadId: "childB",
            title: "Docs agent",
            needsYou: true,
            summary: "Pick output format",
          },
        ]}
        onOpenThread={onOpenThread}
      />,
    );

    expect(host.querySelector("[data-child-thread-approvals]")).not.toBeNull();
    expect(host.textContent).toContain("2 subagents waiting for input");
    expect(host.textContent).toContain("Database migration worker");
    expect(host.textContent).toContain("Run schema migration?");
    expect(host.textContent).toContain("Docs agent");
    expect(host.textContent).not.toContain("Archived worker");

    const openChildA = host.querySelector<HTMLButtonElement>('[data-open-child-thread="childA"]');
    expect(openChildA).not.toBeNull();
    act(() => {
      openChildA?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("childA");
  });

  it("includes waiting remote task.create and thread.launch children via launchedBy and deduplicates by card id", () => {
    const onOpenThread = vi.fn();
    const cards: Record<string, ThreadCard> = {
      parent: makeCard("parent", {
        status: "needs_you",
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: null,
          environmentLabel: null,
          threadTitle: null,
          via: "thread_launch",
        },
      }),
      [threadKey("remoteTask", { nodeId: "peer-b" })]: makeCard("remoteTask", {
        title: "Remote build worker",
        parent: null,
        machine: { nodeId: "peer-b", name: "Mac Studio" },
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: "peer-a",
          environmentLabel: "Origin Host",
          threadTitle: "Parent",
          via: "delegate_task",
        },
        status: "needs_you",
        openAsks: 1,
        needsYou: { kind: "approval", summary: "Approve remote deploy?" },
        updatedAt: "2026-12-01T12:01:00.000Z",
      }),
      launchedLane: makeCard("launchedLane", {
        title: "Launched feature lane",
        parent: null,
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: null,
          environmentLabel: null,
          threadTitle: "Parent",
          via: "thread_launch",
        },
        status: "needs_you",
        needsYou: { kind: "question", summary: "Which branch target?" },
        updatedAt: "2026-12-01T12:02:00.000Z",
      }),
      bothLinks: makeCard("bothLinks", {
        title: "Dual-linked worker",
        parent: { threadId: "parent", byItemId: "i-both" },
        launchedBy: {
          kind: "launch",
          threadId: "parent",
          environmentId: null,
          environmentLabel: null,
          threadTitle: "Parent",
          via: "delegate_task",
        },
        status: "needs_you",
        needsYou: { kind: "decision", summary: "Pick migration path" },
        updatedAt: "2026-12-01T12:03:00.000Z",
      }),
    };

    const entries = deriveChildThreadApprovals("parent", cards, [
      { childThreadId: "remoteTask", viewThreadId: threadKey("remoteTask", { nodeId: "peer-b" }), title: "Remote build worker", needsYou: true, summary: "dup" },
    ]);
    expect(entries.map((entry) => entry.threadId)).toEqual([threadKey("remoteTask", { nodeId: "peer-b" }), "launchedLane", "bothLinks"]);

    const host = render(
      <ChildThreadApprovals parentThreadId="parent" cards={cards} onOpenThread={onOpenThread} />,
    );
    expect(host.textContent).toContain("3 subagents waiting for input");
    expect(host.textContent).toContain("Remote build worker");
    expect(host.textContent).toContain("Launched feature lane");
    expect(host.textContent).toContain("Dual-linked worker");

    const openRemoteBtn = Array.from(host.querySelectorAll<HTMLButtonElement>('[data-open-child-thread]')).find((button) => button.dataset.openChildThread === threadKey("remoteTask", { nodeId: "peer-b" }));
    act(() => {
      openRemoteBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith(threadKey("remoteTask", { nodeId: "peer-b" }));
  });
});

describe("ComposerTasksBadge", () => {
  it("returns null when there are no plan or todo steps", () => {
    expect(deriveComposerTasks([], {})).toBeNull();
    const host = render(<ComposerTasksBadge lines={[]} running={{}} />);
    expect(host.querySelector("[data-composer-tasks-badge]")).toBeNull();
  });

  it("derives latest todo_list steps from lines and running items and toggles the accessible task list", () => {
    const completedTodo: TurnItem = item("t-1", "r1", "todo-1", T, {
      type: "todo_list",
      planId: "p1",
      steps: [
        { id: "s1", text: "Inspect contracts", status: "completed" },
        { id: "s2", text: "Wire composer widgets", status: "running" },
        { id: "s3", text: "Run unit tests", status: "pending" },
      ],
    });
    const lines: LogLine[] = [
      { type: "item.completed", seq: 1, at: T, runId: "r1", item: completedTodo },
    ];

    const host = render(<ComposerTasksBadge lines={lines} running={{}} />);
    const badge = host.querySelector<HTMLButtonElement>("[data-composer-tasks-badge]");
    expect(badge).not.toBeNull();
    expect(badge?.getAttribute("aria-expanded")).toBe("false");
    expect(host.querySelector("[data-composer-tasks-count]")?.textContent).toBe("1/3 tasks");
    expect(badge?.textContent).toContain("Wire composer widgets");
    expect(host.querySelector("[data-composer-tasks-panel]")).toBeNull();

    act(() => {
      badge?.click();
    });
    expect(badge?.getAttribute("aria-expanded")).toBe("true");
    const panel = host.querySelector("[data-composer-tasks-panel]");
    expect(panel).not.toBeNull();
    expect(panel?.querySelectorAll("li").length).toBe(3);
    expect(panel?.querySelector('[data-task-status="completed"]')?.textContent).toContain("Inspect contracts");
    expect(panel?.querySelector('[data-task-status="in_progress"]')?.textContent).toContain(
      "Wire composer widgets",
    );
    expect(panel?.querySelector('[data-task-status="pending"]')?.textContent).toContain("Run unit tests");

    act(() => {
      badge?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(host.querySelector("[data-composer-tasks-panel]")).toBeNull();
  });

  it("ignores proposed_plan markdown and hides a completed todo_list once the run has settled", () => {
    const planItem: TurnItem = item("t-1", "r1", "plan-1", T, {
      type: "proposed_plan",
      planId: "p2",
      markdown: "- [x] Audit files\n- [ ] Ship update",
      streaming: false,
    });
    expect(deriveComposerTasks([], { "plan-1": planItem })).toBeNull();

    const allDoneTodo: TurnItem = item("t-1", "r1", "todo-done", T, {
      type: "todo_list",
      planId: "p3",
      steps: [
        { id: "s1", text: "Audit files", status: "completed" },
        { id: "s2", text: "Ship update", status: "completed" },
      ],
    });
    const doneLines: LogLine[] = [
      { type: "item.completed", seq: 1, at: T, runId: "r1", item: allDoneTodo },
    ];
    const settledHost = render(<ComposerTasksBadge lines={doneLines} running={{}} isRunning={false} />);
    expect(settledHost.querySelector("[data-composer-tasks-badge]")).toBeNull();

    act(() => {
      root?.render(<ComposerTasksBadge lines={doneLines} running={{}} isRunning={true} />);
    });
    expect(settledHost.querySelector("[data-composer-tasks-count]")?.textContent).toBe("2/2 tasks");
  });
});
