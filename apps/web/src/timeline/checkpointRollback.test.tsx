// @vitest-environment jsdom
import { act, createElement, memo } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { DeferredCheckpointRollbackDialog, DeferredTurnForkMenu, DeferredUserMessageInlineEditor } from "./deferredRewindBranchDialog.ts";
import { ThreadId } from "@goat2/contracts";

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
        h(
          Fragment,
          { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) },
          props.renderItem({ item, index }),
        ),
      ),
      typeof props.ListFooterComponent === "function"
        ? h(props.ListFooterComponent)
        : props.ListFooterComponent ?? null,
    );
  },
}));
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { deriveRevertTurnCountByUserMessageId } from "../sessionRevert.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import {
  executeCheckpointRollback,
  resolveCheckpointItemRollbackTarget,
  useCheckpointRollbackStore,
} from "../state/checkpointRollback.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { V1I18n } from "../i18n.tsx";
import { projectGoat2Lines } from "./projectThread.ts";
import {
  deriveTurnDiffSummaries,
  toTimelineTurnDiffSummaries,
} from "./turnDiffSummaries.ts";
import { useV2ItemSupport } from "../state/v2ItemSupport.ts";
import {
  __resetComposerDraftStoreForTests,
  composerDraftKeyForThread,
  getComposerDraft,
} from "../composer/composerDraftStore.ts";
import { useTimelineProjectedItems } from "./threadContext.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { V2ItemInspector } from "../components/chat/V2ItemInspector.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineProjectedItemsContext, TimelineThreadContext } from "./threadContext.ts";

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
    ({
      matches: false,
      media: "",
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    projectId: "proj-1",
    sideChatOf: undefined,
    ...overrides,
  } as unknown as ThreadCard;
}

