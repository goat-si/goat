// @vitest-environment jsdom
// Checkpoint Restore and Turn Fork into a new worktree on a thread that runs on another machine: the connected host
// forwards the checkpoint turn list (vcs_diff), revert_checkpoint and fork_thread with a worktree to that machine
// (REMOTE_THREAD_OPS), so the timeline offers them there when the host says so, and keeps them hidden on an older host.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { DeferredTurnForkMenu } from "./deferredRewindBranchDialog.ts";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h(
      "div",
      { "data-mock-legend-list": "" },
      props.data.map((item, index) =>
        h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index })),
      ),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null,
    );
  },
}));
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList;
}

const MACHINE = { nodeId: "node-studio", name: "mac-studio" };

function remoteCard(id: string): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    projectId: "proj-1",
    sideChatOf: undefined,
    machine: MACHINE,
    workspace: { mode: "local", root: "/remote/repo", worktreePath: null, branch: "main", baseRef: null, managed: false, preparation: null },
  } as unknown as ThreadCard;
}

function twoTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  const answer = (seq: number, at: string, runId: string, id: string, text: string) =>
    makeLine(seq, at, { type: "item.completed", runId, engineLocator: null, item: makeItem(threadId, runId, id, at, { type: "assistant_message", messageId: id, text, streaming: false }) });
  return [
    makeLine(1, t0, { type: "input.accepted", inputId: "in-1", text: "First question", from: { kind: "user" }, mode: "followup" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
    answer(3, t1, "r-1", "asst-1", "First answer"),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    makeLine(5, t2, { type: "input.accepted", inputId: "in-2", text: "Second question", from: { kind: "user" }, mode: "followup" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null }),
    answer(7, t3, "r-2", "asst-2", "Second answer"),
    makeLine(8, t3, { type: "run.finished", runId: "r-2", outcome: "completed" }),
  ];
}

/** The second message was edited once: r-2 and r-3 are its two versions, r-3 is shown. */
function branchedLines(threadId: string): LogLine[] {
  const t4 = "2026-12-01T00:00:20.000Z";
  const t5 = "2026-12-01T00:00:25.000Z";
  return [
    ...twoTurnLines(threadId),
    makeLine(9, t4, { type: "branch.switched", activeHeadRunId: "r-1", previousHeadRunId: "r-2", rewoundBeforeRunId: "r-2", executionMode: "context_carryover" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(10, t4, { type: "input.accepted", inputId: "in-3", text: "Second question, edited", from: { kind: "user" }, mode: "followup" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(11, t4, { type: "run.started", runId: "r-3", inputIds: ["in-3"], generation: 1, engineRef: null }),
    makeLine(12, t5, { type: "item.completed", runId: "r-3", engineLocator: null, item: makeItem(threadId, "r-3", "asst-3", t5, { type: "assistant_message", messageId: "asst-3", text: "Edited answer", streaming: false }) }),
    makeLine(13, t5, { type: "run.finished", runId: "r-3", outcome: "completed" }),
  ];
}

const CHECKPOINTS = {
  scope: "turn" as const,
  state: "ready" as const,
  files: [],
  totals: { count: 0, additions: 0, deletions: 0 },
  turns: [
    { turn: 0, runId: null, status: "ready" as const, files: { count: 0, additions: 0, deletions: 0 } },
    { turn: 1, runId: "r-1", status: "ready" as const, files: { count: 1, additions: 3, deletions: 0 } },
    { turn: 2, runId: "r-2", status: "ready" as const, files: { count: 1, additions: 2, deletions: 1 } },
  ],
};

describe("checkpoint controls on a thread on another machine", () => {
  // The fork menu is its own chunk: load it first so a click shows it in the same act (a cold worker loads it later).
  beforeAll(async () => {
    await DeferredTurnForkMenu.preload();
  });

  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    container.style.height = "600px";
    document.body.appendChild(container);
    root = createRoot(container);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
      return Number.parseFloat(this.style.height) || 600;
    });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      return Number.parseFloat(this.style.height) || 60;
    });
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    useCheckpointRollbackStore.getState().resetForTests();
  });

  const statusListeners = new Set<(status: null, event: "status") => void>();

  async function mount(flags: { readonly panels: boolean; readonly commands: boolean; readonly fork: boolean; readonly lines?: LogLine[]; readonly kind?: "bot" }) {
    const world = demoWorld();
    const lines = flags.lines ?? twoTurnLines("t-remote-ckpt");
    const card = { ...remoteCard("t-remote-ckpt"), ...(flags.kind ? { kind: flags.kind } : {}) } as ThreadCard;
    statusListeners.clear();
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "conversationBranching").mockReturnValue(true);
    vi.spyOn(client, "watchHostStatus").mockImplementation((cb) => {
      statusListeners.add(cb as (status: null, event: "status") => void);
      return () => { statusListeners.delete(cb as (status: null, event: "status") => void); };
    });
    vi.spyOn(client, "hasRemotePanelsCapability").mockReturnValue(flags.panels);
    vi.spyOn(client, "remoteThreadCommands").mockReturnValue(flags.commands);
    vi.spyOn(client, "remoteSideChatFork").mockReturnValue(flags.fork);
    const vcsDiff = vi.spyOn(client, "vcsDiff").mockResolvedValue(CHECKPOINTS as unknown as Awaited<ReturnType<typeof client.vcsDiff>>);
    const command = vi.spyOn(client, "command");
    // The app opens a remote thread by its machine-scoped key, the key its card is stored under.
    const key = threadKey(card.id, MACHINE);
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, { threadId: key, lines, streaming: {}, cwd: "/remote/repo", onOpenThread: vi.fn() }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    // The thread's card has arrived once its responses offer Fork (every connected user thread does).
    if (flags.kind !== "bot") await vi.waitFor(() => expect(forkButton()).not.toBeNull());
    return { card, key, vcsDiff, command, client };
  }

  const forkButton = () => container.querySelector<HTMLButtonElement>('button[aria-label="Fork from this response"]');
  const editCount = () => container.querySelectorAll('[data-user-message-edit]').length;

  const checkpointListReads = (spy: { readonly mock: { readonly calls: ReadonlyArray<ReadonlyArray<unknown>> } }) =>
    spy.mock.calls.filter(([input]) => (input as { runId?: string }).runId === undefined);

  it("reads the turn list on the thread's machine but keeps in-thread Edit hidden on a host that does not forward branching", async () => {
    const { key, vcsDiff } = await mount({ panels: true, commands: true, fork: false });
    expect(checkpointListReads(vcsDiff).map(([input]) => input)).toContainEqual(expect.objectContaining({ threadId: key, scope: "turn" }));
    expect(container.querySelectorAll("[data-user-message-meta]")).toHaveLength(2);
    expect(editCount()).toBe(0);
  });

  it("offers Edit and the version switcher once the host says it forwards branching, and sends the thread's machine", async () => {
    const { card, key, command, client } = await mount({ panels: true, commands: true, fork: false, lines: branchedLines("t-remote-ckpt") });
    expect(editCount()).toBe(0);
    expect(container.querySelector("[data-branch-switcher]")).toBeNull();
    // The status arrives after the timeline mounted: only the host status feed announces it.
    vi.spyOn(client, "remoteConversationBranching").mockReturnValue(true);
    await act(async () => statusListeners.forEach((notify) => notify(null, "status")));
    expect(editCount()).toBeGreaterThan(0);
    const previous = container.querySelector<HTMLButtonElement>('[data-branch-switcher] button');
    expect(previous).not.toBeNull();
    await act(async () => previous?.click());
    const switches = () => command.mock.calls.map(([body]) => body as Record<string, unknown>).filter((body) => body.type === "switch_branch");
    await vi.waitFor(() => expect(switches()).toHaveLength(1));
    expect(switches()[0]).toMatchObject({ threadId: card.id, targetRunId: "r-2", machine: { nodeId: MACHINE.nodeId } });
    expect(key).not.toBe(card.id);
  });

  it("keeps an open edit and its file restore through a reconnect, and closes it when the host no longer forwards", async () => {
    const { client } = await mount({ panels: true, commands: true, fork: false });
    // Only the forwarding flag counts here: this host's own restore flag is about its own threads.
    vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(false);
    const forwards = vi.spyOn(client, "remoteConversationBranching");
    const status = async (value: boolean | null) => {
      forwards.mockReturnValue(value);
      await act(async () => statusListeners.forEach((notify) => notify(null, "status")));
    };
    const editor = () => container.querySelector("[data-user-message-editor]");
    await status(true);
    await act(async () => [...container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]")].at(-1)?.click());
    await vi.waitFor(() => expect(editor()?.querySelector("[data-restore-files-toggle]")).toBeTruthy());
    await status(null);
    expect(editor()?.querySelector("[data-restore-files-toggle]")).toBeTruthy();
    await status(true);
    expect(editor()).not.toBeNull();
    await status(false);
    expect(editor()).toBeNull();
    expect(editCount()).toBe(0);
  });

  it("keeps the branch controls hidden on a remote bot chat, whose Hub owner the frame cannot name", async () => {
    const { client } = await mount({ panels: true, commands: true, fork: false, kind: "bot" });
    vi.spyOn(client, "remoteConversationBranching").mockReturnValue(true);
    await act(async () => statusListeners.forEach((notify) => notify(null, "status")));
    expect(editCount()).toBe(0);
  });

  it("keeps checkpoint controls hidden when the host does not forward thread commands", async () => {
    const { vcsDiff } = await mount({ panels: true, commands: false, fork: false });
    expect(checkpointListReads(vcsDiff)).toEqual([]);
    expect(editCount()).toBe(0);
  });

  it("offers Fork from here in a new worktree and sends it for the thread's machine when the host forwards forks", async () => {
    const { key, command } = await mount({ panels: true, commands: true, fork: true });
    await act(async () => forkButton()?.click());
    const worktree = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="worktree"]');
    expect(worktree).not.toBeNull();
    await act(async () => worktree?.click());
    const forks = () => command.mock.calls.map(([body]) => body as Record<string, unknown>).filter((body) => body.type === "fork_thread");
    await vi.waitFor(() => expect(forks()).toHaveLength(1));
    expect(forks()[0]).toMatchObject({ threadId: key, runId: "r-1", worktree: { includeUncommitted: true } });
  });

  it("forks in place without a worktree choice when the host does not forward forks", async () => {
    await mount({ panels: true, commands: true, fork: false });
    await act(async () => forkButton()?.click());
    expect(container.querySelector('[data-turn-fork-option="worktree"]')).toBeNull();
  });
});
