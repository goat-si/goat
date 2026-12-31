// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { knowLocalNode } from "../test/localFleet.ts";
import { blankCard, FakeHost, type FakeWorld, item, line } from "../host/fakeHost.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { WorkerGraph } from "./WorkerGraph.tsx";
import { workerTree } from "./workerTree.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { V1I18n } from "../i18n.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover.tsx";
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

function parentThread(id: string, title: string) {
  return blankCard(id, "user", title, AT, {
    model: "gpt-5",
    cwd: "/repo",
  } as unknown as Parameters<typeof blankCard>[4]);
}

function created(card: ThreadCard) {
  return line(1, AT, {
    type: "thread.created",
    kind: card.kind,
    title: card.title,
    projectId: null,
    botId: null,
    parent: null,
    engine: card.engine,
    followUpMode: card.followUpMode,
  });
}

function runStarted() {
  return line(2, AT, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null });
}

function nativeAgentLine(threadId: string, seq: number, itemId: string, agent: {
  subagentId: string;
  title: string;
  prompt: string;
  progress?: string;
  result: string | null;
  status: "running" | "completed" | "failed" | "cancelled";
}) {
  return line(seq, AT, {
    type: "item.completed",
    runId: "run-1",
    engineLocator: null,
    item: item(threadId, "run-1", itemId, AT, {
      type: "subagent",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      ...agent,
    }),
  });
}

function remoteLaunch(
  id: string,
  kind: "worker" | "user",
  title: string,
  via: "delegate_task" | "thread_launch",
  machine: NonNullable<ThreadCard["machine"]>,
): ThreadCard {
  return {
    ...blankCard(id, kind, title, AT, { botId: null, parent: null, model: "gpt-5", cwd: "/repo" }),
    epoch: "epoch-remote",
    machine,
    launchedBy: {
      kind: "launch",
      threadId: "t-origin",
      environmentId: "peer-a",
      environmentLabel: "Origin MacBook",
      threadTitle: "Local coordinator",
      via,
    },
  };
}

function mountLineage(
  threadId: string,
  initialCards: Record<string, ThreadCard>,
  client?: HostClient,
  unwatch?: () => void,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const onOpenThread = vi.fn();
  const onClose = vi.fn();
  const renderCards = (cards: Record<string, ThreadCard>) => {
    const section = (
      <V1AgentsDetailsSection
        threadId={threadId}
        card={cards[threadId]!}
        cards={cards}
        onOpenThread={onOpenThread}
        onClose={onClose}
      />
    );
    const view = client
      ? <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{section}</HostProvider>
      : section;
    act(() => root.render(view));
  };
  renderCards(initialCards);
  cleanup = () => {
    unwatch?.();
    act(() => root.unmount());
    client?.close();
    container.remove();
  };
  return { container, onOpenThread, onClose, renderCards };
}