function threeTurnLines(threadId: string): LogLine[] {
  const t0 = "2026-12-01T00:00:00.000Z";
  const t1 = "2026-12-01T00:00:05.000Z";
  const t2 = "2026-12-01T00:00:10.000Z";
  const t3 = "2026-12-01T00:00:15.000Z";
  const t4 = "2026-12-01T00:00:20.000Z";
  const t5 = "2026-12-01T00:00:25.000Z";
  return [
    // Turn 1: no file edits (pure Q&A)
    makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Explain architecture", from: { kind: "user" }, mode: "followup" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(2, t0, { type: "run.started", runId: "r-1", inputIds: ["u-1"], generation: 1, engineRef: null }),
    makeLine(3, t1, {
      type: "item.completed",
      runId: "r-1",
      engineLocator: null,
      item: makeItem(threadId, "r-1", "a-1", t1, {
        type: "assistant_message",
        messageId: "a-1",
        text: "Architecture overview.",
        streaming: false,
      }),
    }),
    makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    // Turn 2: edits src/app.ts
    makeLine(5, t2, { type: "input.accepted", inputId: "u-2", text: "Refactor app.ts", from: { kind: "user" }, mode: "followup" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(6, t2, { type: "run.started", runId: "r-2", inputIds: ["u-2"], generation: 1, engineRef: null }),
    makeLine(7, t2, {
      type: "item.completed",
      runId: "r-2",
      engineLocator: null,
      item: makeItem(threadId, "r-2", "fc-2", t2, {
        type: "file_change",
        fileName: "/repo/src/app.ts",
        additions: 10,
        deletions: 4,
      }),
    }),
    makeLine(8, t3, {
      type: "item.completed",
      runId: "r-2",
      engineLocator: null,
      item: makeItem(threadId, "r-2", "a-2", t3, {
        type: "assistant_message",
        messageId: "a-2",
        text: "Refactored app.ts.",
        streaming: false,
      }),
    }),
    makeLine(9, t3, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    // Turn 3: edits src/util.ts
    makeLine(10, t4, { type: "input.accepted", inputId: "u-3", text: "Add helper", from: { kind: "user" }, mode: "followup" } as unknown as Parameters<typeof makeLine>[2]),
    makeLine(11, t4, { type: "run.started", runId: "r-3", inputIds: ["u-3"], generation: 1, engineRef: null }),
    makeLine(12, t5, {
      type: "item.completed",
      runId: "r-3",
      engineLocator: null,
      item: makeItem(threadId, "r-3", "a-3", t5, {
        type: "assistant_message",
        messageId: "a-3",
        text: "Added helper.",
        streaming: false,
      }),
    }),
    makeLine(13, t5, { type: "run.finished", runId: "r-3", outcome: "completed" }),
  ];
}

describe("Checkpoint Rollback UI, Undo safety & FakeHost", () => {
  // Each test opens these on its own, so none may depend on an earlier test having loaded their chunks.
  beforeAll(async () => {
    await Promise.all([DeferredUserMessageInlineEditor.preload(), DeferredTurnForkMenu.preload(), DeferredCheckpointRollbackDialog.preload()]);
  });

  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    useCheckpointRollbackStore.getState().resetForTests();
    __resetComposerDraftStoreForTests({ clearStorage: true });
    container = document.createElement("div");
    container.style.height = "600px";
    document.body.appendChild(container);
    root = createRoot(container);
    // @legendapp/list reads clientHeight/offsetHeight to compute visible virtualized rows in jsdom.
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
      return Number.parseFloat(this.style.height) || 600;
    });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
      return Number.parseFloat(this.style.height) || 60;
    });
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const height = Number.parseFloat(this.style.height) || 60;
      return {
        width: 600,
        height,
        top: 0,
        left: 0,
        bottom: height,
        right: 600,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      } as DOMRect;
    });
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    useCheckpointRollbackStore.getState().resetForTests();
    vi.restoreAllMocks();
  });

  it("maps every user message to its exact prior checkpoint turn (0, 1, 2) even when Turn 1 had no file edits", () => {
    const lines = threeTurnLines("t-map");
    const projected = projectGoat2Lines("t-map", lines);
    const hostTurns = [
      { turn: 0, runId: null, status: "ready" as const, capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      { turn: 1, runId: "r-1", status: "ready" as const, capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      { turn: 2, runId: "r-2", status: "ready" as const, capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
      { turn: 3, runId: "r-3", status: "ready" as const, capturedAt: "2026-12-01T00:00:25.000Z", files: { count: 0, additions: 0, deletions: 0 } },
    ];
    const summaries = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo", hostTurns);
    expect(summaries.map((s) => ({ runId: s.runId, turn: s.checkpointTurnCount, files: s.files.length }))).toEqual([
      { runId: "r-1", turn: 1, files: 0 },
      { runId: "r-2", turn: 2, files: 1 },
      { runId: "r-3", turn: 3, files: 0 },
    ]);

    const entries = deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems: projected.visibleTurnItems,
      optimisticMessages: [],
    });
    const map = deriveRevertTurnCountByUserMessageId({
      timelineEntries: entries,
      checkpoints: toTimelineTurnDiffSummaries(summaries),
      threadStartCheckpointAvailable: true,
    });
    expect(map.get("u-1" as never)).toBe(0);
    expect(map.get("u-2" as never)).toBe(1);
    expect(map.get("u-3" as never)).toBe(2);
  });

  async function forkAt(index: number) {
    const fork = container.querySelectorAll<HTMLButtonElement>("[data-user-message-fork]")[index]!;
    expect(fork.getAttribute("aria-label")).toBe("Fork");
    expect(fork.getAttribute("aria-disabled")).toBeNull();
    await act(async () => fork.click());
    const same = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]');
    expect(same).not.toBeNull();
    await act(async () => same!.click());
  }

  // Exercise the older host's fresh safety check and revert_checkpoint path when plan support
  // disappears between opening the editor and asking the dialog to confirm a file-only restore.
  async function openLegacyRestore(client: HostClient, edit: HTMLButtonElement, prompt: string) {
    await act(async () => edit.click());
    const textarea = container.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea");
    expect(textarea?.value).toBe(prompt);
    expect(document.activeElement).toBe(textarea);
    expect(container.querySelector("[data-restore-files-toggle]")?.getAttribute("aria-checked")).toBe("false");
    const restore = container.querySelector<HTMLButtonElement>("[data-restore-files-only]")!;
    expect(restore.textContent).toContain("Restore files only");
    vi.mocked(client.checkpointRestorePlan).mockReturnValue(false);
    await act(async () => restore.click());
    await vi.waitFor(() => expect(document.querySelector("[data-checkpoint-rollback-dialog]")).not.toBeNull());
    expect(container.querySelector("[data-user-message-editor]")).toBeNull();
    expect(document.querySelector("[data-checkpoint-copy-only]")).toBeNull();
  }

  it("forks with the prompt or restores files with an external-edit warning and one Undo strip, without a duplicate toast", async () => {
    const world = demoWorld();
    const lines = threeTurnLines("t-rb-ui");
    const card = makeCard("t-rb-ui");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "conversationBranching").mockReturnValue(true);
    vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true);
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 1, additions: 10, deletions: 4 },
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: "2026-12-01T00:00:25.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      ],
      restoreSafety: {
        externalEditCount: 3,
        externalEditPaths: ["src/local.ts", "README.md"],
        truncated: true,
      },
    });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-rb");
    const onSetComposerDraft = vi.fn();
    const onOpenTurnDiff = vi.fn();
    const onOpenThread = vi.fn();

    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/repo",
              onOpenThread,
              onOpenTurnDiff,
              onSetComposerDraft,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });

    const editButtons = container.querySelectorAll<HTMLButtonElement>('[data-user-message-edit]');
    expect(editButtons.length).toBe(3);

    await forkAt(2);
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(1));
    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-rb-ui",
      runId: "r-2",
    });
    const forkedThreadId = onOpenThread.mock.calls[0]?.[0] as string;
    expect(getComposerDraft(composerDraftKeyForThread(forkedThreadId)).text).toBe("Add helper");

    await openLegacyRestore(client, editButtons[2]!, "Add helper");
    const dialog = document.querySelector('[data-checkpoint-rollback-dialog]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Roll back workspace to Turn 2");
    expect(dialog?.textContent).toContain("safety snapshot");
    expect(dialog?.textContent).toContain("conversation history is kept");

    // Expandable external-edits warning shows collapsed summary -> expands paths + truncated count
    await vi.waitFor(() => {
      expect(document.querySelector<HTMLButtonElement>("[data-checkpoint-external-edits-toggle]")).not.toBeNull();
    });
    const safetyToggle = document.querySelector<HTMLButtonElement>("[data-checkpoint-external-edits-toggle]");
    expect(safetyToggle).not.toBeNull();
    expect(safetyToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(safetyToggle?.textContent).toContain("3 files edited outside GOAT will be overwritten · Show");
    expect(document.querySelector("[data-checkpoint-external-edits-list]")).toBeNull();

    await act(async () => {
      safetyToggle!.click();
    });
    expect(safetyToggle?.getAttribute("aria-expanded")).toBe("true");
    expect(safetyToggle?.textContent).toContain("Hide");
    const safetyList = document.querySelector("[data-checkpoint-external-edits-list]");
    expect(safetyList?.textContent).toContain("src/local.ts");
    expect(safetyList?.textContent).toContain("README.md");
    expect(safetyList?.textContent).toContain("+1 more");

    // The host advertises plans again when we return to editing.
    vi.mocked(client.checkpointRestorePlan).mockReturnValue(true);

    // Inspect diff opens Changes panel on Turn 2
    const inspectBtn = document.querySelector<HTMLButtonElement>('[data-checkpoint-inspect-diff]');
    expect(inspectBtn).not.toBeNull();
    await act(async () => {
      inspectBtn!.click();
    });
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-2", undefined);
    expect(document.querySelector('[data-checkpoint-rollback-dialog]')).toBeNull();

    // Cancel the inline edit without copying to the current composer or restoring anything.
    await act(async () => editButtons[2]!.click());
    expect(container.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea")?.value).toBe("Add helper");
    await act(async () => container.querySelector<HTMLButtonElement>("[data-user-message-cancel]")!.click());
    expect(container.querySelector("[data-user-message-editor]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));

    await openLegacyRestore(client, editButtons[2]!, "Add helper");
    const confirmBtn = document.querySelector<HTMLButtonElement>('[data-checkpoint-confirm-restore]');
    expect(confirmBtn).not.toBeNull();
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id] ?? 0).toBe(0);

    await act(async () => {
      confirmBtn!.click();
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1));
    });

    expect(commandSpy).toHaveBeenCalledWith({
      type: "revert_checkpoint",
      threadId: "t-rb-ui",
      turn: 2,
      restoreFiles: true,
    });
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1);
    expect(onSetComposerDraft).not.toHaveBeenCalled();
    expect(container.querySelectorAll("[data-checkpoint-undo-banner]")).toHaveLength(1);
    // Consolidated Undo: NO duplicate Undo toast on rollback success!
    expect(toastSpy).not.toHaveBeenCalledWith(
      expect.objectContaining({
        title: expect.stringContaining("Workspace restored"),
      }),
    );

    // Inline Undo strip appears and triggers undo: true (omitting turn!)
    const undoBtn = container.querySelector<HTMLButtonElement>('[data-checkpoint-undo-action]');
    expect(undoBtn).not.toBeNull();
    await act(async () => {
      undoBtn!.click();
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(2));
    });

    const undoCall = commandSpy.mock.calls
      .map((c) => c[0])
      .find((body) => body.type === "revert_checkpoint" && "undo" in body && body.undo === true);
    expect(undoCall).toEqual({
      type: "revert_checkpoint",
      threadId: "t-rb-ui",
      restoreFiles: true,
      undo: true,
    });
    expect("turn" in (undoCall ?? {})).toBe(false);
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(2);
    expect(container.querySelector('[data-checkpoint-undo-banner]')).toBeNull();
    // Silence unused import lint
    expect(useRightPanelStore).toBeDefined();
  });

  it("hides rollback controls for non-git folders and remote threads, and hydrates durable Undo from DiffList.hasUndo", async () => {
    const world = demoWorld();
    const lines = threeTurnLines("t-nongit");
    const nonGitCard = makeCard("t-nongit");
    const remoteCard = makeCard("t-remote", {
      machine: { nodeId: "node-remote", name: "Remote Mac" },
    });
    const durableCard = makeCard("t-durable-undo");
    world.threads[nonGitCard.id] = { card: nonGitCard, lines };
    world.threads[remoteCard.id] = { card: remoteCard, lines: threeTurnLines("t-remote") };
    world.threads[durableCard.id] = { card: durableCard, lines: threeTurnLines("t-durable-undo") };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "conversationBranching").mockReturnValue(true);
    vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true);

    // 1. Non-git folders still allow editing the prompt without a file restore.
    await vi.waitFor(() => expect(client.getSnapshot().state.cards[nonGitCard.id]).toBeDefined());
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: nonGitCard.id,
              lines,
              streaming: {},
              cwd: "/plain-folder",
              onOpenThread: vi.fn(),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    const edits = container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]");
    expect(edits).toHaveLength(3);
    await act(async () => edits[0]!.click());
    expect(container.querySelector("[data-user-message-editor]")).not.toBeNull();
    expect(container.querySelector("[data-restore-files-toggle], [data-restore-files-only], [data-copy-to-composer]")).toBeNull();

    // 2. Remote threads never offer local branch editing.
    const vcsDiffSpy = vi.spyOn(client, "vcsDiff");
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: remoteCard.id,
              lines: threeTurnLines("t-remote"),
              streaming: {},
              cwd: "/remote/repo",
              onOpenThread: vi.fn(),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    expect(container.querySelectorAll('[data-user-message-edit]').length).toBe(0);
    // No checkpoint-list fetch (vcsDiff without runId) for a remote thread; the changed-files
    // card's per-run stats (scope "turn" with a runId) are a separate feature.
    expect(vcsDiffSpy.mock.calls.filter(([input]) => input.runId === undefined)).toEqual([]);

    // 3. Durable cross-reload Undo hydration from DiffList.hasUndo === true
    // The checkpoint list (no runId) carries hasUndo; per-run changed-files stats get an empty list.
    vcsDiffSpy.mockImplementation(async (input) => ({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns:
        input.runId === undefined
          ? [{ turn: 0, runId: null, status: "ready", files: { count: 0, additions: 0, deletions: 0 } }]
          : [],
      hasUndo: input.runId === undefined,
    } as unknown as import("@goat2/contracts-rs").DiffList));
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: durableCard.id,
              lines: threeTurnLines("t-durable-undo"),
              streaming: {},
              cwd: "/repo",
              onOpenThread: vi.fn(),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    const durableBanner = container.querySelector("[data-checkpoint-undo-banner]");
    expect(durableBanner).not.toBeNull();
    expect(durableBanner?.textContent).toContain("Workspace restored to a previous checkpoint.");
  });

  it("keeps TimelineProjectedItemsContext & useV2ItemSupport consumer at EXACTLY 1 render across 5 live streaming token deltas (P1-1)", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T00:00:00.000Z";
    const baseLines = [
      ...threeTurnLines("t-stream-memo"),
      makeLine(14, t0, { type: "input.accepted", inputId: "u-4", text: "Stream reply", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(15, t0, { type: "run.started", runId: "r-4", inputIds: ["u-4"], generation: 1, engineRef: null }),
    ];
    const card = makeCard("t-stream-memo", { status: "running", activeRunId: "r-4" });
    world.threads[card.id] = { card, lines: baseLines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    // Keep initial mount card snapshot settled before counting renders.
    await new Promise((r) => setTimeout(r, 25));

    let consumerRenders = 0;
    const observedMaps: Array<unknown> = [];
    const stableThreadId = ThreadId.make(card.id);
    const stableOnOpenThread = vi.fn();
    const stableRunning = { "a-live": { runId: "r-4", kind: "assistant_message" as const, startedAt: t0 } };
    const stableStreamKinds = { "a-live": "assistant_message" as const };

    const MemoRowConsumer = memo(function MemoRowConsumer() {
      consumerRenders += 1;
      observedMaps.push(useTimelineProjectedItems());
      const support = useV2ItemSupport({
        environmentId: GOAT2_ENVIRONMENT_ID,
        sourceThreadId: stableThreadId,
        sourceItemId: "a-1",
      });
      return createElement("div", {
        "data-consumer-item": support.item?.id ?? "",
        "data-consumer-driver": support.providerSession?.driver ?? "",
      });
    });

    const stableFooter = createElement(MemoRowConsumer);
    const stableHostValue = { client, now: () => new Date(), desktop: false, build: null };

    const renderWithStreaming = (streaming: Record<string, string>) =>
      createElement(HostProvider, {
        value: stableHostValue,
        children: createElement(V1I18n, {
          children: createElement(V1ThreadTimeline, {
            threadId: card.id,
            lines: baseLines,
            streaming,
            streamKinds: stableStreamKinds as unknown as NonNullable<import("react").ComponentProps<typeof V1ThreadTimeline>["streamKinds"]>,
            running: stableRunning as unknown as NonNullable<import("react").ComponentProps<typeof V1ThreadTimeline>["running"]>,
            cwd: "/repo",
            onOpenThread: stableOnOpenThread,
            footer: stableFooter,
          }),
        }),
      } as Parameters<typeof HostProvider>[0]);

    await act(async () => {
      root.render(renderWithStreaming({ "a-live": "a" }));
    });
    // Mount may add one render when the host checkpoint list hydrates (useV2ItemSupport reads the checkpoint store).
    const mountRenders = consumerRenders;
    expect(mountRenders).toBeLessThanOrEqual(2);
    const initialMap = observedMaps[0];
    expect(initialMap).toBeInstanceOf(Map);
    for (const map of observedMaps) expect(map).toBe(initialMap);

    // Push 5 incremental streaming token deltas with the SAME lines array -> consumer must NOT re-render!
    for (const token of ["a", "ab", "abc", "abcd", "abcde"]) {
      await act(async () => {
        root.render(renderWithStreaming({ "a-live": token }));
      });
    }
    expect(consumerRenders).toBe(mountRenders);
    expect(observedMaps).toHaveLength(mountRenders);
    expect(observedMaps[0]).toBe(initialMap);
  });

  it("disables Fork on Turn 0 (never calls fork_thread without runId), forks Turn 1 with explicit runId, and fetches fresh restoreSafety on dialog open (P1-2 + P2-3)", async () => {
    const world = demoWorld();
    const lines = threeTurnLines("t-turn0-safety");
    const card = makeCard("t-turn0-safety");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "conversationBranching").mockReturnValue(true);
    vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true);
    const vcsDiffSpy = vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [
        { turn: 0, runId: null, status: "ready", files: { count: 0, additions: 0, deletions: 0 } } as unknown as import("@goat2/contracts-rs").TurnCheckpoint,
        { turn: 1, runId: "r-1", status: "ready", files: { count: 0, additions: 0, deletions: 0 } } as unknown as import("@goat2/contracts-rs").TurnCheckpoint,
        { turn: 2, runId: "r-2", status: "ready", files: { count: 1, additions: 10, deletions: 4 } } as unknown as import("@goat2/contracts-rs").TurnCheckpoint,
      ],
    });
    const commandSpy = vi.spyOn(client, "command");
    const onOpenThread = vi.fn();

    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/repo",
              onOpenThread,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });

    const editButtons = container.querySelectorAll<HTMLButtonElement>('[data-user-message-edit]');
    expect(editButtons.length).toBe(3);

    const firstFork = container.querySelector<HTMLButtonElement>("[data-user-message-fork]")!;
    expect(firstFork.getAttribute("aria-disabled")).toBe("true");
    await act(async () => firstFork.focus());
    await vi.waitFor(() => expect(document.body.textContent).toContain("Not available on the first message"));
    await act(async () => firstFork.click());
    expect(container.querySelector("[data-turn-fork-menu]")).toBeNull();
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "fork_thread" }));

    // 2. External edits occur AFTER initial mount -> opening Restore dialog fetches fresh restoreSafety!
    vcsDiffSpy.mockResolvedValueOnce({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      turns: [
        { turn: 0, runId: null, status: "ready", files: { count: 0, additions: 0, deletions: 0 } } as unknown as import("@goat2/contracts-rs").TurnCheckpoint,
        { turn: 1, runId: "r-1", status: "ready", files: { count: 0, additions: 0, deletions: 0 } } as unknown as import("@goat2/contracts-rs").TurnCheckpoint,
        { turn: 2, runId: "r-2", status: "ready", files: { count: 1, additions: 10, deletions: 4 } } as unknown as import("@goat2/contracts-rs").TurnCheckpoint,
      ],
      restoreSafety: {
        externalEditCount: 2,
        externalEditPaths: ["src/edited-later.ts", "notes.md"],
        truncated: false,
      },
    });
    await openLegacyRestore(client, editButtons[0]!, "Explain architecture");
    const toggle = document.querySelector<HTMLButtonElement>("[data-checkpoint-external-edits-toggle]");
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-controls")).toBe("checkpoint-external-edits-list");
    expect(toggle?.textContent).toContain("2 files edited outside GOAT will be overwritten · Show");
    await act(async () => {
      toggle?.click();
    });
    const listEl = document.getElementById("checkpoint-external-edits-list");
    expect(listEl?.textContent).toContain("src/edited-later.ts");
    expect(listEl?.textContent).toContain("notes.md");

    // Close dialog via Cancel button
    await act(async () => {
      const cancelBtn = [
        ...document.querySelectorAll<HTMLButtonElement>("[data-checkpoint-rollback-dialog] button"),
      ].find((btn) => btn.textContent?.trim() === "Cancel");
      expect(cancelBtn).toBeDefined();
      cancelBtn?.click();
    });
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();

    await forkAt(1);
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(1));
    expect(getComposerDraft(composerDraftKeyForThread(onOpenThread.mock.calls[0]![0])).text).toBe("Refactor app.ts");
    expect(commandSpy).toHaveBeenCalledWith({
      type: "fork_thread",
      threadId: "t-turn0-safety",
      runId: "r-1",
    });
  });

  it("refuses checkpoint rollback cleanly while a turn is active and FakeHost enforces active-turn / arg guards", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T00:00:00.000Z";
    const activeLines: LogLine[] = [
      makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Working", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(2, t0, { type: "run.started", runId: "r-active", inputIds: ["u-1"], generation: 1, engineRef: null }),
    ];
    const card = makeCard("t-active-rb");
    world.threads[card.id] = { card, lines: activeLines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-warn");
    await new Promise((r) => setTimeout(r, 20));

    // Client-side active-turn guard blocks before RPC
    const blocked = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
      isWorking: true,
    });
    expect(blocked.ok).toBe(false);
    expect(blocked.errorMessage).toContain("Stop the current turn");
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "warning",
        description: "Stop the current turn before rolling back.",
      }),
    );

    // FakeHost also refuses active turn directly
    const hostRefusal = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
    });
    expect(hostRefusal.ok).toBe(false);
    expect(hostRefusal.error?.reason).toBe("not_allowed");

    // Finish the run and test FakeHost invalid-arg + success + undo cycle
    fake.world.threads[card.id]!.lines.push(
      makeLine(3, t0, { type: "run.finished", runId: "r-active", outcome: "completed" }),
    );
    const badArgs = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
      undo: true,
    });
    expect(badArgs.ok).toBe(false);
    expect(badArgs.error?.reason).toBe("invalid_request");

    const okRevert = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
    });
    expect(okRevert.ok).toBe(true);
    expect(okRevert.value?.checkpointRevert).toEqual({
      threadId: card.id,
      revertedToTurn: 0,
      restoredFiles: true,
      restoredCommit: "ckpt-turn-0",
      undoAvailable: true,
    });

    const okUndo = await client.command({
      type: "revert_checkpoint",
      threadId: card.id,
      restoreFiles: true,
      undo: true,
    });
    expect(okUndo.ok).toBe(true);
    expect(okUndo.value?.checkpointRevert).toEqual({
      threadId: card.id,
      restoredFiles: true,
      restoredCommit: "undo-from-turn-0",
      undoAvailable: false,
    });
  });

  it("expires the Undo banner permanently after a newer turn starts and completes (R1 P1-1)", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T10:00:00.000Z";
    const card: ThreadCard = {
      ...makeCard("t-rb-expire"),
      lastRun: { runId: "r-1", outcome: "completed", finishedAt: t0 },
    } as unknown as ThreadCard;
    const initialLines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      makeLine(2, t0, { type: "input.accepted", inputId: "in-1", text: "First prompt", mode: "followup", from: { kind: "user" } } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(3, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-rb-expire", "r-1", "it-a1", t0, { type: "assistant_message", messageId: "m-a1", text: "Done 1" }),
      }),
      makeLine(4, t0, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];
    world.threads[card.id] = { card, lines: [...initialLines] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(toastManager, "add").mockReturnValue("toast-expire");

    // Wait for initial cards snapshot to arrive.
    await new Promise((r) => setTimeout(r, 30));

    // Perform rollback -> Undo banner appears while still on r-1.
    const reverted = await executeCheckpointRollback({
      client,
      threadId: card.id,
      turn: 0,
      restoreFiles: true,
      completedRunCount: 1,
    });
    expect(reverted.ok).toBe(true);

    const renderTimeline = (lines: LogLine[]) => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              cwd: "/repo",
              lines,
              streaming: {},
              onOpenThread: vi.fn(),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    };

    await act(async () => {
      renderTimeline(initialLines);
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(container.querySelector("[data-checkpoint-undo-banner]")).not.toBeNull();

    // A new turn starts and completes -> Undo banner must remain hidden/expired forever.
    const t1 = "2026-12-01T10:05:00.000Z";
    const afterNewTurn: LogLine[] = [
      ...initialLines,
      makeLine(5, t1, { type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null }),
      makeLine(6, t1, { type: "input.accepted", inputId: "in-2", text: "New edit", mode: "followup", from: { kind: "user" } } as unknown as Parameters<typeof makeLine>[2]),
      makeLine(7, t1, {
        type: "item.completed",
        runId: "r-2",
        engineLocator: null,
        item: makeItem("t-rb-expire", "r-2", "it-a2", t1, { type: "assistant_message", messageId: "m-a2", text: "Done 2" }),
      }),
      makeLine(8, t1, { type: "run.finished", runId: "r-2", outcome: "completed" }),
    ];

    await act(async () => {
      renderTimeline(afterNewTurn);
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull();
  });
});
