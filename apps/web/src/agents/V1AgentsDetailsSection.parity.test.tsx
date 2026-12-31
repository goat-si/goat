// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { V1AgentsDetailsSection } from "./V1AgentsDetailsSection.tsx";
import { threadKey } from "../host/threadIdentity.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const fixture = thread_card__example as unknown as ThreadCard;
const AT = "2026-12-01T10:00:00.000Z";

let cleanup: (() => void) | null = null;

beforeEach(() => {
  useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function makeCard(id: string, overrides: Record<string, unknown> = {}): ThreadCard {
  return {
    ...fixture,
    id,
    title: `Thread ${id}`,
    kind: "user",
    botId: null,
    parent: null,
    status: "idle",
    needsYou: null,
    archivedAt: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0 },
    updatedAt: AT,
    ...overrides,
  } as unknown as ThreadCard;
}

describe("V1AgentsDetailsSection parity (Lineage / Previous agents)", () => {
  it.each(["thread_launch", "delegate_task"])("opens the scoped %s origin on an id collision", (via) => {
    const machine = { nodeId: "peer", name: "Peer" };
    const key = threadKey("origin", machine);
    const card = makeCard("child", { launchedBy: { threadId: "origin", environmentId: "peer", kind: "launch", via } });
    const cards = { child: card, origin: makeCard("origin", { title: "Local" }), [key]: makeCard("origin", { title: "Remote", machine }) };
    const container = document.createElement("div");
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    act(() => root.render(createElement(V1AgentsDetailsSection, { threadId: card.id, card, cards, onOpenThread })));
    cleanup = () => act(() => root.unmount());
    const button = container.querySelector<HTMLButtonElement>(via === "delegate_task" ? '[data-lineage-delegated-from] button' : '[aria-label="Launcher thread"] button');
    expect(button?.textContent).toContain("Remote");
    act(() => button?.click());
    expect(onOpenThread).toHaveBeenCalledWith(key);
  });
  it("hides the entire Lineage section when a thread has no lineage", () => {
    const solo = makeCard("solo-thread");
    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: solo.id,
          card: solo,
          cards: { [solo.id]: solo },
          onOpenThread: vi.fn(),
        }),
      );
    });
    cleanup = () => act(() => root.unmount());
    expect(container.innerHTML).toBe("");
  });

  it("includes six card-only subagent tasks with a live client before child cards hydrate and keeps launched threads separate", () => {
    const parent = makeCard("card-parent");
    const cards: Record<string, ThreadCard> = { [parent.id]: parent };
    for (let i = 0; i < 6; i++) {
      cards[`child-${i}`] = makeCard(`child-${i}`, {
        title: `Task ${i}`,
        parent: { threadId: parent.id, byItemId: `item-${i}` },
        status: i < 2 ? "running" : "idle",
        activeRunId: i < 2 ? `run-${i}` : null,
        latestRunOutcome: i === 2 ? "failed" : "completed",
      });
    }
    cards.launched = makeCard("launched", {
      title: "Separate launch",
      launchedBy: { threadId: parent.id, kind: "launch" },
    });
    const fake = new FakeHost({ epoch: "empty", threads: {}, bots: [], projects: [] }, { runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    const root = createRoot(container);
    const onClose = vi.fn();
    act(() =>
      root.render(
        createElement(
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
          { value: { client, now: () => new Date(), desktop: false, build: null } },
          createElement(V1AgentsDetailsSection, {
            threadId: parent.id,
            card: parent,
            cards,
            onOpenThread: vi.fn(),
            onClose,
          }),
        ),
      ),
    );
    cleanup = () => {
      act(() => root.unmount());
      client.close();
    };
    expect(container.querySelector("#thread-details-lineage-heading")?.textContent).toBe("Lineage · 2 running");
    expect(container.querySelectorAll("[data-lineage-active-agent]")).toHaveLength(2);
    expect(container.querySelector("[data-lineage-previous-toggle]")?.textContent).toBe("4");
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-lineage-previous-toggle]")?.click();
    });
    const previous = container.querySelector("[data-lineage-previous-agents]");
    expect(previous?.querySelectorAll("li")).toHaveLength(4);
    expect(previous?.textContent).toContain("Failed");
    expect(previous?.textContent).toContain("Done");
    expect(previous?.textContent).not.toContain("Separate launch");
    const launchedGroup = container.querySelector("[data-lineage-launched-group]");
    const launchedToggle = launchedGroup?.querySelector<HTMLButtonElement>("[data-lineage-launched-toggle]");
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(launchedToggle?.textContent).toContain("Launched");
    expect(launchedToggle?.textContent).toContain("1");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(0);
    act(() => {
      launchedToggle?.click();
    });
    expect(launchedGroup?.textContent).toContain("Separate launch");
    act(() => {
      container.querySelector<HTMLButtonElement>('[aria-label="Open previous agent: Task 2"]')?.click();
    });
    const state = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(parent.id));
    const surface = state.surfaces.find((entry) => entry.kind === "agents");
    expect(surface && surface.kind === "agents" ? surface.selectedAgentKey : null).toBe("thread:child-2");
    expect(surface).toMatchObject({ history: true });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("disables unavailable launcher and parent links", () => {
    const card = makeCard("missing-links", {
      parent: { threadId: "missing-parent", byItemId: "item" },
      launchedBy: { threadId: "missing-launcher", title: "Launcher", kind: "promotion" },
    });
    const container = document.createElement("div");
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();
    act(() =>
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: card.id,
          card,
          cards: { [card.id]: card },
          onOpenThread,
          onClose,
        }),
      ),
    );
    cleanup = () => act(() => root.unmount());
    const launcher = container.querySelector<HTMLButtonElement>('[aria-label="Promoted from: Launcher (unavailable)"]');
    const parent = container.querySelector<HTMLButtonElement>('[aria-label="Open parent thread: Parent thread (unavailable)"]');
    expect(launcher?.disabled).toBe(true);
    expect(parent?.disabled).toBe(true);
    expect(launcher?.title).toContain("unavailable");
    act(() => {
      launcher?.click();
      parent?.click();
    });
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});
