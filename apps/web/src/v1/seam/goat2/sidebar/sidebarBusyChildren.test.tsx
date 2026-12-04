// @vitest-environment jsdom
// A thread whose own turn ended while its subagents / delegated children still run is not finished (owner screenshot
// 2026-12-04, thr_9129fb93...: idle card, four running subagents, sidebar row showed nothing). GOAT 1 parks such a
// thread at runtime idle (client-runtime models.ts:253 @ origin/dev aff016ec4), lists it as "waiting"
// (threadListPriority.ts:56, server threadListView.ts:233) and its sidebar row shows "Waiting" with a CircleDot icon
// (SidebarThreadRow.tsx:610-611,1319), not the spinner a running turn shows.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { OfflineTransport } from "../../../../host/transport.ts";
import { V1I18n } from "../i18n.tsx";
import { clearThreadSidebarSearch } from "./ThreadSidebarHeader.tsx";
import { ThreadSidebarList, type ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { setSidebarRowLayout } from "./sidebarRowLayout.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const REMOTE = { nodeId: "peer-b", name: "Mac Studio" } as const;

function makeCard(id: string, title: string, index: number, overrides: Partial<Goat2SidebarCard> & Record<string, unknown> = {}): Goat2SidebarCard {
  const updatedAt = new Date(Date.UTC(2026, 11, 4, 8, 0, 0) - index * 1000).toISOString();
  return {
    id,
    kind: "user",
    botId: null,
    title,
    projectId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-6" },
      runtimeMode: "full-access",
      cwd: "/Users/dev/goat2",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "Started four risk sweeps.",
    children: { running: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt,
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as Goat2SidebarCard;
}

function subagent(id: string, parent: Goat2SidebarCard, index: number, overrides: Record<string, unknown> = {}): Goat2SidebarCard {
  return makeCard(id, "Risk sweep " + id, index, {
    kind: "worker",
    parent: { threadId: parent.id },
    machine: parent.machine,
    status: "running",
    activeRunId: "run-" + id,
    latestAnswerExcerpt: "",
    ...overrides,
  });
}

function keyed(...cards: Goat2SidebarCard[]): Record<string, Goat2SidebarCard> {
  return Object.fromEntries(cards.map((card) => [threadKey(card.id, card.machine), card]));
}

let cleanup: (() => void) | null = null;

function installJsdomMocks() {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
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
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  Element.prototype.getAnimations = () => [];
  Element.prototype.scrollIntoView = () => {};
}

function renderSidebar(cards: Record<string, Goat2SidebarCard>) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const noop = () => {};
  const hostClient = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const props: ThreadSidebarListProps = {
    cards,
    activeThreadId: null,
    foldOpen: true,
    onFoldOpenChange: noop,
    snoozedOpen: false,
    onSnoozedOpenChange: noop,
    onOpenThread: noop,
    onPin: noop,
    onUnpin: noop,
    onReorderPinned: async () => true,
    onRename: noop,
    onSettle: noop,
    onUnsettle: noop,
    onSnooze: noop,
    onUnsnooze: noop,
    onSetAutoSettle: noop,
    onArchive: noop,
    onRegenerateTitle: noop,
    onDelete: noop,
    onError: noop,
    onMarkRead: async () => true,
    providers: null,
  };
  act(() => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(
          HostProvider,
          { value: { client: hostClient, now: () => new Date(), desktop: false, build: null } },
          createElement(ThreadSidebarList, props),
        ),
      ),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    hostClient.close();
    container.remove();
    cleanup = null;
  };
  return container;
}

/** The row's visible status: its status text and whether it draws the working spinner. */
function rowStatus(container: HTMLElement, id: string) {
  const row = container.querySelector<HTMLElement>('[data-sidebar-row$=":' + id + '"]');
  expect(row, "row " + id).not.toBeNull();
  const statuses = [...row!.querySelectorAll('[role="status"]')].map((el) => el.textContent?.trim() ?? "");
  return { statuses, spinner: row!.querySelector(".motion-safe\\:visible-animate-sidebar-spin") !== null };
}

beforeEach(() => {
  localStorage.clear();
  setSidebarRowLayout("auto");
  installJsdomMocks();
  clearThreadSidebarSearch();
});

afterEach(() => {
  cleanup?.();
  clearThreadSidebarSearch();
  vi.restoreAllMocks();
});

describe("sidebar row of a thread whose turn ended while its children run (GOAT 1 Waiting)", () => {
  it("shows Waiting for an idle local thread with running subagents, and nothing for an idle thread without", () => {
    const parent = makeCard("thr-sweeps", "Risk sweeps", 0, { children: { running: 4, total: 4 } });
    const kids = [1, 2, 3, 4].map((i) => subagent("sweep-" + i, parent, i));
    const quiet = makeCard("thr-quiet", "Quiet thread", 10, { children: { running: 0, total: 2, done: 2 } });
    const finishedKid = subagent("quiet-kid", quiet, 11, { status: "idle", activeRunId: undefined, latestAnswerExcerpt: "Done." });
    const container = renderSidebar(keyed(parent, ...kids, quiet, finishedKid));

    expect(rowStatus(container, parent.id)).toEqual({ statuses: ["Waiting"], spinner: false });
    expect(rowStatus(container, quiet.id)).toEqual({ statuses: [], spinner: false });
  });

  it("shows Waiting for a remote idle thread whose host counts running children, with or without their cards", () => {
    const withCards = makeCard("thr-remote", "Remote sweeps", 0, { machine: REMOTE, children: { running: 1, total: 1 } });
    const kid = subagent("remote-kid", withCards, 1);
    const countOnly = makeCard("thr-remote-count", "Remote count only", 2, { machine: REMOTE, children: { running: 2, total: 3 } });
    const remoteQuiet = makeCard("thr-remote-quiet", "Remote quiet", 3, { machine: REMOTE });
    const container = renderSidebar(keyed(withCards, kid, countOnly, remoteQuiet));

    expect(rowStatus(container, withCards.id)).toEqual({ statuses: ["Waiting"], spinner: false });
    expect(rowStatus(container, countOnly.id)).toEqual({ statuses: ["Waiting"], spinner: false });
    expect(rowStatus(container, remoteQuiet.id)).toEqual({ statuses: [], spinner: false });
  });

  it("holds an idle launcher while its remote task.create (delegate_task) child runs", () => {
    const launcher = makeCard("thr-coordinator", "Coordinator", 0);
    const delegated = makeCard("thr-delegated", "Delegated build", 1, {
      machine: REMOTE,
      status: "running",
      activeRunId: "run-delegated",
      launchedBy: { kind: "launch", threadId: launcher.id, environmentId: "node-a", environmentLabel: "Laptop", via: "delegate_task" },
    });
    const container = renderSidebar(keyed(launcher, delegated));

    expect(rowStatus(container, launcher.id)).toEqual({ statuses: ["Waiting"], spinner: false });
  });

  it("keeps the spinner for a running thread and never borrows another machine's child with the same thread id", () => {
    const running = makeCard("thr-running", "Running thread", 0, { status: "running", activeRunId: "run-1", children: { running: 1, total: 1 } });
    const runningKid = subagent("running-kid", running, 1);
    const local = makeCard("thr-same-id", "Local same id", 2);
    // A child on another machine whose parent id happens to match a local thread's id.
    const foreignKid = makeCard("foreign-kid", "Foreign kid", 3, {
      kind: "worker",
      machine: REMOTE,
      parent: { threadId: local.id },
      status: "running",
      activeRunId: "run-foreign",
    });
    const container = renderSidebar(keyed(running, runningKid, local, foreignKid));

    expect(rowStatus(container, running.id).spinner).toBe(true);
    expect(rowStatus(container, running.id).statuses).toEqual(["Working"]);
    expect(rowStatus(container, local.id)).toEqual({ statuses: [], spinner: false });
  });

  it("follows the cards map when the same launcher card's delegated child stops (shell cache)", () => {
    const launcher = makeCard("thr-cache", "Cache launcher", 0);
    const delegated = makeCard("thr-cache-child", "Delegated child", 1, {
      machine: REMOTE,
      status: "running",
      activeRunId: "run-cache-child",
      launchedBy: { kind: "launch", threadId: launcher.id, environmentId: "node-a", via: "delegate_task" },
    });
    expect(cardShell(launcher, keyed(launcher, delegated))?.pendingBackgroundTasks).toHaveLength(1);
    expect(cardShell(launcher, keyed(launcher, delegated))?.runtime?.status).toBe("idle");
    const stopped = { ...delegated, status: "idle", activeRunId: undefined, latestAnswerExcerpt: "Done." } as Goat2SidebarCard;
    expect(cardShell(launcher, keyed(launcher, stopped))?.pendingBackgroundTasks).toEqual([]);
  });
});
