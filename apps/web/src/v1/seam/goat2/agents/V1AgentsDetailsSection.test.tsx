// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { blankCard, FakeHost, item, line } from "../../../../host/fakeHost.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { V1AgentsDetailsSection } from "./V1AgentsDetailsSection.tsx";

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
  } as ThreadCard;
}

describe("V1AgentsDetailsSection (Lineage)", () => {
  it("renders Lineage · N running, active running agents, Previous agents with failed count, and closes popover on click", async () => {
    const parentCard = blankCard("t-main", "user", "Main thread", AT, { model: "gpt-5", cwd: "/repo" });
    const nativeRunning = item("t-main", "run-1", "sa-live", AT, {
      type: "subagent",
      origin: "provider_native",
      driver: "codex",
      subagentId: "sub-live",
      providerInstanceId: "codex",
      childThreadId: null,
      title: "Galileo",
      prompt: "Inspect tests",
      progress: "Reading files",
      result: null,
      status: "running",
    } as never);
    const nativeDone = item("t-main", "run-1", "sa-done", AT, {
      type: "subagent",
      origin: "provider_native",
      driver: "codex",
      subagentId: "sub-done",
      providerInstanceId: "codex",
      childThreadId: null,
      title: "Kepler",
      prompt: "Audit CSS",
      result: "All clean",
      status: "completed",
    } as never);
    const nativeFailed = item("t-main", "run-1", "sa-fail", AT, {
      type: "subagent",
      origin: "provider_native",
      driver: "codex",
      subagentId: "sub-fail",
      providerInstanceId: "codex",
      childThreadId: null,
      title: "Tycho",
      prompt: "Run bench",
      result: "Timed out",
      status: "failed",
    } as never);
    const lines = [
      line(1, AT, {
        type: "thread.created",
        kind: parentCard.kind,
        title: parentCard.title,
        projectId: null,
        botId: null,
        parent: null,
        engine: parentCard.engine,
        followUpMode: parentCard.followUpMode,
      }),
      line(2, AT, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null }),
      line(3, AT, { type: "item.completed", runId: "run-1", engineLocator: null, item: { ...nativeRunning, status: "running" } as never }),
      line(4, AT, { type: "item.completed", runId: "run-1", engineLocator: null, item: { ...nativeDone, status: "completed" } as never }),
      line(5, AT, { type: "item.completed", runId: "run-1", engineLocator: null, item: { ...nativeFailed, status: "failed" } as never }),
    ];
    const world = {
      epoch: "epoch-test-1",
      threads: {
        "t-main": {
          card: { ...parentCard, epoch: "epoch-test-1", status: "running" as const, activeRunId: "run-1", appliedSeq: lines.length },
          lines,
        },
      },
      bots: [],
      projects: [],
    };
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const unwatch = client.watchThread("t-main");

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } },
          createElement(V1AgentsDetailsSection, {
            threadId: "t-main",
            card: world.threads["t-main"].card,
            cards: { "t-main": world.threads["t-main"].card },
            onOpenThread,
            onClose,
          }),
        ),
      );
    });
    cleanup = () => {
      unwatch();
      act(() => root.unmount());
      client.close();
      container.remove();
    };

    await vi.waitFor(() => {
      expect(container.querySelector("#thread-details-lineage-heading")?.textContent).toBe("Lineage · 1 running");
    });

    // Active running agent appears directly in Lineage.
    const runningBtn = container.querySelector<HTMLButtonElement>('[aria-label="Open running agent: Galileo"]');
    expect(runningBtn).not.toBeNull();

    // Previous agents shows non-running count (2) and red failed count (1 failed).
    const prevBtn = [...container.querySelectorAll("button")].find((btn) =>
      btn.textContent?.includes("Previous agents"),
    );
    expect(prevBtn).toBeDefined();
    expect(prevBtn?.textContent).toContain("1 failed");
    expect(prevBtn?.textContent).toContain("2");

    // Clicking the active running agent focuses that exact agent in the right panel and closes the popover.
    act(() => {
      runningBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    const panelState = selectThreadRightPanelState(
      useRightPanelStore.getState().byThreadKey,
      rightPanelThreadRef("t-main"),
    );
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("agents");
    const agentsSurface = panelState.surfaces.find((surface) => surface.kind === "agents");
    expect(agentsSurface && agentsSurface.kind === "agents" ? agentsSurface.selectedAgentKey : null).toBe(
      "native:t-main:codex:sub-live",
    );

    // Clicking Previous agents opens the Agents list (no selected key) and closes popover again.
    act(() => {
      prevBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(2);
    const updatedPanel = selectThreadRightPanelState(
      useRightPanelStore.getState().byThreadKey,
      rightPanelThreadRef("t-main"),
    );
    const updatedAgentsSurface = updatedPanel.surfaces.find((surface) => surface.kind === "agents");
    expect(
      updatedAgentsSurface && updatedAgentsSurface.kind === "agents"
        ? updatedAgentsSurface.selectedAgentKey
        : "unexpected",
    ).toBeUndefined();
  });

  it("renders defensive launchedBy, parent link, and collapsible Launched dropdown with pagination and click-to-navigate", () => {
    const launcherCard = makeCard("t-launcher", { title: "Release coordinator" });
    const parentCard = makeCard("t-parent", { title: "Epic parent" });
    const currentCard = makeCard("t-current", {
      title: "Feature lane",
      parent: { threadId: "t-parent", byItemId: "item-p" },
      launchedBy: { threadId: "t-launcher", kind: "launch", title: "Release coordinator" },
    });

    const cards: Record<string, ThreadCard> = {
      "t-launcher": launcherCard,
      "t-parent": parentCard,
      "t-current": currentCard,
    };
    // 8 launched threads (top-level cards whose launchedBy names t-current) to exercise pagination (initial 6 + Show 2 more).
    for (let i = 0; i < 8; i++) {
      const id = `t-launched-${i}`;
      const ts = new Date(Date.parse(AT) + i * 1000).toISOString();
      cards[id] = makeCard(
        id,
        i < 4
          ? {
              title: `Launched lane ${i}`,
              launchedBy: { threadId: "t-current", kind: "launch" },
              status: i === 0 ? "running" : "idle",
              activeRunId: i === 0 ? "run-live" : undefined,
              latestRunOutcome: i === 1 ? "failed" : "completed",
              updatedAt: ts,
            }
          : {
              title: `Worker lane ${i}`,
              launchedBy: { threadId: "t-current", kind: "launch", via: "thread_launch" },
              latestRunOutcome: "completed",
              updatedAt: ts,
            },
      );
    }
    // A worker child with card.parent is a task.create subagent (GOAT 1 1:1): it never joins the Launched group.
    cards["t-subagent"] = makeCard("t-subagent", {
      title: "Subagent worker",
      kind: "worker",
      botId: null,
      parent: { threadId: "t-current", byItemId: "w-sub" },
      latestRunOutcome: "completed",
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    act(() => {
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: "t-current",
          card: currentCard,
          cards,
          onOpenThread,
          onClose,
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    // Defensive launchedBy row and parent row both render and close popover on click.
    const launcherBtn = container.querySelector<HTMLButtonElement>('[aria-label="Launched by: Release coordinator"]');
    expect(launcherBtn).not.toBeNull();
    act(() => {
      launcherBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-launcher");
    expect(onClose).toHaveBeenCalledTimes(1);

    const parentBtn = container.querySelector<HTMLButtonElement>('[aria-label="Open parent thread: Epic parent"]');
    expect(parentBtn).not.toBeNull();
    act(() => {
      parentBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-parent");
    expect(onClose).toHaveBeenCalledTimes(2);

    // Launched ▾ group shows initial 6 items + "Show 2 more".
    const launchedGroup = container.querySelector('[data-lineage-launched-group=""]');
    expect(launchedGroup).not.toBeNull();
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(6);
    const showMoreBtn = [...(launchedGroup?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("Show 2 more"),
    );
    expect(showMoreBtn).toBeDefined();
    act(() => {
      showMoreBtn?.click();
    });
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(8);
    expect(launchedGroup?.querySelector('[aria-label="Open launched thread: Subagent worker"]')).toBeNull();

    // Status labels match Running / Failed / Done.
    const runningLaunched = launchedGroup?.querySelector<HTMLButtonElement>(
      '[aria-label="Open launched thread: Launched lane 0"]',
    );
    expect(runningLaunched?.textContent).toContain("Running");
    const failedLaunched = launchedGroup?.querySelector<HTMLButtonElement>(
      '[aria-label="Open launched thread: Launched lane 1"]',
    );
    expect(failedLaunched?.textContent).toContain("Failed");
    const doneLaunched = launchedGroup?.querySelector<HTMLButtonElement>(
      '[aria-label="Open launched thread: Worker lane 7"]',
    );
    expect(doneLaunched?.textContent).toContain("Done");

    // Clicking a launched thread navigates and closes the popover.
    act(() => {
      doneLaunched?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-launched-7");
    expect(onClose).toHaveBeenCalledTimes(3);

    // Toggling the Launched ▾ collapsible header collapses the list and shows the count.
    const collapseHeader = launchedGroup?.querySelector<HTMLButtonElement>("button[aria-expanded]");
    expect(collapseHeader?.getAttribute("aria-expanded")).toBe("true");
    act(() => {
      collapseHeader?.click();
    });
    expect(collapseHeader?.getAttribute("aria-expanded")).toBe("false");
    expect(collapseHeader?.textContent).toContain("Launched (8)");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(0);
  });
});
