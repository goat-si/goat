// @vitest-environment jsdom
import { act, createElement, memo, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import type { ThreadCard, TurnCheckpoint } from "@goat2/contracts-rs";
import { DeferredCheckpointRollbackDialog, DeferredTurnForkMenu, DeferredUserMessageInlineEditor } from "./deferredRewindBranchDialog.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { deriveRevertTurnCountByUserMessageId } from "../sessionRevert.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { executeCheckpointRollback, useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import { V1I18n } from "../i18n.tsx";
import { projectGoat2Lines } from "./projectThread.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";
import { useV2ItemSupport } from "../state/v2ItemSupport.ts";
import { __resetComposerDraftStoreForTests, composerDraftKeyForThread, getComposerDraft } from "../composer/composerDraftStore.ts";
import { useTimelineProjectedItems } from "./threadContext.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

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
      props.data.map((item, index) => h(Fragment, { key: props.keyExtractor ? props.keyExtractor(item, index) : String(index) }, props.renderItem({ item, index }))),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null,
    );
  },
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {}, addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList;
}

const ZERO_FILES = { count: 0, additions: 0, deletions: 0 };
const makeCard = (id: string, overrides: Partial<ThreadCard> = {}): ThreadCard =>
  ({ ...Object.values(demoWorld().threads)[0]!.card, id, kind: "user", projectId: "proj-1", sideChatOf: undefined, ...overrides }) as unknown as ThreadCard;

