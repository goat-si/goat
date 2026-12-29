// @vitest-environment jsdom
import { act, createElement, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { DeferredCheckpointRollbackDialog, DeferredUserMessageInlineEditor } from "./deferredRewindBranchDialog.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { toastManager } from "../components/ui/toast.tsx";
import {
  executeCheckpointRollback,
  resolveCheckpointItemRollbackTarget,
  useCheckpointRollbackStore,
  useCheckpointRetry,
} from "../state/checkpointRollback.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { V1I18n } from "../i18n.tsx";
import { projectGoat2Lines } from "./projectThread.ts";
import { __resetComposerDraftStoreForTests } from "../composer/composerDraftStore.ts";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";
import { V2ItemInspector } from "../components/chat/V2ItemInspector.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineCheckpointPendingContext, TimelineProjectedItemsContext, TimelineThreadContext } from "./threadContext.ts";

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

const checkpointLine = (seq: number, threadId: string, runId: string, itemId: string, checkpointId: string, scopeId: string, ts: string, additions = 1, deletions = 0): LogLine =>
  makeLine(seq, ts, {
    type: "item.completed",
    runId,
    engineLocator: null,
    item: makeItem(threadId, runId, itemId, ts, {
      type: "checkpoint",
      checkpointId,
      scopeId,
      status: "completed",
      files: [{ path: "src/app.ts", kind: "modified", additions, deletions }],
    }),
  });

const makeHostTurn = (turn: number, runId: string | null, capturedAt: string, files = ZERO_FILES) =>
  ({ turn, runId, status: "ready" as const, capturedAt, files });

function createHost(threadId: string, lines: LogLine[], overrides: Partial<ThreadCard> = {}) {
  const world = demoWorld();
  const card = makeCard(threadId, overrides);
  world.threads[card.id] = { card, lines };
  const fake = new FakeHost(world, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  return { world, card, fake, client };
}

describe("Checkpoint Rollback guards (ordinal, tail window, non-git, unresolved, load errors)", () => {
  beforeAll(async () => {
    await Promise.all([DeferredUserMessageInlineEditor.preload(), DeferredCheckpointRollbackDialog.preload()]);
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

  const hostValue = (client: HostClient) => ({ client, now: () => new Date(), desktop: false, build: null });
  const enableEditor = (client: HostClient) => {
    vi.spyOn(client, "conversationBranching").mockReturnValue(true);
    return vi.spyOn(client, "checkpointRestorePlan").mockReturnValue(true);
  };

  function renderTimeline(client: HostClient, threadId: string, lines: LogLine[], extra: Partial<ComponentProps<typeof V1ThreadTimeline>> = {}) {
    root.render(
      createElement(HostProvider, {
        value: hostValue(client),
        children: createElement(V1I18n, {
          children: createElement(V1ThreadTimeline, { threadId, lines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn(), ...extra }),
        }),
      } as Parameters<typeof HostProvider>[0]),
    );
  }

  function renderInspector(
    client: HostClient,
    threadId: string,
    ckptItem: ReturnType<typeof projectGoat2Lines>["visibleTurnItems"][number],
    opts: {
      pending?: "error";
      onRollbackCheckpoint?: Parameters<typeof V2ItemInspector>[0]["onRollbackCheckpoint"];
      onImageExpand?: Parameters<typeof V2ItemInspector>[0]["onImageExpand"];
    } = {},
  ) {
    const map = new Map([[ckptItem.sourceItemId, ckptItem]]);
    const inspector = createElement(V2ItemInspector, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      projectedItem: ckptItem,
      onOpenThread: vi.fn(),
      onRollbackCheckpoint: opts.onRollbackCheckpoint ?? vi.fn(),
      ...(opts.onImageExpand ? { onImageExpand: opts.onImageExpand } : {}),
    });
    const inner = opts.pending
      ? createElement(TimelineCheckpointPendingContext.Provider, { value: opts.pending, children: inspector })
      : inspector;
    root.render(
      createElement(HostProvider, {
        value: hostValue(client),
        children: createElement(TimelineThreadContext.Provider, {
          value: threadId,
          children: createElement(TimelineProjectedItemsContext.Provider, { value: map, children: inner }),
        }),
      } as Parameters<typeof HostProvider>[0]),
    );
  }

  const findRollbackButton = () => [...container.querySelectorAll("button")].find((b) => b.textContent?.includes("Roll back"));

  async function editMessage(index: number, prompt: string) {
    const edit = container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]")[index]!;
    expect(edit.disabled).toBe(false);
    await act(async () => edit.click());
    expect(container.querySelector<HTMLTextAreaElement>("[data-user-message-editor] textarea")?.value).toBe(prompt);
  }

  function expectTextOnly(status: "checking" | "error" | null) {
    const editor = container.querySelector("[data-user-message-editor]")!;
    expect(editor.querySelector("[data-user-message-editor-checkpoints]")?.getAttribute("data-user-message-editor-checkpoints") ?? null).toBe(status);
    expect(editor.querySelector("[data-restore-files-toggle], [data-restore-files-only]")).toBeNull();
    expect(editor.querySelector<HTMLButtonElement>("[data-user-message-resend]")?.disabled).toBe(false);
  }

  async function cancelEdit() {
    await act(async () => container.querySelector<HTMLButtonElement>("[data-user-message-cancel]")!.click());
  }

  function setupUnresolvedCheckpoint() {
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines = [checkpointLine(1, "t-unresolved-ckpt", "r-unmapped", "ckpt-unmapped-item", "ckpt-unmapped", "scope-1", t0)];
    const { card, client } = createHost("t-unresolved-ckpt", lines);
    useCheckpointRollbackStore.getState().setThreadCheckpoints(card.id, {
      isGitRepo: true,
      turns: [makeHostTurn(1, "r-other", t0)],
    });
    const ckptItem = projectGoat2Lines(card.id, lines).visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    return { card, client, ckptItem: ckptItem! };
  }

  it("refuses checkpoint rollback without guessing item.ordinal when runId is absent from host checkpoints and turn diffs (F1)", async () => {
    const t0 = "2026-12-01T12:00:00.000Z";
    const lines = [checkpointLine(1, "t-rb-unmapped", "r-unmapped", "ckpt-unmapped-1", "ckpt-unmapped", "scope-unmapped", t0, 2, 1)];
    const { card, client } = createHost("t-rb-unmapped", lines);
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-unmapped");

    const projected = projectGoat2Thread({ threadId: card.id, lines, streaming: {} });
    const unresolved = resolveCheckpointItemRollbackTarget({
      checkpointId: "ckpt-unmapped",
      visibleTurnItems: projected.visibleTurnItems,
      hostCheckpoints: [{ runId: "r-other", turn: 3 }],
      turnDiffSummaries: [{ runId: "r-other", checkpointTurnCount: 3 }],
    });
    expect(unresolved.turn).toBeNull();
    expect(unresolved.runId).toBe("r-unmapped");
    expect(unresolved.filesSummary).toEqual({ count: 1, additions: 2, deletions: 1 });

    expect(
      resolveCheckpointItemRollbackTarget({
        checkpointId: "ckpt-unmapped",
        visibleTurnItems: projected.visibleTurnItems,
        hostCheckpoints: [{ runId: "r-unmapped", turn: 4 }],
        turnDiffSummaries: [],
      }).turn,
    ).toBe(4);

    const refused = await executeCheckpointRollback({
      client,
      threadId: card.id,
      ...(unresolved.turn !== null ? { turn: unresolved.turn } : {}),
      restoreFiles: true,
    });
    expect(refused.ok).toBe(false);
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not roll back checkpoint",
        description: "The target turn for this checkpoint could not be identified.",
      }),
    );
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));
  });

  it("never resolves a >10-turn tail window Turn 41 to Turn 1 before vcsDiff loads, and resolves strictly to Turn 41 once loaded", async () => {
    const lines: LogLine[] = [];
    for (let turn = 41; turn <= 52; turn += 1) {
      const ts = `2026-12-01T00:${String(turn - 41).padStart(2, "0")}:00.000Z`;
      lines.push(...makeTurn((turn - 41) * 4 + 1, "t-tail-rb", turn, `Prompt ${turn}`, `Reply ${turn}`, ts, ts));
    }
    const { card, client } = createHost("t-tail-rb", lines);
    enableEditor(client);
    let resolveVcsDiff: ((value: Awaited<ReturnType<HostClient["vcsDiff"]>>) => void) | null = null;
    vi.spyOn(client, "vcsDiff").mockImplementation(() => new Promise((resolve) => { resolveVcsDiff = resolve; }));
    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());

    vi.useFakeTimers();
    try {
      await act(async () => {
        renderTimeline(client, card.id, lines, { history: { hasOlder: true, loading: false, onLoadOlder: vi.fn() } });
        await vi.advanceTimersByTimeAsync(30);
      });

      expect(container.querySelectorAll("[data-user-message-edit]")).toHaveLength(12);
      await editMessage(1, "Prompt 42");
      expectTextOnly(null);
      await act(async () => { await vi.advanceTimersByTimeAsync(350); });
      expectTextOnly("checking");
      await cancelEdit();

      await act(async () => {
        resolveVcsDiff?.({
          scope: "turn",
          state: "ready",
          files: [],
          totals: ZERO_FILES,
          turns: [
            makeHostTurn(0, null, "2026-12-01T00:00:00.000Z"),
            ...Array.from({ length: 12 }, (_, idx) => makeHostTurn(41 + idx, `r-${41 + idx}`, `2026-12-01T00:${String(idx).padStart(2, "0")}:05.000Z`)),
          ],
        });
        await vi.advanceTimersByTimeAsync(30);
      });
    } finally {
      vi.useRealTimers();
    }

    await editMessage(0, "Prompt 41");
    expectTextOnly(null);
    await cancelEdit();
    for (let index = 11; index >= 1; index--) {
      await editMessage(index, "Prompt " + (41 + index));
      expect(container.querySelectorAll("[data-user-message-editor]")).toHaveLength(1);
      expect(container.querySelector("[data-restore-files-toggle]")?.getAttribute("aria-checked")).toBe("false");
    }
    const restore = vi.spyOn(client, "checkpointRestore").mockResolvedValue({
      status: "planned",
      plan: { checkpointId: "turn:41", targetCommit: "abc", planHash: "plan-41", created: [], modified: [], deleted: [], unifiedDiff: "" },
    });
    await act(async () => container.querySelector<HTMLButtonElement>("[data-restore-files-only]")!.click());
    expect(restore).toHaveBeenCalledWith({ threadId: card.id, checkpointId: "turn:41", dryRun: true });
    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog?.textContent).toContain("Roll back workspace to Turn 41");
    expect(dialog?.textContent).not.toContain("Turn 1");
    expect(dialog?.textContent).not.toContain("thread start");
  });

  it("offers text editing without file controls or a duplicate copy action on non-git workspaces", async () => {
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines = [...threeTurnLines("t-nongit"), checkpointLine(14, "t-nongit", "r-2", "ckpt-nongit-1", "ckpt-nongit", "scope-nongit", t0)];
    const { card, client } = createHost("t-nongit", lines);
    enableEditor(client);
    const commandSpy = vi.spyOn(client, "command");
    const diffSpy = vi.spyOn(client, "vcsDiff");
    const onSetComposerDraft = vi.fn();

    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    await act(async () => {
      renderTimeline(client, card.id, lines, { cwd: "/not-a-git-repo", isGitRepo: false, onSetComposerDraft });
    });

    expect(diffSpy).not.toHaveBeenCalled();
    expect(container.querySelector("[data-copy-to-composer]")).toBeNull();
    const edits = container.querySelectorAll<HTMLButtonElement>("[data-user-message-edit]");
    expect(edits).toHaveLength(3);
    expect(edits[0]!.textContent).toBe("");
    expect(edits[0]!.querySelector("svg")).not.toBeNull();
    expect(edits[0]!.parentElement?.querySelector("[data-message-copy]")).not.toBeNull();
    await act(async () => edits[0]!.focus());
    expect(document.activeElement).toBe(edits[0]);
    await editMessage(0, "Explain architecture");
    expectTextOnly(null);
    expect(onSetComposerDraft).not.toHaveBeenCalled();
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));

    await loadWebLocale("ko");
    try {
      await act(async () => setWebLocaleForTest("ko"));
      expect(container.querySelectorAll('[data-user-message-edit][aria-label="수정"]')).toHaveLength(3);
    } finally {
      await act(async () => setWebLocaleForTest(null));
    }

    const ckptItem = projectGoat2Lines(card.id, lines).visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    await act(async () => { renderInspector(client, card.id, ckptItem!, { onImageExpand: vi.fn() }); });
    expect(findRollbackButton()).toBeUndefined();
  });

  it("hides active Roll back on unresolved checkpoints missing valid host turn metadata", async () => {
    const { card, client, ckptItem } = setupUnresolvedCheckpoint();
    const onRollbackCheckpoint = vi.fn();
    await act(async () => {
      renderInspector(client, card.id, ckptItem, { onRollbackCheckpoint, onImageExpand: vi.fn() });
      await Promise.resolve();
    });
    expect(findRollbackButton()).toBeUndefined();
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();
  });

  it("renders a disabled inspector Roll back after checkpoint load failure", async () => {
    const { card, client, ckptItem } = setupUnresolvedCheckpoint();
    const onRollbackCheckpoint = vi.fn();
    await act(async () => {
      renderInspector(client, card.id, ckptItem, { onRollbackCheckpoint, onImageExpand: vi.fn() });
      await Promise.resolve();
    });
    expect(findRollbackButton()).toBeUndefined();
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();

    await act(async () => {
      renderInspector(client, card.id, ckptItem, { pending: "error", onRollbackCheckpoint });
    });
    const unavailable = findRollbackButton();
    expect(unavailable?.getAttribute("aria-disabled")).toBe("true");
    expect(unavailable?.disabled).toBe(false);
    await act(async () => { unavailable?.click(); });
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();
  });

  it("delays pending controls and never guesses a turn after a slow failure", async () => {
    const lines = threeTurnLines("t-slow-checkpoint");
    const { card, client } = createHost("t-slow-checkpoint", lines);
    enableEditor(client);
    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    vi.useFakeTimers();
    try {
      const real = client.vcsDiff.bind(client);
      let rejectRead!: (error: Error) => void;
      vi.spyOn(client, "vcsDiff").mockImplementation((input) =>
        input.runId === undefined ? new Promise((_resolve, reject) => { rejectRead = reject; }) : real(input),
      );
      await act(async () => { renderTimeline(client, card.id, lines); });
      await editMessage(0, "Explain architecture");
      expectTextOnly(null);
      await act(async () => { vi.advanceTimersByTime(200); });
      expectTextOnly(null);
      await act(async () => { vi.advanceTimersByTime(150); });
      expectTextOnly("checking");
      await act(async () => { rejectRead(new Error("offline")); });
      expectTextOnly("error");
      expect(container.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();
      expect(container.querySelector("[data-checkpoint-load-error]")).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers a fresh retry and text-only editing on a background load failure", async () => {
    const lines = threeTurnLines("t-vcs-err");
    const { card, client } = createHost("t-vcs-err", lines);
    enableEditor(client);
    const onSetComposerDraft = vi.fn();
    const realVcsDiff = client.vcsDiff.bind(client);
    vi.spyOn(client, "vcsDiff").mockImplementation((input) =>
      input.runId === undefined ? Promise.reject(new Error("git checkpoint index unreadable")) : realVcsDiff(input),
    );

    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    await act(async () => { renderTimeline(client, card.id, lines, { onSetComposerDraft }); });

    const errorBanner = container.querySelector("[data-checkpoint-load-error]");
    expect(errorBanner?.textContent).toContain("Checkpoints didn't load");
    expect(container.textContent).not.toContain("git checkpoint index unreadable");
    await editMessage(0, "Explain architecture");
    expectTextOnly("error");
    expect(container.querySelector("[data-copy-to-composer]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();

    const threadDiffCalls = () => vi.mocked(client.vcsDiff).mock.calls.filter(([input]) => input.runId === undefined).length;
    const attempts = threadDiffCalls();
    await act(async () => {
      const retry = errorBanner?.querySelector("button") as HTMLButtonElement;
      retry.click();
      retry.click();
    });
    expect(threadDiffCalls()).toBe(attempts);
    await act(async () => {
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1));
    });
    expect(threadDiffCalls()).toBe(attempts + 1);
  });

  it("shows no load error when the host answers the latest turn has no checkpoint", async () => {
    const lines = threeTurnLines("t-no-latest-checkpoint");
    const { card, client } = createHost("t-no-latest-checkpoint", lines);
    enableEditor(client);
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "unavailable",
      runId: "r-3",
      message: "This turn has no checkpoint.",
      files: [],
      totals: ZERO_FILES,
      hasUndo: false,
      restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
      turns: [
        makeHostTurn(0, null, "2026-12-01T00:00:00.000Z"),
        makeHostTurn(1, "r-1", "2026-12-01T00:00:05.000Z"),
        makeHostTurn(2, "r-2", "2026-12-01T00:00:15.000Z", { count: 1, additions: 10, deletions: 4 }),
      ],
    });
    await act(async () => { renderTimeline(client, card.id, lines); });
    await act(async () => {
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.loaded).toBe(true));
    });
    expect(container.querySelector("[data-checkpoint-load-error]")).toBeNull();
    expect(container.textContent).not.toContain("Checkpoints didn't load");
    expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.turns.map((t) => t.turn)).toEqual([0, 1, 2]);
    await editMessage(2, "Add helper");
    expect(container.querySelector<HTMLButtonElement>("[data-restore-files-only]")?.disabled).toBe(false);
  });

  it("quietly retries a busy checkpoint read and restores rollback availability", async () => {
    const lines = threeTurnLines("t-busy-checkpoint");
    const { card, client } = createHost("t-busy-checkpoint", lines);
    const real = client.vcsDiff.bind(client);
    let attempts = 0;
    vi.spyOn(client, "vcsDiff").mockImplementation((input) => {
      if (input.runId !== undefined) return real(input);
      if (++attempts === 1) return Promise.reject(new Error("too many diff reads in flight on this connection"));
      return real(input);
    });
    await act(async () => { renderTimeline(client, card.id, lines); });
    await act(async () => {
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.loaded).toBe(true), { timeout: 3000 });
    });
    expect(attempts).toBe(2);
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.error).toBeNull();
  });

  it("bounds manual retry backoff and cancels a pending retry when switching threads", async () => {
    vi.useFakeTimers();
    let retry = () => {};
    function Harness({ id }: { id: string }) {
      retry = useCheckpointRetry(id, true, "unavailable");
      return null;
    }
    const epoch = (id: string) => useCheckpointRollbackStore.getState().diffEpochByThread[id] ?? 0;
    try {
      await act(async () => { root.render(createElement(Harness, { id: "retry-a" })); });
      for (const [index, delay] of [200, 400, 800, 1600, 2000, 2000].entries()) {
        await act(async () => { retry(); retry(); vi.advanceTimersByTime(delay - 1); });
        expect(epoch("retry-a")).toBe(index);
        await act(async () => { vi.advanceTimersByTime(1); });
        expect(epoch("retry-a")).toBe(index + 1);
      }
      await act(async () => { retry(); root.render(createElement(Harness, { id: "retry-b" })); });
      await act(async () => { vi.advanceTimersByTime(2000); });
      expect(epoch("retry-a")).toBe(6);
      expect(epoch("retry-b")).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("rolls back to Turn 0 (thread start) via HostClient.revertCheckpoint and surfaces host refusals without mutating state", async () => {
    const lines = threeTurnLines("t-rb-t0");
    const { card, client } = createHost("t-rb-t0", lines);
    const plans = enableEditor(client);
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: ZERO_FILES,
      restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
      turns: [
        makeHostTurn(0, null, "2026-12-01T00:00:00.000Z"),
        makeHostTurn(1, "r-1", "2026-12-01T00:00:05.000Z"),
        makeHostTurn(2, "r-2", "2026-12-01T00:00:15.000Z", { count: 1, additions: 10, deletions: 4 }),
        makeHostTurn(3, "r-3", "2026-12-01T00:00:25.000Z"),
      ],
    });
    const revertSpy = vi.spyOn(client, "revertCheckpoint");
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-t0");
    const onSetComposerDraft = vi.fn();

    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    await act(async () => { renderTimeline(client, card.id, lines, { onSetComposerDraft }); });

    expect(container.querySelectorAll("[data-user-message-edit]")).toHaveLength(3);
    await editMessage(0, "Explain architecture");
    plans.mockReturnValue(false);
    await act(async () => container.querySelector<HTMLButtonElement>("[data-restore-files-only]")!.click());

    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Roll back workspace to thread start");

    commandSpy.mockResolvedValueOnce({
      type: "command_result",
      reqId: "refused-1",
      ok: false,
      error: { code: "unavailable", reason: "not_available", message: "This thread's folder is not a git repository.", retryable: false },
    });
    const confirmBtn = document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]");
    expect(confirmBtn).not.toBeNull();
    await act(async () => {
      confirmBtn!.click();
      await vi.waitFor(() => expect(toastSpy).toHaveBeenCalled());
    });

    expect(revertSpy).toHaveBeenCalledWith({ threadId: "t-rb-t0", turn: 0, restoreFiles: true });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error", title: "Could not roll back checkpoint", description: "This thread's folder is not a git repository." }),
    );
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).not.toBeNull();
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id] ?? 0).toBe(0);
    expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();

    await act(async () => {
      document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")!.click();
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1));
    });

    expect(commandSpy).toHaveBeenLastCalledWith({ type: "revert_checkpoint", threadId: "t-rb-t0", turn: 0, restoreFiles: true });
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1);
    expect(container.querySelector("[data-checkpoint-undo-banner]")?.textContent).toContain("Workspace restored to thread start.");

    const beforeCount = commandSpy.mock.calls.length;
    expect((await executeCheckpointRollback({ client, threadId: card.id, restoreFiles: true })).ok).toBe(false);
    expect(commandSpy.mock.calls.length).toBe(beforeCount);
  });
});
