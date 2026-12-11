// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { V1AgentsDetailsSection } from "./V1AgentsDetailsSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const makeCard = (id: string, overrides: Record<string, unknown> = {}) => ({
  ...blankCard(id, "user", id, "2026-12-01T10:00:00Z", { model: "m", cwd: "/" } as unknown as Parameters<typeof blankCard>[4]), ...overrides,
});
it("opens the remote parent when a local parent has the same id", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const parent = makeCard("parent", { title: "Remote parent", machine });
    const child = makeCard("child", { machine, parent: { threadId: "parent", byItemId: "x" } });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    act(() => root.render(createElement(V1AgentsDetailsSection, { threadId: threadKey(child.id, machine), card: child, cards: { parent: makeCard("parent", { title: "Local parent" }), [threadKey(parent.id, machine)]: parent }, onOpenThread, onClose: vi.fn() })));
    const button = container.querySelector<HTMLButtonElement>('[aria-label="Open parent thread: Remote parent"]');
    expect(button).not.toBeNull();
    act(() => button?.click());
    expect(onOpenThread).toHaveBeenCalledWith(threadKey("parent", machine));
    act(() => root.unmount());
    container.remove();
  });

it("counts unread failures from the scoped child when a local id collides", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  const parent = makeCard("parent", { machine });
  const local = makeCard("child", { unread: false });
  const remote = makeCard("child", { machine, parent: { threadId: "parent", byItemId: "item" }, status: "failed", latestRunOutcome: "failed", unread: true });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(createElement(V1AgentsDetailsSection, { threadId: "parent", card: parent, cards: { parent, child: local, [threadKey("child", machine)]: remote }, onOpenThread: vi.fn() })));
    expect(container.querySelector("[data-lineage-previous-open]")?.textContent).toContain("1 failed");
  } finally { act(() => root.unmount()); }
});

// P2 "Launchers fall back to a colliding local card": a remote launcher whose card is missing shows its own snapshot
// title and opens nothing, never the local thread that shares its id.
it("never shows or opens the same-id local thread for a missing remote launcher", () => {
  const machine = { nodeId: "peer", name: "Peer" };
  for (const environmentId of [null, "studio"]) {
    const child = makeCard("child", { machine, launchedBy: { kind: "launch", threadId: "launcher", environmentId, environmentLabel: null, threadTitle: "Launcher snapshot", via: "thread_launch" } });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    try {
      act(() => root.render(createElement(V1AgentsDetailsSection, { threadId: threadKey("child", machine), card: child, cards: { launcher: makeCard("launcher", { title: "Local launcher" }), [threadKey("child", machine)]: child }, onOpenThread, onClose: vi.fn() })));
      const text = container.textContent ?? "";
      expect(text).toContain("Launcher snapshot");
      expect(text).not.toContain("Local launcher");
      for (const button of container.querySelectorAll("button")) act(() => button.click());
      expect(onOpenThread).not.toHaveBeenCalledWith("launcher");
    } finally { act(() => root.unmount()); container.remove(); }
  }
});