function mountWatchedLineage(threadId: string, world: FakeWorld, localNode?: string) {
  const fake = new FakeHost(world, { runStepMs: 60_000 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const unwatch = client.watchThread(threadId);
  if (localNode) knowLocalNode(client, localNode);
  const cards: Record<string, ThreadCard> = {};
  for (const [id, entry] of Object.entries(world.threads)) cards[id] = entry.card;
  return mountLineage(threadId, cards, client, unwatch);
}

function rightPanel(threadId: string) {
  return selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(threadId));
}

function selectedAgent(panel: ReturnType<typeof rightPanel>) {
  const surface = panel.surfaces.find((entry) => entry.kind === "agents");
  return surface?.kind === "agents" ? surface.selectedAgentKey : null;
}

function click(button: HTMLButtonElement | null | undefined) {
  act(() => button?.click());
}

describe("Worker graph", () => {
  it("follows scoped launch, delegate and child edges, cutting cycles and excluding promotions", () => {
    const machine = { nodeId: "peer-b", name: "Peer B" };
    const root = parentThread("t-origin", "Origin");
    const remote = remoteLaunch("worker", "worker", "Remote", "delegate_task", machine);
    const launch = remoteLaunch("launch", "user", "Launched", "thread_launch", machine);
    const child = makeCard("nested", { machine, parent: { threadId: "worker", byItemId: "i" } });
    const cards = [root, remote, launch, child, makeCard("worker"),
      makeCard("unrelated", { parent: { threadId: "worker", byItemId: "j" } }),
      makeCard("promoted", { launchedBy: { threadId: root.id, kind: "promotion" } }),
      makeCard("archived", { archivedAt: AT, launchedBy: { threadId: root.id, kind: "launch" } }),
    ];
    const held = Object.fromEntries(cards.map(card => [threadKey(card.id, card.machine), card]));
    const tree = workerTree(root, held, [], "peer-a");
    expect(tree.children.map(node => node.card)).toEqual([remote, launch]);
    expect(tree.children[0]?.children.map(node => node.card)).toEqual([child]);
    const updated = { ...held, [threadKey(child.id, machine)]: { ...child, latestRunOutcome: "completed" as const } };
    expect(workerTree(root, updated, [], "peer-a").children[0]?.children[0]?.card?.latestRunOutcome).toBe("completed");
    expect(workerTree(root, held, [], "other").children).toEqual([]);
    const cycle = { ...root, parent: { threadId: root.id, byItemId: "self" } };
    expect(workerTree(cycle, { [root.id]: cycle }, [], null).children).toEqual([]);
  });

  it("opens a completed native worker from the keyboard-focusable graph", async () => {
    const card = parentThread("graph", "Coordinator");
    const lines = [created(card), runStarted(), nativeAgentLine(card.id, 3, "item", {
      subagentId: "audit", title: "Auditor", prompt: "Review", result: "OK", status: "completed",
    })];
    const world = { epoch: "epoch-test-1", bots: [], projects: [], threads: {
      graph: { card: { ...card, epoch: "epoch-test-1", appliedSeq: lines.length }, lines },
    } };
    const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "test" });
    const unwatch = client.watchThread(card.id);
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { act(() => root.unmount()); unwatch(); client.close(); container.remove(); };
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1I18n><Popover defaultOpen>
        <PopoverTrigger>Details</PopoverTrigger>
        <PopoverPopup variant="panel" initialFocus={false}>
          <WorkerGraph card={card} threadId={card.id} onOpenThread={vi.fn()} />
        </PopoverPopup>
      </Popover></V1I18n>
    </HostProvider>));
    const toggle = document.querySelector<HTMLButtonElement>('button[data-slot="dialog-trigger"][aria-haspopup="dialog"]')!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    toggle.focus();
    await act(async () => toggle.click());
    const dialog = () => document.querySelector<HTMLElement>('[role="dialog"][data-slot="dialog-popup"]')!;
    expect(document.getElementById(dialog().getAttribute("aria-labelledby")!)?.textContent).toBe("Worker graph");
    await act(async () => { dialog().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(toggle);
    await act(async () => toggle.click());
    const region = dialog().querySelector<HTMLElement>('[role="region"][aria-label="Worker graph"]')!;
    expect(region.tabIndex).toBe(0);
    await vi.waitFor(() => expect(region.textContent).toContain("Auditor"));
    const worker = region.querySelector<HTMLButtonElement>('button[title="Auditor"]')!;
    expect(worker.textContent).toContain("Done");
    worker.focus();
    expect(document.activeElement).toBe(worker);
    await act(async () => worker.click());
    expect(selectedAgent(rightPanel(card.id))).toBe("native:graph:codex:audit");
    expect(region.isConnected).toBe(false);
  });
});

