// @vitest-environment jsdom
// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md W2): the inbox lists a row for every waiting
// thread it has not loaded, local past the watch limit or on another machine, and each row opens its thread.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { blankCard } from "../../../../host/fakeHost.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type { ThreadCard } from "../../../../host/wire.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { setGoat2InboxSource } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const waitingCard = (id: string, at: string, machine?: { nodeId: string; name: string }): ThreadCard => ({
  ...blankCard(id, "thread", "Thread " + id, at, { botId: null, parent: null, model: "m", cwd: "/tmp" }),
  status: "needs_you",
  openAsks: 1,
  needsYou: { kind: "approval", summary: "Approve " + id } as ThreadCard["needsYou"],
  ...(machine ? { machine } : {}),
});

afterEach(() => {
  setGoat2InboxSource(null);
  document.body.innerHTML = "";
});

describe("InboxScreen at fleet scale", () => {
  it("lists one row per unloaded waiting thread of 100 machines, names the machine and opens the thread", () => {
    const cards: Record<string, ThreadCard> = {};
    const unwatched: string[] = [];
    for (let m = 0; m < 100; m++) {
      const machine = { nodeId: "node-" + String(m).padStart(3, "0"), name: "Worker " + m };
      const card = waitingCard("remote-" + m, "2026-12-05T00:" + String(m % 60).padStart(2, "0") + ":00Z", machine);
      const key = threadKey(card.id, machine);
      cards[key] = card;
      unwatched.push(key);
    }
    const local = waitingCard("local-overflow", "2026-12-05T01:00:00Z");
    local.openAsks = 3;
    cards[local.id] = local;
    unwatched.push(local.id);
    setGoat2InboxSource({ connected: true, waiting: [], unwatched, cards, threads: {} });

    const opened = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(createElement(InboxScreen, { onOpenThread: opened }));
    });
    const rows = container.querySelectorAll("[data-inbox-card]");
    expect(rows).toHaveLength(101);
    expect(container.querySelector("[data-inbox-empty]")).toBeNull();
    // Counted per request (the local overflow thread waits on 3), as the rail counts them.
    expect(container.textContent).toContain("103 items");
    expect(container.querySelector('[data-inbox-card="local-overflow"]')?.textContent).toContain("3 requests");
    const remote = container.querySelector('[data-inbox-card="' + CSS.escape(threadKey("remote-7", { nodeId: "node-007" })) + '"]') as HTMLButtonElement;
    expect(remote.textContent).toContain("Thread remote-7");
    expect(remote.textContent).toContain("On Worker 7");
    expect(remote.textContent).toContain("Approve remote-7");
    act(() => remote.click());
    expect(opened).toHaveBeenCalledWith(threadKey("remote-7", { nodeId: "node-007" }));
    act(() => root.unmount());
  });
});
