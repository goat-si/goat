// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { HostFrame, LogLine } from "../host/wire.ts";
import { item, line } from "../host/fakeHost.ts";
import { TurnThreadCardsRow } from "../components/chat/TurnThreadCards.tsx";
import { TimelineRowCtx, type TimelineRowSharedState } from "../components/chat/timelineRowContext.ts";
import { deriveMessagesTimelineRows, type MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import { readThreadShell, useQuietThreadShell } from "./entities.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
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
    latestAnswerExcerpt: "",
    children: { running: 0, total: 0 },
    followUpMode: "followup",
    archivedAt: null,
    updatedAt: "2026-12-01T12:00:00.000Z",
    epoch: "e1",
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as ThreadCard;
}

function createManualHost(initialCards: ReadonlyArray<ThreadCard>) {
  const frameListeners = new Set<(frame: HostFrame) => void>();
  const stateListeners = new Set<(state: ConnectionState) => void>();
  let state: ConnectionState = "open";
  const transport: Transport = {
    get state() {
      return state;
    },
    send() {},
    close() {
      state = "closed";
      for (const cb of stateListeners) cb(state);
    },
    onState(cb) {
      stateListeners.add(cb);
      return () => stateListeners.delete(cb);
    },
    onFrame(cb) {
      frameListeners.add(cb);
      return () => frameListeners.delete(cb);
    },
  };
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: {
      load: () => ({
        cards: Object.fromEntries(initialCards.map((c) => [c.id, c])),
        bots: {},
      }),
      save: () => {},
    },
    demo: null,
  });
  const emit = (frame: HostFrame) => {
    for (const cb of frameListeners) cb(frame);
  };
  return { client, emit };
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  vi.restoreAllMocks();
});