describe("V1AgentsDetailsSection (Lineage)", () => {
  it("renders Lineage · N running, active running agents, Previous agents with failed count, and closes popover on click", async () => {
    const parentCard = parentThread("t-main", "Main thread");
    const lines = [
      created(parentCard),
      runStarted(),
      nativeAgentLine("t-main", 3, "sa-live", {
        subagentId: "sub-live", title: "Galileo", prompt: "Inspect tests", progress: "Reading files",
        status: "running", result: null,
      }),
      nativeAgentLine("t-main", 4, "sa-done", {
        subagentId: "sub-done", title: "Kepler", prompt: "Audit CSS", status: "completed", result: "All clean",
      }),
      nativeAgentLine("t-main", 5, "sa-fail", {
        subagentId: "sub-fail", title: "Tycho", prompt: "Run bench", status: "failed", result: "Timed out",
      }),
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
    const { container, onClose } = mountWatchedLineage("t-main", world);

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
    click(runningBtn);
    expect(onClose).toHaveBeenCalledTimes(1);
    const panelState = rightPanel("t-main");
    expect(panelState.isOpen).toBe(true);
    expect(panelState.activeSurfaceId).toBe("agents");
    expect(selectedAgent(panelState)).toBe("native:t-main:codex:sub-live");

    // Clicking the right count + chevron button expands the inline previous agents list WITHOUT closing the popover.
    click(prevToggleBtn);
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
    click(keplerBtn);
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(selectedAgent(rightPanel("t-main"))).toBe("native:t-main:codex:sub-done");

    // Clicking the right toggle again collapses the inline list WITHOUT closing the popover.
    click(prevToggleBtn);
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(prevToggleBtn?.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector('[data-lineage-previous-agents=""]')).toBeNull();

    // Clicking the left Previous agents button opens the Agents list (no selected key) and closes the popover.
    click(prevOpenBtn);
    expect(onClose).toHaveBeenCalledTimes(3);
    expect(selectedAgent(rightPanel("t-main"))).toBeUndefined();
  });

  it("keeps previousCount, failed/needs-you badges, and paginated inline list 100% consistent across native + delegated children", async () => {
    const parentCard = parentThread("t-mix", "Mixed lineage thread");
    const threads: FakeWorld["threads"] = {};
    const parentLines = [
      created(parentCard),
      runStarted(),
      // The running native subagent stays in Running agents, never Previous agents.
      nativeAgentLine("t-mix", 3, "sa-active", {
        subagentId: "sub-active", title: "Active scout", prompt: "Scan", status: "running", result: null,
      }),
    ];

    // 5 finished native subagents (3 done, 1 failed, 1 interrupted).
    const nativeSpecs = [
      { id: "n1", title: "Native done 1", status: "completed" },
      { id: "n2", title: "Native done 2", status: "completed" },
      { id: "n3", title: "Native done 3", status: "completed" },
      { id: "n4", title: "Native fail 4", status: "failed" },
      { id: "n5", title: "Native stop 5", status: "cancelled" },
    ] as const;
    for (const [idx, spec] of nativeSpecs.entries()) {
      parentLines.push(nativeAgentLine("t-mix", 4 + idx, `sa-${spec.id}`, {
        subagentId: spec.id, title: spec.title, prompt: spec.title, result: "Done", status: spec.status,
      }));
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

    const { container, onClose } = mountWatchedLineage("t-mix", {
      epoch: "epoch-mix", threads, bots: [], projects: [],
    });

    await vi.waitFor(() => {
      expect(container.querySelector('[data-lineage-previous-toggle=""]')?.textContent).toBe("10");
    });

    // Left button shows exact failed (2: Native fail 4 + Child fail 4) and need you (1: Child needs input 5) counts.
    const openBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-open=""]');
    expect(openBtn?.textContent).toContain("2 failed");
    expect(openBtn?.textContent).toContain("1 need you");

    // Expand inline: initial 6 rows + "Show 4 more" (without closing popover).
    const toggleBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    click(toggleBtn);
    expect(onClose).not.toHaveBeenCalled();
    const listBox = container.querySelector('[data-lineage-previous-agents=""]');
    expect(listBox?.querySelectorAll("li")).toHaveLength(6);

    const showMoreBtn = [...(listBox?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("Show 4 more"),
    );
    expect(showMoreBtn).toBeDefined();
    click(showMoreBtn);
    expect(onClose).not.toHaveBeenCalled();
    expect(listBox?.querySelectorAll("li")).toHaveLength(10);
    // Launched worker must not appear in Previous agents list.
    expect(listBox?.textContent).not.toContain("Separate launched lane");

    // Clicking a finished delegated child row opens thread:<id> in the right panel and closes the popover.
    const childBtn = listBox?.querySelector<HTMLButtonElement>(
      '[aria-label="Open previous agent: Child done 1"]',
    );
    expect(childBtn).not.toBeNull();
    click(childBtn);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(selectedAgent(rightPanel("t-mix"))).toBe("thread:c1");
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

    const { container, onClose, renderCards } = mountLineage("t-fallback", { "t-fallback": parentCard });
    expect(container.querySelector('[data-thread-relationships-panel]')).toBeNull();
    expect(container.textContent).not.toContain("Previous agents");

    // Re-render with a finished delegated child card (still without HostProvider): count and list stay in sync.
    renderCards({ "t-fallback": parentCard, "t-child-done": finishedChild });
    const toggleBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    expect(toggleBtn?.textContent).toBe("1");
    click(toggleBtn);
    expect(container.querySelectorAll('[data-lineage-previous-agents=""] li')).toHaveLength(1);
    const childBtn = container.querySelector<HTMLButtonElement>(
      '[aria-label="Open previous agent: Fallback child"]',
    );
    expect(childBtn).not.toBeNull();
    click(childBtn);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(selectedAgent(rightPanel("t-fallback"))).toBe("thread:t-child-done");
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

    const { container, onOpenThread, onClose } = mountLineage("t-current", cards);

    // Defensive launchedBy row and parent row both render and close popover on click.
    const launcherBtn = container.querySelector<HTMLButtonElement>('[aria-label="Launched by: Release coordinator"]');
    expect(launcherBtn).not.toBeNull();
    expect(launcherBtn?.textContent).toContain("Mac Studio");
    click(launcherBtn);
    expect(onOpenThread).toHaveBeenCalledWith(':remote:["node","t-launcher"]');
    expect(onClose).toHaveBeenCalledTimes(1);

    const parentBtn = container.querySelector<HTMLButtonElement>('[aria-label="Open parent thread: Epic parent"]');
    expect(parentBtn).not.toBeNull();
    click(parentBtn);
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
    click(launchedToggle);
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(6);
    expect(launchedGroup?.querySelectorAll("li")[0]?.textContent).toContain("Launched lane 0");
    const showMoreBtn = [...(launchedGroup?.querySelectorAll("button") ?? [])].find((btn) =>
      btn.textContent?.includes("Show 2 more"),
    );
    expect(showMoreBtn).toBeDefined();
    click(showMoreBtn);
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
    click(doneLaunched);
    expect(onOpenThread).toHaveBeenCalledWith("t-launched-7");
    expect(onClose).toHaveBeenCalledTimes(3);

    // Toggling the Launched row again collapses the list back to one row.
    click(launchedToggle);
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

    const { container } = mountLineage("t-root", {
      "t-root": currentCard,
      "t-remote-launched": remoteLaunched,
      "t-sub-both": subagentWithLauncher,
    }, localHost);

    const launchedGroup = container.querySelector('[data-lineage-launched-group=""]');
    expect(launchedGroup).not.toBeNull();
    const launchedToggle = launchedGroup?.querySelector<HTMLButtonElement>('[data-lineage-launched-toggle=""]');
    expect(launchedToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(launchedToggle?.textContent).toContain("1 running");
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(0);
    click(launchedToggle);
    expect(launchedGroup?.querySelectorAll("li")).toHaveLength(1);
    expect(launchedGroup?.querySelector('[aria-label="Open launched thread: Studio launched lane"]')).not.toBeNull();
    expect(launchedGroup?.querySelector('[aria-label="Open launched thread: Subagent with launchedBy"]')).toBeNull();

    // The subagent stays in Previous agents (count = 1).
    const toggleBtn = container.querySelector<HTMLButtonElement>('[data-lineage-previous-toggle=""]');
    expect(toggleBtn?.textContent).toBe("1");
  });

  it("shows remote task.create delegated workers in Running / Previous agents with peer pills and keeps them out of Launched", async () => {
    const parentCard = parentThread("t-origin", "Local coordinator");
    const remoteRunning = {
      ...remoteLaunch("t-remote-run", "worker", "Studio build check", "delegate_task", {
        nodeId: "peer-b", name: "Mac Studio",
      }),
      status: "running",
      activeRunId: "run-remote-1",
    };
    const remoteDone = {
      ...remoteLaunch("t-remote-done", "worker", "Linux bench audit", "delegate_task", {
        nodeId: "peer-c", name: "Linux Runner",
      }),
      status: "failed",
      activeRunId: undefined,
      latestRunOutcome: "failed" as const,
      unread: true,
    } as unknown as ThreadCard;
    const regularLaunched = {
      ...remoteLaunch("t-launch-lane", "user", "Feature thread launch", "thread_launch", {
        nodeId: "peer-b", name: "Mac Studio",
      }),
      status: "idle",
      latestRunOutcome: "completed" as const,
    };

    const parentLines = [created(parentCard)];
    const threads: FakeWorld["threads"] = {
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
    // "peer-a" (Origin MacBook) is this machine: the remote children name it as their launcher's machine.
    const { container } = mountWatchedLineage("t-origin", {
      epoch: "epoch-remote", threads, bots: [], projects: [],
    }, "peer-a");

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
    click(prevToggle);
    const prevRow = Array.from(container.querySelectorAll<HTMLElement>('[data-lineage-previous-agent]')).find(row => row.dataset.lineagePreviousAgent === `thread::remote:${JSON.stringify(["peer-c", "t-remote-done"])}`);
    expect(prevRow).not.toBeNull();
    expect(prevRow?.querySelector('[data-agent-peer-pill=""]')?.textContent).toBe("Linux Runner");

    // Launched strictly contains only the thread_launch card, never remote task.create workers.
    const launchedGroup = container.querySelector('[data-lineage-launched-group=""]');
    const launchedToggle = launchedGroup?.querySelector<HTMLButtonElement>('[data-lineage-launched-toggle=""]');
    expect(launchedToggle?.textContent).toContain("1 done");
    click(launchedToggle);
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
    const { container, onOpenThread, onClose } = mountLineage("t-worker-remote", {
      "t-worker-remote": remoteWorker,
    });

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
    click(delegatedBtn);
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});
