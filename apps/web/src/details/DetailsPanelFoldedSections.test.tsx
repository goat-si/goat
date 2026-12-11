// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1AgentsDetailsSection } from "../agents/V1AgentsDetailsSection.tsx";
import {
  V1StartedThreadCanvas,
  V1StartedThreadDetailsProvider,
  V1ThreadDetailsPopover,
} from "./V1ThreadDetailsPopover.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("Details panel compact layout (Launched fold + empty CUA apps hiding)", () => {
  it("renders one folded Launched row and no computer-use apps section when a thread has 14 launched children (1 running) and zero allowed apps", async () => {
    if (typeof window.matchMedia !== "function") {
      Object.defineProperty(window, "matchMedia", {
        writable: true,
        value: () => ({
          matches: false,
          media: "",
          onchange: null,
          addListener: () => {},
          removeListener: () => {},
          addEventListener: () => {},
          removeEventListener: () => {},
          dispatchEvent: () => false,
        }),
      });
    }
    const world = demoWorld();
    const threadId = Object.keys(world.threads)[0]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    fake.enableComputerUseAppsScene({ [threadId]: [] });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await new Promise((resolve) => setTimeout(resolve, 10));

    const fixture = thread_card__example as unknown as ThreadCard;
    const baseAt = Date.parse("2026-12-03T10:00:00.000Z");
    const rootCard: ThreadCard = { ...fixture, id: threadId, title: "Coordinator", projectId: null };
    const cards: Record<string, ThreadCard> = { [threadId]: rootCard };
    for (let i = 0; i < 14; i++) {
      const id = `launched-${i}`;
      const isRunning = i === 0;
      // Make the running child the OLDEST updatedAt to prove it is still pinned above the 6-item fold when expanded.
      const updatedAt = new Date(baseAt + i * 1_000).toISOString();
      cards[id] = {
        ...fixture,
        id,
        title: isRunning ? "Active lane 0" : `Done lane ${i}`,
        parent: null,
        launchedBy: { threadId, kind: "launch", via: "thread_launch" },
        status: isRunning ? "running" : "idle",
        activeRunId: isRunning ? "run-live-0" : undefined,
        latestRunOutcome: isRunning ? null : "completed",
        updatedAt,
      } as ThreadCard;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
          createElement(
            V1StartedThreadDetailsProvider,
            null,
            createElement(V1ThreadDetailsPopover, { threadId, card: rootCard, cards }),
            createElement(
              V1StartedThreadCanvas,
              {
                threadId,
                card: rootCard,
                cards,
                agents: createElement(V1AgentsDetailsSection, {
                  threadId,
                  card: rootCard,
                  cards,
                  onOpenThread: vi.fn(),
                }),
              } as unknown as Parameters<typeof V1StartedThreadCanvas>[0],
              createElement("div", null, "Started thread body"),
            ),
          ),
        ),
      );
    });

    const toggle = container.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
    await act(async () => {
      toggle.click();
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const popover = document.querySelector<HTMLElement>('[data-thread-details-panel="popover"]');
    expect(popover).not.toBeNull();
    // Confirmed empty computer-use apps section must be hidden.
    expect(popover!.querySelector("[data-computer-use-apps-section]")).toBeNull();
    expect(popover!.textContent).not.toContain("Apps GOAT may control");

    // Launched group starts folded as ONE row with running dot, summary counts, and total 14.
    const launchedGroup = popover!.querySelector<HTMLElement>("[data-lineage-launched-group]");
    expect(launchedGroup).not.toBeNull();
    expect(launchedGroup!.querySelectorAll("li")).toHaveLength(0);
    const launchedToggle = launchedGroup!.querySelector<HTMLButtonElement>("[data-lineage-launched-toggle]");
    expect(launchedToggle).not.toBeNull();
    expect(launchedToggle!.getAttribute("aria-expanded")).toBe("false");
    expect(launchedToggle!.textContent).toContain("Launched");
    expect(launchedToggle!.textContent).toContain("1 running");
    expect(launchedToggle!.textContent).toContain("13 done");
    expect(launchedToggle!.textContent).toContain("14");
    expect(launchedToggle!.querySelector('[data-lineage-status-dot="running"]')).not.toBeNull();

    // Expanding shows initial 6 rows with the running row pinned first, plus "Show 8 more".
    act(() => {
      launchedToggle!.click();
    });
    expect(launchedToggle!.getAttribute("aria-expanded")).toBe("true");
    const items = launchedGroup!.querySelectorAll("li");
    expect(items).toHaveLength(6);
    expect(items[0]?.textContent).toContain("Active lane 0");
    expect(items[0]?.textContent).toContain("Running");
    expect(launchedGroup!.textContent).toContain("Show 8 more");
  });

  it("classifies a launched child with both activeRunId and needs_you as waiting, surfaces it in the folded accessible label, and pins it above 6 newer running rows", () => {
    const fixture = thread_card__example as unknown as ThreadCard;
    const baseAt = Date.parse("2026-12-03T10:00:00.000Z");
    const rootCard: ThreadCard = { ...fixture, id: "t-coord", title: "Coordinator", projectId: null };
    const cards: Record<string, ThreadCard> = { [rootCard.id]: rootCard };

    // Older launched child with BOTH activeRunId and status:"needs_you" + needsYou (matches host fold.rs).
    cards["launched-wait"] = {
      ...fixture,
      id: "launched-wait",
      title: "Approval needed lane",
      parent: null,
      launchedBy: { threadId: rootCard.id, kind: "launch", via: "thread_launch" },
      status: "needs_you",
      activeRunId: "run-wait-1",
      needsYou: { kind: "approval", summary: "Approve command?" },
      latestRunOutcome: null,
      updatedAt: new Date(baseAt).toISOString(),
    } as ThreadCard;

    // 6 newer running launched children so any misclassified waiting row would be pushed past the 6-item fold.
    for (let i = 1; i <= 6; i++) {
      cards[`launched-run-${i}`] = {
        ...fixture,
        id: `launched-run-${i}`,
        title: `Running lane ${i}`,
        parent: null,
        launchedBy: { threadId: rootCard.id, kind: "launch", via: "thread_launch" },
        status: "running",
        activeRunId: `run-${i}`,
        needsYou: null,
        latestRunOutcome: null,
        updatedAt: new Date(baseAt + i * 1_000).toISOString(),
      } as ThreadCard;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: rootCard.id,
          card: rootCard,
          cards,
          onOpenThread: vi.fn(),
        }),
      );
    });

    const launchedToggle = container.querySelector<HTMLButtonElement>("[data-lineage-launched-toggle]")!;
    expect(launchedToggle).not.toBeNull();
    expect(launchedToggle.textContent).toContain("1 need you");
    expect(launchedToggle.textContent).toContain("6 running");
    expect(launchedToggle.querySelector('[data-lineage-status-dot="waiting"]')).not.toBeNull();
    const ariaLabel = launchedToggle.getAttribute("aria-label") ?? "";
    expect(ariaLabel).toContain("1 need you");
    expect(ariaLabel).toContain("6 running");
    expect(ariaLabel).toContain("7");

    act(() => {
      launchedToggle.click();
    });
    const items = container.querySelectorAll("[data-lineage-launched-list] li");
    expect(items).toHaveLength(6);
    expect(items[0]?.textContent).toContain("Approval needed lane");
    expect(items[0]?.textContent).toContain("Waiting");
  });
});
