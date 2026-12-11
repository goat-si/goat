// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { knowLocalNode } from "../test/localFleet.ts";
import { blankCard, FakeHost, item, line } from "../host/fakeHost.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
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
  } as unknown as ThreadCard;
}

describe("V1AgentsDetailsSection (Lineage)", () => {
  it("renders Lineage · N running, active running agents, Previous agents with failed count, and closes popover on click", async () => {
    const parentCard = blankCard("t-main", "user", "Main thread", AT, { model: "gpt-5", cwd: "/repo" } as unknown as Parameters<typeof blankCard>[4]);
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
          // Unread: a native subagent's failure follows its parent thread's read state (failed-marks.md).
          card: { ...parentCard, epoch: "epoch-test-1", status: "running" as const, activeRunId: "run-1", appliedSeq: lines.length, unread: true },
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
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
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

    // Previous agents renders as a split-action row:
    // - Left button opens the right panel and shows failed count.
    // - Right toggle shows exact previousCount (2) and expands inline without closing popover.
    const prevOpenBtn = container.querySelector<HTMLButtonElement>(
      '[aria-label="Open Previous agents in right panel"]',
    );
    const prevToggleBtn = container.querySelector<HTMLButtonElement>(
      '[data-lineage-previous-toggle=""]',
    );
    expect(prevOpenBtn).not.toBeNull();
    expect(prevOpenBtn?.textContent).toContain("Previous agents");
    expect(prevOpenBtn?.textContent).toContain("1 failed");
    expect(prevToggleBtn).not.toBeNull();
    expect(prevToggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(prevToggleBtn?.getAttribute("aria-label")).toBe("Expand previous agents list");
    expect(prevToggleBtn?.textContent).toBe("2");
    expect(container.querySelector('[data-lineage-previous-agents=""]')).toBeNull();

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

    // Clicking the right count + chevron button expands the inline previous agents list WITHOUT closing the popover.
    act(() => {
      prevToggleBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(prevToggleBtn?.getAttribute("aria-expanded")).toBe("true");
    expect(prevToggleBtn?.getAttribute("aria-label")).toBe("Collapse previous agents list");
    const expandedList = container.querySelector('[data-lineage-previous-agents=""]');
    expect(expandedList).not.toBeNull();
    const prevRows = expandedList?.querySelectorAll("li") ?? [];
    expect(prevRows).toHaveLength(2);
    // Failed agents sink below done ones (owner 2026-12-04, failed-marks.md).
    expect(prevRows[0]?.textContent).toContain("Kepler");
    expect(prevRows[0]?.textContent).toContain("Done");
    expect(prevRows[1]?.textContent).toContain("Tycho");
    expect(prevRows[1]?.textContent).toContain("Failed");

    // Clicking an expanded previous agent focuses THAT exact agent in the right panel and closes the popover.
    const keplerBtn = expandedList?.querySelector<HTMLButtonElement>(
      '[aria-label="Open previous agent: Kepler"]',
    );
    expect(keplerBtn).not.toBeNull();
    act(() => {
      keplerBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(2);
    const focusedPrevPanel = selectThreadRightPanelState(
      useRightPanelStore.getState().byThreadKey,
      rightPanelThreadRef("t-main"),
    );
    const focusedPrevSurface = focusedPrevPanel.surfaces.find((surface) => surface.kind === "agents");
    expect(
      focusedPrevSurface && focusedPrevSurface.kind === "agents"
        ? focusedPrevSurface.selectedAgentKey
        : null,
    ).toBe("native:t-main:codex:sub-done");

    // Clicking the right toggle again collapses the inline list WITHOUT closing the popover.
    act(() => {
      prevToggleBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(prevToggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-lineage-previous-agents=""]')).toBeNull();

    // Clicking the left Previous agents button opens the Agents list (no selected key) and closes the popover.
    act(() => {
      prevOpenBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(3);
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

  it("keeps previousCount, failed/needs-you badges, and paginated inline list 100% consistent across native + delegated children", async () => {
    const parentCard = blankCard("t-mix", "user", "Mixed lineage thread", AT, {
      model: "gpt-5",
      cwd: "/repo",
    } as unknown as Parameters<typeof blankCard>[4]);
    const threads: Record<string, { card: ThreadCard; lines: ReturnType<typeof line>[] }> = {};
    const parentLines = [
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
    ];

    // 1 running native subagent (should stay in Running agents, not Previous agents).
    parentLines.push(
      line(3, AT, {
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          ...item("t-mix", "run-1", "sa-active", AT, {
            type: "subagent",
            origin: "provider_native",
            driver: "codex",
            subagentId: "sub-active",
            providerInstanceId: "codex",
            childThreadId: null,
            title: "Active scout",
            prompt: "Scan",
            result: null,
            status: "running",
          } as never),
          status: "running",
        } as never,
      }),
    );

    // 5 finished native subagents (3 done, 1 failed, 1 interrupted).
    const nativeSpecs = [
      { id: "n1", title: "Native done 1", status: "completed" },
      { id: "n2", title: "Native done 2", status: "completed" },
      { id: "n3", title: "Native done 3", status: "completed" },
      { id: "n4", title: "Native fail 4", status: "failed" },
      { id: "n5", title: "Native stop 5", status: "cancelled" },
    ];
    for (const [idx, spec] of nativeSpecs.entries()) {
      parentLines.push(
        line(4 + idx, AT, {
          type: "item.completed",
          runId: "run-1",
          engineLocator: null,
          item: {
            ...item("t-mix", "run-1", `sa-${spec.id}`, AT, {
              type: "subagent",
              origin: "provider_native",
              driver: "codex",
              subagentId: spec.id,
              providerInstanceId: "codex",
              childThreadId: null,
              title: spec.title,
              prompt: spec.title,
              result: "Done",
              status: spec.status,
            } as never),
            status: spec.status,
          } as never,
        }),
      );
    }

    // 5 finished delegated app-owned children (botId set so they are subagents, not Launched threads):
    // 3 completed, 1 failed, 1 idle waiting for user input (needs_you).
    const childSpecs = [
      { id: "c1", title: "Child done 1", status: "idle" as const, latestRunOutcome: "completed" as const },
      { id: "c2", title: "Child done 2", status: "idle" as const, latestRunOutcome: "completed" as const },
      { id: "c3", title: "Child done 3", status: "idle" as const, latestRunOutcome: "completed" as const },
      { id: "c4", title: "Child fail 4", status: "failed" as const, latestRunOutcome: "failed" as const },
      {
        id: "c5",
        title: "Child needs input 5",
        status: "needs_you" as const,
        latestRunOutcome: null,
        needsYou: { kind: "approval" as const, summary: "Approve?" },
      },
    ];
    for (const spec of childSpecs) {
      const child = blankCard(spec.id, "worker", spec.title, AT, {
        botId: "reviewer",
        parent: { threadId: "t-mix", byItemId: `item-${spec.id}` },
        model: "gpt-5",
        cwd: "/repo",
      });
      threads[spec.id] = {
        card: {
          ...child,
          epoch: "epoch-mix",
          status: spec.status,
          activeRunId: null,
          latestRunOutcome: spec.latestRunOutcome,
          needsYou: spec.needsYou ?? null,
          unread: spec.status === "failed",
        } as unknown as ThreadCard,
        lines: [],
      };
    }

    // 1 launched thread (top-level card whose launchedBy names t-mix -> belongs in Launched, NOT Previous agents).
    const launchedWorker = blankCard("t-launched-only", "worker", "Separate launched lane", AT, {
      botId: null,
      parent: null,
      model: "gpt-5",
      cwd: "/repo",
    } as unknown as Parameters<typeof blankCard>[4]);
    threads["t-launched-only"] = {
      card: {
        ...launchedWorker,
        launchedBy: { threadId: "t-mix", kind: "launch", via: "thread_launch" },
        epoch: "epoch-mix",
        status: "idle",
        activeRunId: null,
        latestRunOutcome: "completed",
      } as unknown as ThreadCard,
      lines: [],
    };

    // Deliberately make card.children.total stale (higher than actual loaded non-launched children) to verify
    // previousCount always matches the exact expanded list count (10 = 5 native + 5 delegated children).
    threads["t-mix"] = {
      card: {
        ...parentCard,
        epoch: "epoch-mix",
        status: "running",
        activeRunId: "run-1",
        appliedSeq: parentLines.length,
        children: { total: 99, running: 0 },
        unread: true,
      } as unknown as ThreadCard,
      lines: parentLines,
    };

    const fake = new FakeHost(
      { epoch: "epoch-mix", threads, bots: [], projects: [] },
      { runStepMs: 60_000 },
    );
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const unwatch = client.watchThread("t-mix");

    const cards: Record<string, ThreadCard> = {};
    for (const [id, entry] of Object.entries(threads)) cards[id] = entry.card;

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    act(() => {
      root.render(
        createElement(
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
          { value: { client, now: () => new Date(), desktop: false, build: null } },
          createElement(V1AgentsDetailsSection, {
            threadId: "t-mix",
            card: threads["t-mix"]!.card,
            cards,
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
      expect(container.querySelector('[data-lineage-previous-toggle=""]')?.textContent).toBe("10");
    });

    // Left button shows exact failed (2: Native fail 4 + Child fail 4) and need you (1: Child needs input 5) counts.
    const openBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-open=""]');
    expect(openBtn?.textContent).toContain("2 failed");
    expect(openBtn?.textContent).toContain("1 need you");

    // Expand inline: initial 6 rows + "Show 4 more" (without closing popover).
    const toggleBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    act(() => {
      toggleBtn?.click();
    });
    expect(onClose).not.toHaveBeenCalled();
    const listBox = container.querySelector('[data-lineage-previous-agents=""]');
    expect(listBox?.querySelectorAll("li")).toHaveLength(6);

    const showMoreBtn = [...(listBox?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("Show 4 more"),
    );
    expect(showMoreBtn).toBeDefined();
    act(() => {
      showMoreBtn?.click();
    });
    expect(onClose).not.toHaveBeenCalled();
    expect(listBox?.querySelectorAll("li")).toHaveLength(10);
    // Launched worker must not appear in Previous agents list.
    expect(listBox?.textContent).not.toContain("Separate launched lane");

    // Clicking a finished delegated child row opens thread:<id> in the right panel and closes the popover.
    const childBtn = listBox?.querySelector<HTMLButtonElement>(
      '[aria-label="Open previous agent: Child done 1"]',
    );
    expect(childBtn).not.toBeNull();
    act(() => {
      childBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    const panelState = selectThreadRightPanelState(
      useRightPanelStore.getState().byThreadKey,
      rightPanelThreadRef("t-mix"),
    );
    const agentsSurface = panelState.surfaces.find((surface) => surface.kind === "agents");
    expect(agentsSurface && agentsSurface.kind === "agents" ? agentsSurface.selectedAgentKey : null).toBe(
      "thread:c1",
    );
  });

  it("hides empty lineage and supports fallback children without HostProvider", () => {
    const parentCard = makeCard("t-fallback", { title: "Fallback parent" });
    const finishedChild = makeCard("t-child-done", {
      title: "Fallback child",
      kind: "worker",
      botId: "reviewer",
      parent: { threadId: "t-fallback", byItemId: "item-1" },
      latestRunOutcome: "completed",
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    // First render with 0 previous agents.
    act(() => {
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: "t-fallback",
          card: parentCard,
          cards: { "t-fallback": parentCard },
          onOpenThread,
          onClose,
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    expect(container.querySelector('[data-thread-relationships-panel]')).toBeNull();
    expect(container.textContent).not.toContain("Previous agents");

    // Re-render with a finished delegated child card (still without HostProvider): count and list stay in sync.
    act(() => {
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: "t-fallback",
          card: parentCard,
          cards: { "t-fallback": parentCard, "t-child-done": finishedChild },
          onOpenThread,
          onClose,
        }),
      );
    });
    const toggleBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    expect(toggleBtn?.textContent).toBe("1");
    act(() => { toggleBtn?.click(); });
    expect(container.querySelectorAll('[data-lineage-previous-agents=""] li')).toHaveLength(1);
    const childBtn = container.querySelector<HTMLButtonElement>(
      '[aria-label="Open previous agent: Fallback child"]',
    );
    expect(childBtn).not.toBeNull();
    act(() => {
      childBtn?.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    const panelState = selectThreadRightPanelState(
      useRightPanelStore.getState().byThreadKey,
      rightPanelThreadRef("t-fallback"),
    );
    const agentsSurface = panelState.surfaces.find((surface) => surface.kind === "agents");
    expect(agentsSurface && agentsSurface.kind === "agents" ? agentsSurface.selectedAgentKey : null).toBe(
      "thread:t-child-done",
    );
  });

  it("renders defensive launchedBy, parent link, and collapsible Launched dropdown with pagination and click-to-navigate", () => {
    const launcherCard = makeCard("t-launcher", { title: "Release coordinator", machine: { nodeId: "node", name: "Mac Studio" } });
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
              unread: i === 1,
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
    expect(launcherBtn?.textContent).toContain("Mac Studio");
    act(() => {
      launcherBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith(':remote:["node","t-launcher"]');
    expect(onClose).toHaveBeenCalledTimes(1);

    const parentBtn = container.querySelector<HTMLButtonElement>('[aria-label="Open parent thread: Epic parent"]');
    expect(parentBtn).not.toBeNull();
    act(() => {
      parentBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-parent");
    expect(onClose).toHaveBeenCalledTimes(2);

    // Launched group starts folded as one row with running + failed summary and total count 8.
    const launchedGroup = container.querySelector('[data-lineage-launched-group=""]');
    expect(launchedGroup).not.toBeNull();
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(0);
    const launchedToggle = launchedGroup?.querySelector<HTMLButtonElement>('[data-lineage-launched-toggle=""]');
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(launchedToggle?.textContent).toContain("Launched");
    expect(launchedToggle?.textContent).toContain("1 running");
    expect(launchedToggle?.textContent).toContain("1 failed");
    expect(launchedToggle?.textContent).toContain("8");
    expect(launchedToggle?.querySelector('[data-lineage-status-dot="running"]')).not.toBeNull();

    // Expanding shows initial 6 items (with running + failed pinned above the fold) + "Show 2 more".
    act(() => {
      launchedToggle?.click();
    });
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(6);
    expect(launchedGroup?.querySelectorAll("li")[0]?.textContent).toContain("Launched lane 0");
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

    // Toggling the Launched row again collapses the list back to one row.
    act(() => {
      launchedToggle?.click();
    });
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(0);
  });

  it("includes remote launched threads in Launched ▾ and never puts a parent subagent into Launched even if launchedBy is set", () => {
    const currentCard = makeCard("t-root", { title: "Local orchestrator" });
    const remoteLaunched = makeCard("t-remote-launched", {
      title: "Studio launched lane",
      parent: null,
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      launchedBy: { threadId: "t-root", environmentId: "node-a", kind: "launch", via: "thread_launch" },
      status: "running",
      activeRunId: "run-remote",
    });
    const subagentWithLauncher = makeCard("t-sub-both", {
      title: "Subagent with launchedBy",
      kind: "worker",
      parent: { threadId: "t-root", byItemId: "item-sub" },
      launchedBy: { threadId: "t-root", kind: "launch", via: "thread_launch" },
      latestRunOutcome: "completed",
    });
    // "node-a" is this machine: the remote launched thread names it as its launcher's machine.
    const localHost = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    knowLocalNode(localHost, "node-a");

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    act(() => {
      root.render(
        createElement(
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
          { value: { client: localHost, now: () => new Date(), desktop: false, build: null } },
          createElement(V1AgentsDetailsSection, {
            threadId: "t-root",
            card: currentCard,
            cards: {
              "t-root": currentCard,
              "t-remote-launched": remoteLaunched,
              "t-sub-both": subagentWithLauncher,
            },
            onOpenThread,
            onClose,
          }),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const launchedGroup = container.querySelector('[data-lineage-launched-group=""]');
    expect(launchedGroup).not.toBeNull();
    const launchedToggle = launchedGroup?.querySelector<HTMLButtonElement>('[data-lineage-launched-toggle=""]');
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(launchedToggle?.textContent).toContain("1 running");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(0);
    act(() => {
      launchedToggle?.click();
    });
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(1);
    expect(launchedGroup?.querySelector('[aria-label="Open launched thread: Studio launched lane"]')).not.toBeNull();
    expect(launchedGroup?.querySelector('[aria-label="Open launched thread: Subagent with launchedBy"]')).toBeNull();

    // The subagent stays in Previous agents (count = 1).
    const toggleBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    expect(toggleBtn?.textContent).toBe("1");
  });

  it("shows remote task.create delegated workers in Running / Previous agents with peer pills and keeps them out of Launched", async () => {
    const parentCard = blankCard("t-origin", "user", "Local coordinator", AT, {
      model: "gpt-5",
      cwd: "/repo",
    } as unknown as Parameters<typeof blankCard>[4]);
    const remoteRunning = {
      ...blankCard("t-remote-run", "worker", "Studio build check", AT, {
        botId: null,
        parent: null,
        model: "gpt-5",
        cwd: "/repo",
      }),
      epoch: "epoch-remote",
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      launchedBy: {
        kind: "launch" as const,
        threadId: "t-origin",
        environmentId: "peer-a",
        environmentLabel: "Origin MacBook",
        threadTitle: "Local coordinator",
        via: "delegate_task" as const,
      },
      status: "running" as const,
      activeRunId: "run-remote-1",
    } as unknown as ThreadCard;
    const remoteDone = {
      ...blankCard("t-remote-done", "worker", "Linux bench audit", AT, {
        botId: null,
        parent: null,
        model: "gpt-5",
        cwd: "/repo",
      }),
      epoch: "epoch-remote",
      machine: { nodeId: "peer-c", name: "Linux Runner" },
      launchedBy: {
        kind: "launch" as const,
        threadId: "t-origin",
        environmentId: "peer-a",
        environmentLabel: "Origin MacBook",
        threadTitle: "Local coordinator",
        via: "delegate_task" as const,
      },
      status: "failed" as const,
      activeRunId: undefined,
      latestRunOutcome: "failed" as const,
      unread: true,
    } as unknown as ThreadCard;
    const regularLaunched = {
      ...blankCard("t-launch-lane", "user", "Feature thread launch", AT, {
        botId: null,
        parent: null,
        model: "gpt-5",
        cwd: "/repo",
      }),
      epoch: "epoch-remote",
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      launchedBy: {
        kind: "launch" as const,
        threadId: "t-origin",
        environmentId: "peer-a",
        environmentLabel: "Origin MacBook",
        threadTitle: "Local coordinator",
        via: "thread_launch" as const,
      },
      status: "idle" as const,
      latestRunOutcome: "completed" as const,
    } as unknown as ThreadCard;

    const parentLines = [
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
    ];
    const threads: Record<string, { card: ThreadCard; lines: ReturnType<typeof line>[] }> = {
      "t-origin": {
        card: {
          ...parentCard,
          epoch: "epoch-remote",
          status: "idle",
          appliedSeq: parentLines.length,
          children: { total: 0, running: 0 },
        } as unknown as ThreadCard,
        lines: parentLines,
      },
      "t-remote-run": { card: remoteRunning, lines: [] },
      "t-remote-done": { card: remoteDone, lines: [] },
      "t-launch-lane": { card: regularLaunched, lines: [] },
    };
    const fake = new FakeHost(
      { epoch: "epoch-remote", threads, bots: [], projects: [] },
      { runStepMs: 60_000 },
    );
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const unwatch = client.watchThread("t-origin");
    // "peer-a" (Origin MacBook) is this machine: the remote children name it as their launcher's machine.
    knowLocalNode(client, "peer-a");

    const cards: Record<string, ThreadCard> = {};
    for (const [id, entry] of Object.entries(threads)) cards[id] = entry.card;

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    act(() => {
      root.render(
        createElement(
          HostProvider as import("react").ComponentType<Omit<import("react").ComponentProps<typeof HostProvider>, "children"> & { children?: import("react").ReactNode }>,
          { value: { client, now: () => new Date(), desktop: false, build: null } },
          createElement(V1AgentsDetailsSection, {
            threadId: "t-origin",
            card: threads["t-origin"]!.card,
            cards,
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
      expect(container.querySelector("#thread-details-lineage-heading")?.textContent).toBe(
        "Lineage · 1 running",
      );
    });

    // Running remote delegated worker appears in Running agents with its quiet peer pill.
    const activeRow = Array.from(container.querySelectorAll<HTMLElement>('[data-lineage-active-agent]')).find(row => row.dataset.lineageActiveAgent === `thread::remote:${JSON.stringify(["peer-b", "t-remote-run"])}`);
    expect(activeRow).not.toBeNull();
    expect(activeRow?.querySelector('[data-agent-peer-pill=""]')?.textContent).toBe("Mac Studio");

    // Previous agents has count = 1, 1 failed, and shows the remote failed worker with its peer pill.
    const prevToggle = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    expect(prevToggle?.textContent).toBe("1");
    expect(container.querySelector('[data-lineage-previous-open=""]')?.textContent).toContain("1 failed");
    act(() => {
      prevToggle?.click();
    });
    const prevRow = Array.from(container.querySelectorAll<HTMLElement>('[data-lineage-previous-agent]')).find(row => row.dataset.lineagePreviousAgent === `thread::remote:${JSON.stringify(["peer-c", "t-remote-done"])}`);
    expect(prevRow).not.toBeNull();
    expect(prevRow?.querySelector('[data-agent-peer-pill=""]')?.textContent).toBe("Linux Runner");

    // Launched strictly contains only the thread_launch card, never remote task.create workers.
    const launchedGroup = container.querySelector('[data-lineage-launched-group=""]');
    const launchedToggle = launchedGroup?.querySelector<HTMLButtonElement>('[data-lineage-launched-toggle=""]');
    expect(launchedToggle?.textContent).toContain("1 done");
    act(() => {
      launchedToggle?.click();
    });
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(1);
    expect(launchedGroup?.textContent).toContain("Feature thread launch");
    expect(launchedGroup?.textContent).not.toContain("Studio build check");
    expect(launchedGroup?.textContent).not.toContain("Linux bench audit");
  });

  it("renders a Delegated from back-link (distinct from Launched by) on a remote task.create worker's own Details view", () => {
    const remoteWorker = makeCard("t-worker-remote", {
      title: "Remote delegated task",
      kind: "worker",
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "t-origin-parent",
        environmentId: "peer-a",
        environmentLabel: "Origin Studio",
        threadTitle: "Origin Coordinator",
        via: "delegate_task",
      },
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onOpenThread = vi.fn();
    const onClose = vi.fn();

    act(() => {
      root.render(
        createElement(V1AgentsDetailsSection, {
          threadId: "t-worker-remote",
          card: remoteWorker,
          cards: { "t-worker-remote": remoteWorker },
          onOpenThread,
          onClose,
        }),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const delegatedSection = container.querySelector('[data-lineage-delegated-from=""]');
    expect(delegatedSection).not.toBeNull();
    expect(delegatedSection?.textContent).toContain("Delegated from");
    expect(delegatedSection?.textContent).toContain("Origin Coordinator");
    expect(delegatedSection?.textContent).toContain("Origin Studio");
    // Must not render "Launched by" for remote task.create workers.
    expect(container.querySelector('[aria-label^="Launched by:"]')).toBeNull();

    const delegatedBtn = container.querySelector<HTMLButtonElement>(
      '[aria-label="Delegated from: Origin Coordinator (unavailable)"]',
    );
    expect(delegatedBtn?.disabled).toBe(true);
    expect(delegatedBtn?.title).toContain("unavailable");
    act(() => { delegatedBtn?.click(); });
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});