const makeTurn = (seq: number, threadId: string, n: number, prompt: string, reply: string, tsStart: string, tsEnd: string, extra: LogLine[] = []): LogLine[] => {
  const runId = `r-${n}`;
  const inputId = `u-${n}`;
  return [
    makeLine(seq, tsStart, { type: "input.accepted", inputId, text: prompt, from: { kind: "user" }, mode: "followup" } as never),
    makeLine(seq + 1, tsStart, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
    ...extra,
    makeLine(seq + 2 + extra.length, tsEnd, {
      type: "item.completed",
      runId,
      engineLocator: null,
      item: makeItem(threadId, runId, `a-${n}`, tsEnd, { type: "assistant_message", messageId: `a-${n}`, text: reply, streaming: false }),
    }),
    makeLine(seq + 3 + extra.length, tsEnd, { type: "run.finished", runId, outcome: "completed" }),
  ];
};

const threeTurnLines = (threadId: string): LogLine[] => {
  const ts = (s: number) => `2026-12-01T00:00:${String(s).padStart(2, "0")}.000Z`;
  return [
    ...makeTurn(1, threadId, 1, "Explain architecture", "Architecture overview.", ts(0), ts(5)),
    ...makeTurn(5, threadId, 2, "Refactor app.ts", "Refactored app.ts.", ts(10), ts(15), [
      makeLine(7, ts(10), { type: "item.completed", runId: "r-2", engineLocator: null, item: makeItem(threadId, "r-2", "fc-2", ts(10), { type: "file_change", fileName: "/repo/src/app.ts", additions: 10, deletions: 4 }) }),
    ]),
    ...makeTurn(10, threadId, 3, "Add helper", "Added helper.", ts(20), ts(25)),
  ];
};

const makeHostTurn = (turn: number, runId: string | null, capturedAt = "2026-12-01T00:00:00.000Z", files = ZERO_FILES) =>
  ({ turn, runId, status: "ready" as const, capturedAt, files });

const defaultTurns = () => [
  makeHostTurn(0, null, "2026-12-01T00:00:00.000Z"),
  makeHostTurn(1, "r-1", "2026-12-01T00:00:05.000Z"),
  makeHostTurn(2, "r-2", "2026-12-01T00:00:15.000Z", { count: 1, additions: 10, deletions: 4 }),
  makeHostTurn(3, "r-3", "2026-12-01T00:00:25.000Z"),
];

function createHost(threads: Array<{ id: string; lines: LogLine[]; card?: Partial<ThreadCard> }>) {
  const world = demoWorld();
  const cards: Record<string, ThreadCard> = {};
  for (const t of threads) {
    const card = makeCard(t.id, t.card);
    cards[t.id] = card;
    world.threads[card.id] = { card, lines: t.lines };
  }
  const fake = new FakeHost(world, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  return { world, cards, fake, client };
}

describe("Checkpoint Rollback UI, Undo safety & FakeHost", () => {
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
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) { return Number.parseFloat(this.style.height) || 600; });
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) { return Number.parseFloat(this.style.height) || 60; });
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(600);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const height = Number.parseFloat(this.style.height) || 60;
      return { width: 600, height, top: 0, left: 0, bottom: height, right: 600, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
    });
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
    useCheckpointRollbackStore.getState().resetForTests();
    vi.restoreAllMocks();
  });

  const enableBranching = (client: HostClient) => {
    vi.spyOn(client, "conversationBranching").mockReturnValue(true);
    vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true);
  };

  function renderTimeline(client: HostClient, threadId: string, lines: LogLine[], extra: Partial<ComponentProps<typeof V1ThreadTimeline>> = {}) {
    root.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(V1I18n, {
          children: createElement(V1ThreadTimeline, { threadId, lines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn(), ...extra }),
        }),
      } as Parameters<typeof HostProvider>[0]),
    );
  }

  async function forkAt(index: number) {
    const fork = container.querySelectorAll<HTMLButtonElement>("[data-user-message-fork]")[index]!;
    expect(fork.getAttribute("aria-label")).toBe("Fork");
    expect(fork.getAttribute("aria-disabled")).toBeNull();
    await act(async () => fork.click());
    const same = container.querySelector<HTMLButtonElement>('[data-turn-fork-option="same"]');
    expect(same).not.toBeNull();
    await act(async () => same!.click());
  }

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

  it("maps every user message to its exact prior checkpoint turn (0, 1, 2) even when Turn 1 had no file edits", () => {
    const projected = projectGoat2Lines("t-map", threeTurnLines("t-map"));
    const summaries = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo", defaultTurns());
    expect(summaries.map((s) => ({ runId: s.runId, turn: s.checkpointTurnCount, files: s.files.length }))).toEqual([
      { runId: "r-1", turn: 1, files: 0 },
      { runId: "r-2", turn: 2, files: 1 },
      { runId: "r-3", turn: 3, files: 0 },
    ]);
    const map = deriveRevertTurnCountByUserMessageId({
      timelineEntries: deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] }),
      checkpoints: toTimelineTurnDiffSummaries(summaries),
      threadStartCheckpointAvailable: true,
    });
    expect([map.get("u-1" as never), map.get("u-2" as never), map.get("u-3" as never)]).toEqual([0, 1, 2]);
  });

  it("forks with the prompt or restores files with an external-edit warning and one Undo strip, without a duplicate toast", async () => {
    const lines = threeTurnLines("t-rb-ui");
    const { client } = createHost([{ id: "t-rb-ui", lines }]);
    enableBranching(client);
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 1, additions: 10, deletions: 4 },
      turns: defaultTurns(),
      restoreSafety: { externalEditCount: 3, externalEditPaths: ["src/local.ts", "README.md"], truncated: true },
    });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-rb");
    const onSetComposerDraft = vi.fn();
    const onOpenTurnDiff = vi.fn();
    const onOpenThread = vi.fn();

    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-rb-ui"]).toBeDefined());
    await act(async () => { renderTimeline(client, "t-rb-ui", lines, { onOpenThread, onOpenTurnDiff, onSetComposerDraft }); });

    const editButtons = container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]");
    expect(editButtons.length).toBe(3);

    await forkAt(2);
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(1));
    expect(commandSpy).toHaveBeenCalledWith({ type: "fork_thread", threadId: "t-rb-ui", runId: "r-2" });
    expect(getComposerDraft(composerDraftKeyForThread(onOpenThread.mock.calls[0]?.[0] as string)).text).toBe("Add helper");

    await openLegacyRestore(client, editButtons[2]!, "Add helper");
    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog?.textContent).toContain("Roll back workspace to Turn 2");
    expect(dialog?.textContent).toContain("safety snapshot");
    expect(dialog?.textContent).toContain("conversation history is kept");

    await vi.waitFor(() => expect(document.querySelector("[data-checkpoint-external-edits-toggle]")).not.toBeNull());
    const safetyToggle = document.querySelector<HTMLButtonElement>("[data-checkpoint-external-edits-toggle]")!;
    expect(safetyToggle.getAttribute("aria-expanded")).toBe("false");
    expect(safetyToggle.textContent).toContain("3 files edited outside GOAT will be overwritten · Show");
    expect(document.querySelector("[data-checkpoint-external-edits-list]")).toBeNull();

    await act(async () => { safetyToggle.click(); });
    expect(safetyToggle.getAttribute("aria-expanded")).toBe("true");
    expect(safetyToggle.textContent).toContain("Hide");
    const safetyList = document.querySelector("[data-checkpoint-external-edits-list]");
    expect(safetyList?.textContent).toContain("src/local.ts");
    expect(safetyList?.textContent).toContain("README.md");
    expect(safetyList?.textContent).toContain("+1 more");

    vi.mocked(client.checkpointRestorePlan).mockReturnValue(true);
    const inspectBtn = document.querySelector<HTMLButtonElement>("[data-checkpoint-inspect-diff]")!;
    expect(inspectBtn).not.toBeNull();
    await act(async () => { inspectBtn.click(); });
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-2", undefined);
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();

    await act(async () => editButtons[2]!.click());
    expect(container.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea")?.value).toBe("Add helper");
    await act(async () => container.querySelector<HTMLButtonElement>("[data-user-message-cancel]")!.click());
    expect(container.querySelector("[data-user-message-editor]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));

    await openLegacyRestore(client, editButtons[2]!, "Add helper");
    const confirmBtn = document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")!;
    expect(useCheckpointRollbackStore.getState().diffEpochByThread["t-rb-ui"] ?? 0).toBe(0);
    await act(async () => {
      confirmBtn.click();
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().diffEpochByThread["t-rb-ui"]).toBe(1));
    });

    expect(commandSpy).toHaveBeenCalledWith({ type: "revert_checkpoint", threadId: "t-rb-ui", turn: 2, restoreFiles: true });
    expect(onSetComposerDraft).not.toHaveBeenCalled();
    expect(container.querySelectorAll("[data-checkpoint-undo-banner]")).toHaveLength(1);
    expect(toastSpy).not.toHaveBeenCalledWith(expect.objectContaining({ title: expect.stringContaining("Workspace restored") }));

    const undoBtn = container.querySelector<HTMLButtonElement>("[data-checkpoint-undo-action]")!;
    expect(undoBtn).not.toBeNull();
    await act(async () => {
      undoBtn.click();
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().diffEpochByThread["t-rb-ui"]).toBe(2));
    });

    const undoCall = commandSpy.mock.calls.map((c) => c[0]).find((body) => body.type === "revert_checkpoint" && "undo" in body && body.undo === true);
    expect(undoCall).toEqual({ type: "revert_checkpoint", threadId: "t-rb-ui", restoreFiles: true, undo: true });
    expect("turn" in (undoCall ?? {})).toBe(false);
    expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull();
  });

  it("hides rollback controls for non-git folders and remote threads, and hydrates durable Undo from DiffList.hasUndo", async () => {
    const nonGitLines = threeTurnLines("t-nongit");
    const { client } = createHost([
      { id: "t-nongit", lines: nonGitLines },
      { id: "t-remote", lines: threeTurnLines("t-remote"), card: { machine: { nodeId: "node-remote", name: "Remote Mac" } } },
      { id: "t-durable-undo", lines: threeTurnLines("t-durable-undo") },
    ]);
    enableBranching(client);

    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-nongit"]).toBeDefined());
    await act(async () => { renderTimeline(client, "t-nongit", nonGitLines, { cwd: "/plain-folder" }); });
    const edits = container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]");
    expect(edits).toHaveLength(3);
    await act(async () => edits[0]!.click());
    expect(container.querySelector("[data-user-message-editor]")).not.toBeNull();
    expect(container.querySelector("[data-restore-files-toggle], [data-restore-files-only], [data-copy-to-composer]")).toBeNull();

    const vcsDiffSpy = vi.spyOn(client, "vcsDiff");
    await act(async () => { renderTimeline(client, "t-remote", threeTurnLines("t-remote"), { cwd: "/remote/repo" }); });
    expect(container.querySelectorAll("[data-user-message-edit]").length).toBe(0);
    expect(vcsDiffSpy.mock.calls.filter(([input]) => input.runId === undefined)).toEqual([]);

    vcsDiffSpy.mockImplementation(async (input) => ({
      scope: "turn",
      state: "ready",
      files: [],
      totals: ZERO_FILES,
      turns: input.runId === undefined ? [{ turn: 0, runId: null, status: "ready", files: ZERO_FILES }] : [],
      hasUndo: input.runId === undefined,
    }) as unknown as import("@goat2/contracts-rs").DiffList);
    await act(async () => { renderTimeline(client, "t-durable-undo", threeTurnLines("t-durable-undo")); });
    const durableBanner = container.querySelector("[data-checkpoint-undo-banner]");
    expect(durableBanner?.textContent).toContain("Workspace restored to a previous checkpoint.");
  });

  it("keeps TimelineProjectedItemsContext & useV2ItemSupport consumer at EXACTLY 1 render across 5 live streaming token deltas (P1-1)", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const baseLines = [
      ...threeTurnLines("t-stream-memo"),
      makeLine(14, t0, { type: "input.accepted", inputId: "u-4", text: "Stream reply", from: { kind: "user" }, mode: "steer" } as never),
      makeLine(15, t0, { type: "run.started", runId: "r-4", inputIds: ["u-4"], generation: 1, engineRef: null }),
    ];
    const { client } = createHost([{ id: "t-stream-memo", lines: baseLines, card: { status: "running", activeRunId: "r-4" } }]);
    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-stream-memo"]).toBeDefined());

    let consumerRenders = 0;
    const observedMaps: Array<unknown> = [];
    const stableThreadId = ThreadId.make("t-stream-memo");
    const stableOnOpenThread = vi.fn();
    const stableRunning = { "a-live": { runId: "r-4", kind: "assistant_message" as const, startedAt: t0 } };
    const stableStreamKinds = { "a-live": "assistant_message" as const };
    const MemoRowConsumer = memo(function MemoRowConsumer() {
      consumerRenders += 1;
      observedMaps.push(useTimelineProjectedItems());
      const support = useV2ItemSupport({ environmentId: GOAT2_ENVIRONMENT_ID, sourceThreadId: stableThreadId, sourceItemId: "a-1" });
      return createElement("div", { "data-consumer-item": support.item?.id ?? "", "data-consumer-driver": support.providerSession?.driver ?? "" });
    });
    const stableFooter = createElement(MemoRowConsumer);
    const stableHostValue = { client, now: () => new Date(), desktop: false, build: null };
    const renderWithStreaming = (streaming: Record<string, string>) =>
      createElement(HostProvider, {
        value: stableHostValue,
        children: createElement(V1I18n, {
          children: createElement(V1ThreadTimeline, {
            threadId: "t-stream-memo",
            lines: baseLines,
            streaming,
            streamKinds: stableStreamKinds as unknown as NonNullable<ComponentProps<typeof V1ThreadTimeline>["streamKinds"]>,
            running: stableRunning as unknown as NonNullable<ComponentProps<typeof V1ThreadTimeline>["running"]>,
            cwd: "/repo",
            onOpenThread: stableOnOpenThread,
            footer: stableFooter,
          }),
        }),
      } as Parameters<typeof HostProvider>[0]);

    await act(async () => { root.render(renderWithStreaming({ "a-live": "a" })); });
    const mountRenders = consumerRenders;
    expect(mountRenders).toBeLessThanOrEqual(2);
    const initialMap = observedMaps[0];
    expect(initialMap).toBeInstanceOf(Map);
    for (const map of observedMaps) expect(map).toBe(initialMap);

    for (const token of ["a", "ab", "abc", "abcd", "abcde"]) {
      await act(async () => { root.render(renderWithStreaming({ "a-live": token })); });
    }
    expect(consumerRenders).toBe(mountRenders);
    expect(observedMaps).toHaveLength(mountRenders);
    expect(observedMaps[0]).toBe(initialMap);
  });

  it("disables Fork on Turn 0 (never calls fork_thread without runId), forks Turn 1 with explicit runId, and fetches fresh restoreSafety on dialog open (P1-2 + P2-3)", async () => {
    const lines = threeTurnLines("t-turn0-safety");
    const { client } = createHost([{ id: "t-turn0-safety", lines }]);
    enableBranching(client);
    const turns = defaultTurns().slice(0, 3) as unknown as TurnCheckpoint[];
    const vcsDiffSpy = vi.spyOn(client, "vcsDiff").mockResolvedValue({ scope: "turn", state: "ready", files: [], totals: ZERO_FILES, turns });
    const commandSpy = vi.spyOn(client, "command");
    const onOpenThread = vi.fn();

    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-turn0-safety"]).toBeDefined());
    await act(async () => { renderTimeline(client, "t-turn0-safety", lines, { onOpenThread }); });

    const editButtons = container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]");
    expect(editButtons.length).toBe(3);

    const firstFork = container.querySelector<HTMLButtonElement>("[data-user-message-fork]")!;
    expect(firstFork.getAttribute("aria-disabled")).toBe("true");
    await act(async () => firstFork.focus());
    await vi.waitFor(() => expect(document.body.textContent).toContain("Not available on the first message"));
    await act(async () => firstFork.click());
    expect(container.querySelector("[data-turn-fork-menu]")).toBeNull();
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "fork_thread" }));

    vcsDiffSpy.mockResolvedValueOnce({
      scope: "turn",
      state: "ready",
      files: [],
      totals: ZERO_FILES,
      turns,
      restoreSafety: { externalEditCount: 2, externalEditPaths: ["src/edited-later.ts", "notes.md"], truncated: false },
    });
    await openLegacyRestore(client, editButtons[0]!, "Explain architecture");
    const toggle = document.querySelector<HTMLButtonElement>("[data-checkpoint-external-edits-toggle]")!;
    expect(toggle.getAttribute("aria-controls")).toBe("checkpoint-external-edits-list");
    expect(toggle.textContent).toContain("2 files edited outside GOAT will be overwritten · Show");
    await act(async () => { toggle.click(); });
    const listEl = document.getElementById("checkpoint-external-edits-list");
    expect(listEl?.textContent).toContain("src/edited-later.ts");
    expect(listEl?.textContent).toContain("notes.md");

    await act(async () => {
      const cancelBtn = [...document.querySelectorAll<HTMLButtonElement>("[data-checkpoint-rollback-dialog] button")].find((btn) => btn.textContent?.trim() === "Cancel");
      expect(cancelBtn).toBeDefined();
      cancelBtn?.click();
    });
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();

    await forkAt(1);
    await vi.waitFor(() => expect(onOpenThread).toHaveBeenCalledTimes(1));
    expect(getComposerDraft(composerDraftKeyForThread(onOpenThread.mock.calls[0]![0])).text).toBe("Refactor app.ts");
    expect(commandSpy).toHaveBeenCalledWith({ type: "fork_thread", threadId: "t-turn0-safety", runId: "r-1" });
  });

  it("refuses checkpoint rollback cleanly while a turn is active and FakeHost enforces active-turn / arg guards", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const activeLines: LogLine[] = [
      makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Working", from: { kind: "user" }, mode: "steer" } as never),
      makeLine(2, t0, { type: "run.started", runId: "r-active", inputIds: ["u-1"], generation: 1, engineRef: null }),
    ];
    const { fake, client } = createHost([{ id: "t-active-rb", lines: activeLines }]);
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-warn");
    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-active-rb"]).toBeDefined());

    const blocked = await executeCheckpointRollback({ client, threadId: "t-active-rb", turn: 0, restoreFiles: true, isWorking: true });
    expect(blocked.ok).toBe(false);
    expect(blocked.errorMessage).toContain("Stop the current turn");
    expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "warning", description: "Stop the current turn before rolling back." }));

    const hostRefusal = await client.command({ type: "revert_checkpoint", threadId: "t-active-rb", turn: 0, restoreFiles: true });
    expect(hostRefusal.ok).toBe(false);
    expect(hostRefusal.error?.reason).toBe("not_allowed");

    fake.world.threads["t-active-rb"]!.lines.push(makeLine(3, t0, { type: "run.finished", runId: "r-active", outcome: "completed" }));
    const badArgs = await client.command({ type: "revert_checkpoint", threadId: "t-active-rb", turn: 0, restoreFiles: true, undo: true });
    expect(badArgs.ok).toBe(false);
    expect(badArgs.error?.reason).toBe("invalid_request");

    const okRevert = await client.command({ type: "revert_checkpoint", threadId: "t-active-rb", turn: 0, restoreFiles: true });
    expect(okRevert.ok).toBe(true);
    expect(okRevert.value?.checkpointRevert).toEqual({
      threadId: "t-active-rb",
      revertedToTurn: 0,
      restoredFiles: true,
      restoredCommit: "ckpt-turn-0",
      undoAvailable: true,
    });

    const okUndo = await client.command({ type: "revert_checkpoint", threadId: "t-active-rb", restoreFiles: true, undo: true });
    expect(okUndo.ok).toBe(true);
    expect(okUndo.value?.checkpointRevert).toEqual({
      threadId: "t-active-rb",
      restoredFiles: true,
      restoredCommit: "undo-from-turn-0",
      undoAvailable: false,
    });
  });

  it("expires the Undo banner permanently after a newer turn starts and completes (R1 P1-1)", async () => {
    const t0 = "2026-12-01T10:00:00.000Z";
    const t1 = "2026-12-01T10:05:00.000Z";
    const initialLines = makeTurn(1, "t-rb-expire", 1, "First prompt", "Done 1", t0, t0);
    const { client } = createHost([
      { id: "t-rb-expire", lines: [...initialLines], card: { lastRun: { runId: "r-1", outcome: "completed", finishedAt: t0 } } as Partial<ThreadCard> },
    ]);
    vi.spyOn(toastManager, "add").mockReturnValue("toast-expire");
    await vi.waitFor(() => expect(client.getSnapshot().state.cards["t-rb-expire"]).toBeDefined());

    expect((await executeCheckpointRollback({ client, threadId: "t-rb-expire", turn: 0, restoreFiles: true, completedRunCount: 1 })).ok).toBe(true);

    await act(async () => { renderTimeline(client, "t-rb-expire", initialLines); });
    await vi.waitFor(() => expect(container.querySelector("[data-checkpoint-undo-banner]")).not.toBeNull());

    const afterNewTurn = [...initialLines, ...makeTurn(5, "t-rb-expire", 2, "New edit", "Done 2", t1, t1)];
    await act(async () => { renderTimeline(client, "t-rb-expire", afterNewTurn); });
    await vi.waitFor(() => expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull());
  });
});