describe("useQuietThreadShell & readThreadShell (TurnThreadCards unstubbing)", () => {
  it("renders TurnThreadCardsRow with the launched child title, status badge, excerpt/fallback, and clickable button", () => {
    const doneChild = makeCard("t-probe-a", "Probe A: inherited launch check", {
      status: "idle",
      latestAnswerExcerpt: "Inherited cwd and model verified.",
    });
    const runningChild = makeCard("t-probe-b", "Probe B: fresh launch", {
      status: "running",
      latestAnswerExcerpt: "",
    });
    const { client } = createManualHost([doneChild, runningChild]);
    const onOpenThread = vi.fn();
    const ctx = {
      activeThreadEnvironmentId: GOAT2_ENVIRONMENT_ID,
      onOpenThread,
    } as unknown as TimelineRowSharedState;
    const row: Extract<MessagesTimelineRow, { kind: "thread-cards" }> = {
      kind: "thread-cards",
      id: "cards-turn-1",
      targets: [
        { threadId: doneChild.id, title: null, host: null, nodeId: null, via: "launch" },
        { threadId: runningChild.id, title: null, host: null, nodeId: null, via: "launch" },
      ],
    } as unknown as Extract<MessagesTimelineRow, { kind: "thread-cards" }>;

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
      cleanup = null;
    };

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
          createElement(
            TimelineRowCtx.Provider,
            { value: ctx },
            createElement(TurnThreadCardsRow, { row }),
          ),
        ),
      );
    });

    expect(container.textContent).not.toContain("Another thread");
    expect(container.textContent).not.toContain("Not available in this app");

    const buttons = [...container.querySelectorAll<HTMLButtonElement>("button")];
    expect(buttons).toHaveLength(2);

    // Card 1: done with excerpt
    expect(buttons[0]!.textContent).toContain("Probe A: inherited launch check");
    expect(buttons[0]!.textContent).toContain("Done");
    expect(buttons[0]!.textContent).toContain("Inherited cwd and model verified.");

    // Card 2: running with no excerpt -> "Started in this turn"
    expect(buttons[1]!.textContent).toContain("Probe B: fresh launch");
    expect(buttons[1]!.textContent).toContain("Working");
    expect(buttons[1]!.textContent).toContain("Started in this turn");

    act(() => buttons[0]!.click());
    expect(onOpenThread).toHaveBeenCalledTimes(1);
    expect(onOpenThread).toHaveBeenCalledWith("t-probe-a");
  });

  // Card frames publish on a CARD_PUBLISH_MS timer; on a loaded machine that timer can fire long after a fixed sleep,
  // so a step that expects a re-render waits for the client's own publish notification (bounded) instead.
  function nextPublish(client: HostClient, timeoutMs = 2_000): Promise<void> {
    const before = client.getSnapshot().state.cards;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        off();
        reject(new Error(`host client did not publish within ${timeoutMs} ms`));
      }, timeoutMs);
      const off = client.subscribeCards(() => {
        if (client.getSnapshot().state.cards === before) return;
        clearTimeout(timer);
        off();
        resolve();
      });
    });
  }

  it("holds the visible preview across 1,500 streamed excerpts, then publishes the final answer", async () => {
    const initial = makeCard("preview", "Child", { status: "running", latestAnswerExcerpt: "Starting" });
    const { client, emit } = createManualHost([initial]);
    const subId = client.getSnapshot().state.cardsSubId!;
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(initial.id));
    const renders: (string | undefined)[] = [];
    function Preview() {
      const excerpt = useQuietThreadShell(ref)?.source.latestAnswerExcerpt;
      renders.push(excerpt);
      return createElement("span", null, excerpt);
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      cleanup = null;
    };
    act(() => root.render(
      <HostProvider value={{ client, now: () => new Date(initial.updatedAt), desktop: false, build: null }}>
        <Preview />
      </HostProvider>,
    ));
    const mutated = vi.fn();
    const observer = new MutationObserver(mutated);
    observer.observe(container, { subtree: true, characterData: true, childList: true });
    for (let batch = 0; batch < 3; batch++) {
      await act(async () => {
        const published = nextPublish(client);
        for (let i = 0; i < 500; i++) {
          const seq = 2 + batch * 500 + i;
          emit({ type: "card_changed", subId, card: {
            ...initial, appliedSeq: seq, cardSeq: seq, latestAnswerExcerpt: `**진행** ${seq}`,
          } });
        }
        await published;
      });
    }
    expect(client.getSnapshot().state.cards[initial.id]?.cardSeq).toBe(1501);
    expect(renders).toEqual(["Starting"]);
    expect(container.textContent).toBe("Starting");
    observer.disconnect();
    expect(mutated).not.toHaveBeenCalled();
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId, card: {
        ...initial, status: "idle", appliedSeq: 1502, cardSeq: 1502, latestAnswerExcerpt: "**최종** 답변",
      } });
      await published;
    });
    expect(renders).toEqual(["Starting", "최종 답변"]);
  });

  it("does NOT re-render useQuietThreadShell on noisy card/streaming updates, and DOES re-render on quiet field changes", async () => {
    const initial = makeCard("t-quiet", "Initial title", {
      status: "running",
      latestAnswerExcerpt: "",
      updatedAt: "2026-12-01T12:00:00.000Z",
      appliedSeq: 1,
      cardSeq: 1,
    });
    const { client, emit } = createManualHost([initial]);
    const stopWatch = client.watchThread(initial.id);
    const cardsSubId = client.getSnapshot().state.cardsSubId!;
    const threadSubId = client.getSnapshot().state.threads[initial.id]?.subId ?? "t-sub-1";
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(initial.id));
    let renderCount = 0;
    let latestTitle: string | null = null;
    let latestStatus: string | undefined;
    let latestExcerpt: string | undefined;

    function Probe() {
      renderCount += 1;
      const shell = useQuietThreadShell(ref);
      latestTitle = shell?.title ?? null;
      latestStatus = shell?.runtime?.status ?? shell?.latestRun?.status;
      latestExcerpt = shell?.source.latestAnswerExcerpt;
      return createElement("div", null, latestTitle ?? "none");
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      stopWatch();
      act(() => root.unmount());
      client.close();
      container.remove();
      cleanup = null;
    };

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
          createElement(Probe),
        ),
      );
    });
    expect(renderCount).toBe(1);
    expect(latestTitle).toBe("Initial title");
    expect(latestStatus).toBe("running");

    // 1. Noisy card update (updatedAt, appliedSeq, cardSeq, child counts that do not start or end a hold, openAsks) +
    // streaming text_append -> zero re-renders.
    await act(async () => {
      emit({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...initial,
          updatedAt: "2026-12-01T12:00:05.000Z",
          appliedSeq: 12,
          cardSeq: 12,
          children: { running: 0, total: 1, done: 1 },
          openAsks: 1,
        },
      });
      emit({
        type: "text_append",
        subId: threadSubId,
        threadId: initial.id,
        itemId: "item-1",
        offset: 0,
        text: "streaming token chunk",
        streamKind: "assistant_text",
      } as HostFrame);
      // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
      await new Promise((r) => setTimeout(r, 200));
    });
    // Confirm the host client actually published the noisy updates while Probe stayed at 1 render.
    expect(client.getSnapshot().state.cards[initial.id]?.appliedSeq).toBe(12);
    expect(client.getSnapshot().state.threads[initial.id]?.streaming["item-1"]).toBe("streaming token chunk");
    expect(renderCount).toBe(1);

    // 2. Quiet field change: title changes -> re-renders.
    await act(async () => {
      const published = nextPublish(client);
      emit({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...initial,
          title: "Updated title",
          updatedAt: "2026-12-01T12:00:10.000Z",
          appliedSeq: 13,
          cardSeq: 13,
        },
      });
      await published;
    });
    expect(renderCount).toBe(2);
    expect(latestTitle).toBe("Updated title");

    // 3. Quiet field change: status + latestAnswerExcerpt changes -> re-renders.
    await act(async () => {
      const published = nextPublish(client);
      emit({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...initial,
          title: "Updated title",
          status: "idle",
          latestAnswerExcerpt: "All checks green.",
          updatedAt: "2026-12-01T12:00:15.000Z",
          appliedSeq: 14,
          cardSeq: 14,
        },
      });
      await published;
    });
    expect(renderCount).toBe(3);
    expect(latestStatus).toBe("completed");
    expect(latestExcerpt).toBe("All checks green.");

    // The field arriving with the same value is still a card transition.
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId: cardsSubId, card: {
        ...initial, title: "Updated title", status: "idle", latestAnswerExcerpt: "All checks green.",
        effectiveCwd: initial.engine.cwd, cardSeq: 15,
      } });
      await published;
    });
    expect(renderCount).toBe(4);

    // An effective cwd can change without any change to the project cwd.
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId: cardsSubId, card: {
        ...initial, title: "Updated title", status: "idle", latestAnswerExcerpt: "All checks green.",
        effectiveCwd: "/worktrees/t-quiet", cardSeq: 16,
      } });
      await published;
    });
    expect(renderCount).toBe(5);

    // Running children starting on the idle thread hold it (GOAT 1 parks it at runtime idle): a quiet change.
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId: cardsSubId, card: {
        ...initial, title: "Updated title", status: "idle", latestAnswerExcerpt: "All checks green.",
        effectiveCwd: "/worktrees/t-quiet", children: { running: 2, total: 2 }, cardSeq: 17,
      } });
      await published;
    });
    expect(renderCount).toBe(6);
    expect(latestStatus).toBe("idle");
  });

  it("safely returns null from useQuietThreadShell outside HostProvider", () => {
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-standalone"));
    let seen: unknown = "unset";
    function Standalone() {
      seen = useQuietThreadShell(ref);
      return createElement("div", null, seen === null ? "null" : "present");
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      cleanup = null;
    };

    act(() => {
      root.render(createElement(Standalone));
    });
    expect(seen).toBeNull();
    expect(container.textContent).toBe("null");
  });

  it("returns the decoded shell from readThreadShell while HostProvider is mounted and null for unknown threads, other environments, or after unmount", () => {
    const card = makeCard("t-readable", "Readable thread", {
      status: "idle",
      latestAnswerExcerpt: "Ready.",
    });
    const { client } = createManualHost([card]);

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
      cleanup = null;
    };

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
          createElement("div", null, "mounted"),
        ),
      );
    });

    const known = readThreadShell(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.id)));
    expect(known).not.toBeNull();
    expect(known?.id).toBe(card.id);
    expect(known?.title).toBe("Readable thread");
    expect(known?.source.latestAnswerExcerpt).toBe("Ready.");

    expect(readThreadShell(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-missing")))).toBeNull();
    expect(readThreadShell(scopeThreadRef(EnvironmentId.make("remote-env"), ThreadId.make(card.id)))).toBeNull();

    // After HostProvider unmounts, active client is cleared.
    act(() => root.unmount());
    expect(readThreadShell(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.id)))).toBeNull();
  });

  it("projects a thread_created log item through attachTurnThreadCards into clickable TurnThreadCardsRow buttons backed by useQuietThreadShell", () => {
    const launchedCard = makeCard("t-launched-e2e", "Launched Probe E2E", {
      status: "idle",
      latestAnswerExcerpt: "E2E probe finished cleanly.",
      launchedBy: {
        kind: "launch",
        threadId: "t-parent",
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Parent",
        via: "thread_launch",
      },
    });
    const remoteLaunchedCard = makeCard("t-remote-e2e", "Remote Studio Probe", {
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      status: "running",
      latestAnswerExcerpt: "",
      launchedBy: {
        kind: "launch",
        threadId: "t-parent",
        environmentId: "node-a",
        environmentLabel: "Laptop",
        threadTitle: "Parent",
        via: "thread_launch",
      },
    });
    const at = (s: number) => new Date(Date.parse("2026-12-01T12:00:00.000Z") + s * 1000).toISOString();
    const lines: LogLine[] = [
      line(1, at(1), {
        type: "input.accepted",
        inputId: "in-1",
        from: { kind: "user" },
        mode: "followup",
        text: "Launch probes",
        clientRequestId: "cr-1",
      }),
      line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      line(3, at(3), {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: item("t-parent", "r1", "tc-local", at(3), {
          type: "thread_created",
          targetThreadId: launchedCard.id,
          targetRunId: null,
          targetProviderInstanceId: "codex",
          targetModel: "gpt-6",
        } as never),
      }),
      line(4, at(4), {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: item("t-parent", "r1", "tc-remote", at(4), {
          type: "thread_created",
          targetThreadId: remoteLaunchedCard.id,
          targetRunId: null,
          targetProviderInstanceId: "codex",
          targetModel: "",
        } as never),
      }),
      line(5, at(5), {
        type: "item.completed",
        runId: "r1",
        engineLocator: null,
        item: item("t-parent", "r1", "a1", at(5), {
          type: "assistant_message",
          messageId: "m-a1",
          text: "Launched both probes.",
          streaming: false,
        } as never),
      }),
      line(6, at(6), { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];

    const projected = projectGoat2Thread({ threadId: "t-parent", lines, streaming: {} });
    expect(projected.undecodable).toEqual([]);
    const entries = deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems: projected.visibleTurnItems,
      optimisticMessages: [],
    });
    const rows = deriveMessagesTimelineRows({
      timelineEntries: entries,
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      expandedRunIds: new Set(),
    });
    const cardsRow = rows.find(
      (r): r is Extract<MessagesTimelineRow, { kind: "thread-cards" }> => r.kind === "thread-cards",
    );
    expect(cardsRow).toBeDefined();
    expect(cardsRow?.targets.map((t) => t.threadId)).toEqual([launchedCard.id, remoteLaunchedCard.id]);

    const { client } = createManualHost([launchedCard, remoteLaunchedCard]);
    const onOpenThread = vi.fn();
    const ctx = {
      activeThreadEnvironmentId: GOAT2_ENVIRONMENT_ID,
      onOpenThread,
    } as unknown as TimelineRowSharedState;

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
      cleanup = null;
    };

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
          createElement(
            TimelineRowCtx.Provider,
            { value: ctx },
            createElement(TurnThreadCardsRow, { row: cardsRow! }),
          ),
        ),
      );
    });

    expect(container.textContent).not.toContain("Not available in this app");
    const buttons = [...container.querySelectorAll<HTMLButtonElement>("button")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0]!.textContent).toContain("Launched Probe E2E");
    expect(buttons[0]!.textContent).toContain("Done");
    expect(buttons[0]!.textContent).toContain("E2E probe finished cleanly.");
    expect(buttons[1]!.textContent).toContain("Remote Studio Probe");
    expect(buttons[1]!.textContent).toContain("Working");
    expect(buttons[1]!.textContent).toContain("Started in this turn");

    act(() => buttons[1]!.click());
    // A remote thread opens by its machine-scoped key, as the sidebar opens it.
    expect(onOpenThread).toHaveBeenCalledWith(threadKey(remoteLaunchedCard.id, remoteLaunchedCard.machine));
  });

  it("supports remote card environmentIds in useQuietThreadShell and readThreadShell while rejecting mismatched environments", async () => {
    const remoteCard = makeCard("t-remote-env", "Remote Thread", {
      machine: { nodeId: "peer-b", name: "Mac Studio" },
      status: "running",
    });
    const { client, emit } = createManualHost([remoteCard]);
    const cardsSubId = client.getSnapshot().state.cardsSubId!;
    const matchingRef = scopeThreadRef(EnvironmentId.make("peer-b"), ThreadId.make(remoteCard.id));
    const mismatchedRef = scopeThreadRef(EnvironmentId.make("peer-c"), ThreadId.make(remoteCard.id));
    let seenMatch: string | null = null;
    let seenMismatch: string | null = null;

    function Probe() {
      const match = useQuietThreadShell(matchingRef);
      const mismatch = useQuietThreadShell(mismatchedRef);
      seenMatch = match ? `${match.environmentId}:${match.title}` : null;
      seenMismatch = mismatch ? `${mismatch.environmentId}:${mismatch.title}` : null;
      return createElement("div", null, seenMatch ?? "none");
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      client.close();
      container.remove();
      cleanup = null;
    };

    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as unknown as Parameters<typeof HostProvider>[0],
          createElement(Probe),
        ),
      );
    });

    expect(seenMatch).toBe("peer-b:Remote Thread");
    expect(seenMismatch).toBeNull();
    expect(readThreadShell(matchingRef)?.environmentId).toBe("peer-b");
    expect(readThreadShell(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(remoteCard.id)))?.environmentId).toBe(
      "peer-b",
    );
    expect(readThreadShell(mismatchedRef)).toBeNull();

    // The thread now lives on peer-c: cards are keyed by machine (L1 S2), so peer-b's card is removed and peer-c's
    // arrives -> the peer-b ref becomes null and the peer-c ref resolves.
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_removed", subId: cardsSubId, threadId: remoteCard.id, machine: remoteCard.machine!, cardSeq: 2 });
      emit({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...remoteCard,
          machine: { nodeId: "peer-c", name: "Mac Mini" },
          cardSeq: 2,
        },
      });
      await published;
    });

    expect(seenMatch).toBeNull();
    expect(seenMismatch).toBe("peer-c:Remote Thread");
  });
});
