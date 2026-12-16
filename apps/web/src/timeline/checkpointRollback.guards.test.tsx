// @vitest-environment jsdom
import { act, createElement, memo } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { DeferredCheckpointRollbackDialog, DeferredEditFromHereMenu } from "./deferredRewindBranchDialog.ts";
import { ThreadId } from "@goat2/contracts";
import { setWebLocaleForTest } from "../i18n/index.ts";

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
  useCheckpointRetry,
} from "../state/checkpointRollback.ts";
import { projectGoat2Thread } from "./projectThread.ts";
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
import { TimelineCheckpointPendingContext, TimelineProjectedItemsContext, TimelineThreadContext } from "./threadContext.ts";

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
    makeLine(1, t0, { type: "input.accepted", inputId: "u-1", text: "Explain architecture", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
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
    makeLine(5, t2, { type: "input.accepted", inputId: "u-2", text: "Refactor app.ts", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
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
    makeLine(10, t4, { type: "input.accepted", inputId: "u-3", text: "Add helper", from: { kind: "user" }, mode: "steer" } as unknown as Parameters<typeof makeLine>[2]),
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

describe("Checkpoint Rollback guards (ordinal, tail window, non-git, unresolved, load errors)", () => {
  beforeAll(async () => {
    await Promise.all([DeferredEditFromHereMenu.preload(), DeferredCheckpointRollbackDialog.preload()]);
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

  it("refuses checkpoint rollback without guessing item.ordinal when runId is absent from host checkpoints and turn diffs (F1)", async () => {
    const world = demoWorld();
    const t0 = "2026-12-01T12:00:00.000Z";
    const card = makeCard("t-rb-unmapped");
    // Checkpoint item belongs to a late runId ("r-unmapped") whose TurnItem.ordinal is 0,
    // and neither hostCheckpoints nor turnDiffSummaries map that runId to a host turn number.
    const lines: LogLine[] = [
      makeLine(1, t0, {
        type: "item.completed",
        runId: "r-unmapped",
        engineLocator: null,
        item: makeItem("t-rb-unmapped", "r-unmapped", "ckpt-unmapped-1", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-unmapped",
          scopeId: "scope-unmapped",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 2, deletions: 1 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-unmapped");

    const projected = projectGoat2Thread({ threadId: card.id, lines, streaming: {} });
    const unresolved = resolveCheckpointItemRollbackTarget({
      checkpointId: "ckpt-unmapped",
      visibleTurnItems: projected.visibleTurnItems,
      hostCheckpoints: [{ runId: "r-other", turn: 3 }],
      turnDiffSummaries: [{ runId: "r-other", checkpointTurnCount: 3 }],
    });
    // Must stay null rather than falling back to TurnItem.ordinal (0).
    expect(unresolved.turn).toBeNull();
    expect(unresolved.runId).toBe("r-unmapped");
    expect(unresolved.filesSummary).toEqual({ count: 1, additions: 2, deletions: 1 });

    // Authoritative host checkpoint mapping still resolves the exact host turn.
    const resolved = resolveCheckpointItemRollbackTarget({
      checkpointId: "ckpt-unmapped",
      visibleTurnItems: projected.visibleTurnItems,
      hostCheckpoints: [{ runId: "r-unmapped", turn: 4 }],
      turnDiffSummaries: [],
    });
    expect(resolved.turn).toBe(4);

    // Passing unresolved turn to executeCheckpointRollback refuses safely without sending revert_checkpoint.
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
    expect(commandSpy).not.toHaveBeenCalledWith(
      expect.objectContaining({ type: "revert_checkpoint" }),
    );
  });

  it("never resolves a >10-turn tail window Turn 41 to Turn 1 before vcsDiff loads, and resolves strictly to Turn 41 once loaded", async () => {
    const world = demoWorld();
    const card = makeCard("t-tail-rb");
    const lines: LogLine[] = [];
    let seq = 1;
    for (let turn = 41; turn <= 52; turn += 1) {
      const runId = `r-${turn}`;
      const ts = `2026-12-01T00:${String(turn - 41).padStart(2, "0")}:00.000Z`;
      lines.push(
        makeLine(seq++, ts, {
          type: "input.accepted",
          inputId: `u-${turn}`,
          text: `Prompt ${turn}`,
          from: { kind: "user" },
          mode: "steer",
        } as unknown as Parameters<typeof makeLine>[2]),
        makeLine(seq++, ts, { type: "run.started", runId, inputIds: [`u-${turn}`], generation: 1, engineRef: null }),
        makeLine(seq++, ts, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: makeItem(card.id, runId, `a-${turn}`, ts, {
            type: "assistant_message",
            messageId: `a-${turn}`,
            text: `Reply ${turn}`,
            streaming: false,
          }),
        }),
        makeLine(seq++, ts, { type: "run.finished", runId, outcome: "completed" }),
      );
    }
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    let resolveVcsDiff: ((value: Awaited<ReturnType<HostClient["vcsDiff"]>>) => void) | null = null;
    vi.spyOn(client, "vcsDiff").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveVcsDiff = resolve;
        }),
    );
    // Checkpoints load only for a thread whose card this client has; the 300 ms hidden window counts from there, so
    // fake timers keep it independent of how long a loaded CI machine takes to render 12 turns.
    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    vi.useFakeTimers();
    try {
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
                history: { hasOlder: true, loading: false, onLoadOlder: vi.fn() },
                onOpenThread: vi.fn(),
              }),
            }),
          } as Parameters<typeof HostProvider>[0]),
        );
        await vi.advanceTimersByTimeAsync(30);
      });

      // Before vcsDiff resolves: ZERO "Edit from here" buttons (cannot falsely map Turn 41 -> Turn 1 or Turn 0).
      expect(container.querySelectorAll('button[aria-label="Edit from here"]').length).toBe(0);

      await act(async () => { await vi.advanceTimersByTimeAsync(350); });
      const loadingButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]');
      expect(loadingButtons.length).toBeGreaterThan(0);
      expect([...loadingButtons].every((button) => button.getAttribute("aria-disabled") === "true" && !button.disabled)).toBe(true);

      // Resolve vcsDiff with real host turns 0 and 41..52.
      await act(async () => {
        resolveVcsDiff?.({
          scope: "turn",
          state: "ready",
          files: [],
          totals: { count: 0, additions: 0, deletions: 0 },
          turns: [
            { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
            ...Array.from({ length: 12 }, (_, idx) => ({
              turn: 41 + idx,
              runId: `r-${41 + idx}`,
              status: "ready" as const,
              capturedAt: `2026-12-01T00:${String(idx).padStart(2, "0")}:05.000Z`,
              files: { count: 0, additions: 0, deletions: 0 },
            })),
          ],
        });
        await vi.advanceTimersByTimeAsync(30);
      });
    } finally {
      vi.useRealTimers();
    }

    // First visible turn (u-41) predates visible predecessor (Turn 40 is off-window), so only u-42..u-52 (11 buttons) map,
    // and the first button (u-42) targets Turn 41 — NEVER Turn 1 or Turn 0.
    const editButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]');
    expect(editButtons.length).toBe(11);
    await act(async () => {
      editButtons[0]!.click();
    });
    await act(async () => {
      document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="restore"]')!.click();
    });
    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog?.textContent).toContain("Roll back workspace to Turn 41");
    expect(dialog?.textContent).not.toContain("Turn 1");
    expect(dialog?.textContent).not.toContain("thread start");
  });

  it("hides checkpoint Roll back and Edit from here on non-git workspaces, offers Copy to composer, and never triggers rollback", async () => {
    const world = demoWorld();
    const card = makeCard("t-nongit");
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines: LogLine[] = [
      ...threeTurnLines(card.id),
      makeLine(14, t0, {
        type: "item.completed",
        runId: "r-2",
        engineLocator: null,
        item: makeItem(card.id, "r-2", "ckpt-nongit-1", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-nongit",
          scopeId: "scope-nongit",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 1, deletions: 0 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    // FakeHost returns state: "not_repository" for vcs_diff by default (non-git workspace).
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");
    const diffSpy = vi.spyOn(client, "vcsDiff");
    const onSetComposerDraft = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1I18n, {
            children: createElement(V1ThreadTimeline, {
              threadId: card.id,
              lines,
              streaming: {},
              cwd: "/not-a-git-repo",
              isGitRepo: false,
              onOpenThread: vi.fn(),
              onSetComposerDraft,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    // Non-git workspace must hide "Edit from here" and show "Copy to composer" instead.
    expect(diffSpy).not.toHaveBeenCalled();
    expect(container.querySelectorAll('button[aria-label="Edit from here"]').length).toBe(0);
    const copyButtons = container.querySelectorAll<HTMLButtonElement>('button[data-copy-to-composer]');
    expect(copyButtons.length).toBe(3);
    expect(copyButtons[0]!.textContent).toBe("");
    expect(copyButtons[0]!.querySelector("svg")).not.toBeNull();
    const footer = copyButtons[0]!.closest(".focus-within\\:opacity-100");
    expect(footer?.className).toContain("group-hover:opacity-100");
    expect(footer?.className).toContain("pointer-coarse:opacity-100");
    copyButtons[0]!.focus();
    expect(document.activeElement).toBe(copyButtons[0]);

    await act(async () => {
      copyButtons[0]!.click();
    });
    expect(onSetComposerDraft).toHaveBeenCalledWith("Explain architecture");
    expect(commandSpy).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));
    await act(async () => setWebLocaleForTest("ko"));
    expect(container.querySelectorAll('button[aria-label="작성창에 복사"]').length).toBe(3);
    await act(async () => setWebLocaleForTest(null));

    // Checkpoint inspector must NOT render an active "Roll back" button on a non-git workspace.
    const projected = projectGoat2Lines(card.id, lines);
    const ckptItem = projected.visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const map = new Map([[ckptItem!.sourceItemId, ckptItem!]]);
    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(TimelineThreadContext.Provider, {
            value: card.id,
            children: createElement(TimelineProjectedItemsContext.Provider, {
              value: map,
              children: createElement(V2ItemInspector, {
                environmentId: GOAT2_ENVIRONMENT_ID,
                projectedItem: ckptItem!,
                onOpenThread: vi.fn(),
                onRollbackCheckpoint: vi.fn(),
                onImageExpand: vi.fn(),
              }),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
    });
    const rollbackBtn = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Roll back"),
    );
    expect(rollbackBtn).toBeUndefined();
  });

  it("hides active Roll back on unresolved checkpoints missing valid host turn metadata", async () => {
    const world = demoWorld();
    const card = makeCard("t-unresolved-ckpt");
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, {
        type: "item.completed",
        runId: "r-unmapped",
        engineLocator: null,
        item: makeItem(card.id, "r-unmapped", "ckpt-unmapped-item", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-unmapped",
          scopeId: "scope-1",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 1, deletions: 0 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    // Even on a git repo with other valid turns, r-unmapped has no host checkpoint record.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(card.id, {
      isGitRepo: true,
      turns: [{ turn: 1, runId: "r-other", status: "ready", capturedAt: t0, files: { count: 0, additions: 0, deletions: 0 } }],
    });
    const projected = projectGoat2Lines(card.id, lines);
    const ckptItem = projected.visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const map = new Map([[ckptItem!.sourceItemId, ckptItem!]]);
    const onRollbackCheckpoint = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(TimelineThreadContext.Provider, {
            value: card.id,
            children: createElement(TimelineProjectedItemsContext.Provider, {
              value: map,
              children: createElement(V2ItemInspector, {
                environmentId: GOAT2_ENVIRONMENT_ID,
                projectedItem: ckptItem!,
                onOpenThread: vi.fn(),
                onRollbackCheckpoint,
                onImageExpand: vi.fn(),
              }),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
      await new Promise((r) => setTimeout(r, 20));
    });

    const rollbackBtn = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Roll back"),
    );
    expect(rollbackBtn).toBeUndefined();
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();
  });

  it("renders a disabled inspector Roll back after checkpoint load failure", async () => {
    const world = demoWorld();
    const card = makeCard("t-unresolved-ckpt");
    const t0 = "2026-12-01T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, {
        type: "item.completed",
        runId: "r-unmapped",
        engineLocator: null,
        item: makeItem(card.id, "r-unmapped", "ckpt-unmapped-item", t0, {
          type: "checkpoint",
          checkpointId: "ckpt-unmapped",
          scopeId: "scope-1",
          status: "completed",
          files: [{ path: "src/app.ts", kind: "modified", additions: 1, deletions: 0 }],
        }),
      }),
    ];
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    // Even on a git repo with other valid turns, r-unmapped has no host checkpoint record.
    useCheckpointRollbackStore.getState().setThreadCheckpoints(card.id, {
      isGitRepo: true,
      turns: [{ turn: 1, runId: "r-other", status: "ready", capturedAt: t0, files: { count: 0, additions: 0, deletions: 0 } }],
    });
    const projected = projectGoat2Lines(card.id, lines);
    const ckptItem = projected.visibleTurnItems.find((p) => p.item.type === "checkpoint");
    expect(ckptItem).toBeDefined();
    const map = new Map([[ckptItem!.sourceItemId, ckptItem!]]);
    const onRollbackCheckpoint = vi.fn();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(TimelineThreadContext.Provider, {
            value: card.id,
            children: createElement(TimelineProjectedItemsContext.Provider, {
              value: map,
              children: createElement(V2ItemInspector, {
                environmentId: GOAT2_ENVIRONMENT_ID,
                projectedItem: ckptItem!,
                onOpenThread: vi.fn(),
                onRollbackCheckpoint,
                onImageExpand: vi.fn(),
              }),
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
      await new Promise((r) => setTimeout(r, 20));
    });

    const rollbackBtn = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("Roll back"),
    );
    expect(rollbackBtn).toBeUndefined();
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children:
        createElement(TimelineThreadContext.Provider, { value: card.id, children:
          createElement(TimelineProjectedItemsContext.Provider, { value: map, children:
            createElement(TimelineCheckpointPendingContext.Provider, { value: "error", children:
              createElement(V2ItemInspector, { environmentId: GOAT2_ENVIRONMENT_ID, projectedItem: ckptItem!, onOpenThread: vi.fn(), onRollbackCheckpoint }) }) }) }) } as Parameters<typeof HostProvider>[0]));
    });
    const unavailable = [...container.querySelectorAll("button")].find((button) => button.textContent?.includes("Roll back"));
    expect(unavailable?.getAttribute("aria-disabled")).toBe("true");
    expect(unavailable?.disabled).toBe(false);
    await act(async () => { unavailable?.click(); });
    expect(onRollbackCheckpoint).not.toHaveBeenCalled();
  });

  it("delays pending controls and never guesses a turn after a slow failure", async () => {
    const world = demoWorld();
    const card = makeCard("t-slow-checkpoint");
    const lines = threeTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    // Checkpoints load only for a thread whose card this client has: the delay below counts from its arrival.
    await vi.waitFor(() => expect(client.getSnapshot().state.cards[card.id]).toBeDefined());
    vi.useFakeTimers();
    try {
      const real = client.vcsDiff.bind(client);
      let rejectRead!: (error: Error) => void;
      vi.spyOn(client, "vcsDiff").mockImplementation((input) => input.runId === undefined
        ? new Promise((_resolve, reject) => { rejectRead = reject; }) : real(input));
      await act(async () => {
        root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: card.id, lines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0]));
      });
      expect(container.querySelector('button[aria-label="Edit from here"]')).toBeNull();
      await act(async () => { vi.advanceTimersByTime(200); });
      expect(container.querySelector('button[aria-label="Edit from here"]')).toBeNull();
      await act(async () => { vi.advanceTimersByTime(150); });
      const edit = container.querySelector<HTMLButtonElement>('button[aria-label="Edit from here"]');
      expect(edit?.getAttribute("aria-disabled")).toBe("true");
      await act(async () => { edit?.click(); rejectRead(new Error("offline")); });
      expect(container.querySelector('[data-edit-from-here-menu]')).toBeNull();
      expect(container.querySelector('[data-checkpoint-rollback-dialog]')).toBeNull();
      expect(container.querySelector('[data-checkpoint-load-error]')).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers a fresh retry and disabled actions on a background load failure", async () => {
    const world = demoWorld();
    const card = makeCard("t-vcs-err");
    const lines = threeTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const onSetComposerDraft = vi.fn();
    // Only the thread-level checkpoint load fails; the per-run changed-files read (scope turn + runId) mounts
    // deeper and may run first, so it must not consume the rejection meant for the thread load.
    const realVcsDiff = client.vcsDiff.bind(client);
    vi.spyOn(client, "vcsDiff").mockImplementation((input) =>
      input.runId === undefined ? Promise.reject(new Error("git checkpoint index unreadable")) : realVcsDiff(input),
    );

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
              onOpenThread: vi.fn(),
              onSetComposerDraft,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    const errorBanner = container.querySelector('[data-checkpoint-load-error]');
    expect(errorBanner?.textContent).toContain("Checkpoints didn't load");
    expect(container.textContent).not.toContain("git checkpoint index unreadable");
    expect(container.querySelector('button[aria-label="Edit from here"]')?.getAttribute("aria-disabled")).toBe("true");
    const copy = container.querySelector<HTMLButtonElement>("[data-copy-to-composer]");
    expect(copy).not.toBeNull();
    await act(async () => { copy?.click(); });
    expect(onSetComposerDraft).toHaveBeenCalledWith("Explain architecture");
    const attempts = vi.mocked(client.vcsDiff).mock.calls.filter(([input]) => input.runId === undefined).length;
    await act(async () => {
      const retry = errorBanner?.querySelector("button") as HTMLButtonElement;
      retry.click();
      retry.click();
    });
    expect(vi.mocked(client.vcsDiff).mock.calls.filter(([input]) => input.runId === undefined)).toHaveLength(attempts);
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 250)); });
    expect(vi.mocked(client.vcsDiff).mock.calls.filter(([input]) => input.runId === undefined)).toHaveLength(attempts + 1);
  });

  it("shows no load error when the host answers the latest turn has no checkpoint", async () => {
    const world = demoWorld();
    const card = makeCard("t-no-latest-checkpoint");
    const lines = threeTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    // The host read the thread's checkpoints; only the latest turn (r-3) has none (its baseline timed out).
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "unavailable",
      runId: "r-3",
      message: "This turn has no checkpoint.",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      hasUndo: false,
      restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
      ],
    });
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: card.id, lines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0]));
    });
    await act(async () => {
      await vi.waitFor(() => expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.loaded).toBe(true));
    });
    expect(container.querySelector("[data-checkpoint-load-error]")).toBeNull();
    expect(container.textContent).not.toContain("Checkpoints didn't load");
    expect(useCheckpointRollbackStore.getState().checkpointsByThread[card.id]?.turns.map((t) => t.turn)).toEqual([0, 1, 2]);
    const edits = [...container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]')];
    expect(edits.some((button) => button.getAttribute("aria-disabled") !== "true")).toBe(true);
  });

  it("quietly retries a busy checkpoint read and restores rollback availability", async () => {
    const world = demoWorld();
    const card = makeCard("t-busy-checkpoint");
    const lines = threeTurnLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    const real = client.vcsDiff.bind(client);
    let attempts = 0;
    vi.spyOn(client, "vcsDiff").mockImplementation((input) => {
      if (input.runId !== undefined) return real(input);
      if (++attempts === 1) return Promise.reject(new Error("too many diff reads in flight on this connection"));
      return real(input);
    });
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: card.id, lines, streaming: {}, cwd: "/repo", onOpenThread: vi.fn() }) }) } as Parameters<typeof HostProvider>[0]));
    });
    // The checkpoint read asks again after its first wait (CHECKPOINT_BUSY_RETRY_DELAYS_MS); the host client's own quick
    // busy retries (vcsReadGate.ts) sit below this mocked vcsDiff.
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
    const world = demoWorld();
    const lines = threeTurnLines("t-rb-t0");
    const card = makeCard("t-rb-t0");
    world.threads[card.id] = { card, lines };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    vi.spyOn(client, "vcsDiff").mockResolvedValue({
      scope: "turn",
      state: "ready",
      files: [],
      totals: { count: 0, additions: 0, deletions: 0 },
      restoreSafety: { externalEditCount: 0, externalEditPaths: [], truncated: false },
      turns: [
        { turn: 0, runId: null, status: "ready", capturedAt: "2026-12-01T00:00:00.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 1, runId: "r-1", status: "ready", capturedAt: "2026-12-01T00:00:05.000Z", files: { count: 0, additions: 0, deletions: 0 } },
        { turn: 2, runId: "r-2", status: "ready", capturedAt: "2026-12-01T00:00:15.000Z", files: { count: 1, additions: 10, deletions: 4 } },
        { turn: 3, runId: "r-3", status: "ready", capturedAt: "2026-12-01T00:00:25.000Z", files: { count: 0, additions: 0, deletions: 0 } },
      ],
    });
    const revertSpy = vi.spyOn(client, "revertCheckpoint");
    const commandSpy = vi.spyOn(client, "command");
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-t0");
    const onSetComposerDraft = vi.fn();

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
              onOpenThread: vi.fn(),
              onSetComposerDraft,
            }),
          }),
        } as Parameters<typeof HostProvider>[0]),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    // Click Edit from here on user message 1 (rolls back to Turn 0 = thread start).
    const editButtons = container.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]');
    expect(editButtons.length).toBe(3);
    await act(async () => {
      editButtons[0]!.click();
    });
    await act(async () => {
      document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="restore"]')!.click();
    });

    const dialog = document.querySelector("[data-checkpoint-rollback-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("Roll back workspace to thread start");

    // 1. Simulate host refusal (e.g. non-git workspace): dialog stays open, error toast fires, diffEpoch stays 0.
    commandSpy.mockResolvedValueOnce({
      type: "command_result",
      reqId: "refused-1",
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "This thread's folder is not a git repository.",
        retryable: false,
      },
    });
    const confirmBtn = document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]");
    expect(confirmBtn).not.toBeNull();
    await act(async () => {
      confirmBtn!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(revertSpy).toHaveBeenCalledWith({
      threadId: "t-rb-t0",
      turn: 0,
      restoreFiles: true,
    });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not roll back checkpoint",
        description: "This thread's folder is not a git repository.",
      }),
    );
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).not.toBeNull();
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id] ?? 0).toBe(0);
    expect(container.querySelector("[data-checkpoint-undo-banner]")).toBeNull();
    expect(onSetComposerDraft).not.toHaveBeenCalled();

    // 2. Retry succeeds against FakeHost: sends real revert_checkpoint for turn 0, bumps diffEpoch, sets composer, shows Undo.
    await act(async () => {
      document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]")!.click();
      await new Promise((r) => setTimeout(r, 20));
    });

    expect(commandSpy).toHaveBeenLastCalledWith({
      type: "revert_checkpoint",
      threadId: "t-rb-t0",
      turn: 0,
      restoreFiles: true,
    });
    expect(document.querySelector("[data-checkpoint-rollback-dialog]")).toBeNull();
    expect(onSetComposerDraft).toHaveBeenCalledWith("Explain architecture");
    expect(useCheckpointRollbackStore.getState().diffEpochByThread[card.id]).toBe(1);
    const undoBanner = container.querySelector("[data-checkpoint-undo-banner]");
    expect(undoBanner?.textContent).toContain("Workspace restored to thread start.");

    // 3. Invalid invocation without turn (and undo !== true) is rejected before hitting the wire.
    const beforeCount = commandSpy.mock.calls.length;
    const invalidOutcome = await executeCheckpointRollback({
      client,
      threadId: card.id,
      restoreFiles: true,
    });
    expect(invalidOutcome.ok).toBe(false);
    expect(commandSpy.mock.calls.length).toBe(beforeCount);
  });
});
