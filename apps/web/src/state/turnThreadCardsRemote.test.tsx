// @vitest-environment jsdom
// A thread a turn started on another machine (thread.launch with a host, over Pen 2) keeps that machine on its card,
// shows the live card the host relays for it, and opens it the way the sidebar opens a remote thread.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { AsyncResult, Atom } from "effect/reactivity";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, LogLine } from "../host/wire.ts";
import { item, line } from "../host/fakeHost.ts";
import { TurnThreadCardsRow } from "../components/chat/TurnThreadCards.tsx";
import { TimelineRowCtx, type TimelineRowSharedState } from "../components/chat/timelineRowContext.ts";
import { deriveMessagesTimelineRows, type MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import type { TurnThreadTarget } from "../components/chat/turnThreadTargets.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { lookupTurnThreadCard, TurnThreadContextNode } from "./turnThreadCardPlace.ts";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type CardsRow = Extract<MessagesTimelineRow, { kind: "thread-cards" }>;
const STUDIO = { nodeId: "peer-b", name: "Mac Studio" };

function card(id: string, title: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id, kind: "user", botId: null, title, projectId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/Users/dev/goat2" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
    followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-01T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
    ...overrides,
  } as ThreadCard;
}

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  vi.restoreAllMocks();
});

function renderCards(
  cards: ReadonlyArray<ThreadCard>,
  targets: readonly TurnThreadTarget[],
  environmentId: string = GOAT2_ENVIRONMENT_ID,
  turnItemSource?: TimelineRowSharedState["turnItemSource"],
  timelineNodeId: string | null = null,
) {
  const sent: ClientFrame[] = [];
  const listeners = new Set<(frame: HostFrame) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => void sent.push(frame),
    close() {},
    onState: () => () => {},
    onFrame: (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  };
  // Cards are held under their machine-scoped key (L1 S2), so one id on two machines stays two cards.
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards: Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c])), bots: {} }), save: () => {} },
    demo: null,
  });
  const onOpenThread = vi.fn();
  const ctx = { activeThreadEnvironmentId: environmentId, onOpenThread, turnItemSource } as unknown as TimelineRowSharedState;
  const row: CardsRow = { kind: "thread-cards", id: "cards-1", createdAt: "2026-12-01T12:00:00.000Z", runId: "r1", targets } as CardsRow;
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
        createElement(TurnThreadContextNode.Provider, { value: timelineNodeId },
          createElement(TimelineRowCtx.Provider, { value: ctx }, createElement(TurnThreadCardsRow, { row }))),
      ),
    );
  });
  const emit = (frame: HostFrame) => {
    for (const cb of listeners) cb(frame);
  };
  return { container, onOpenThread, sent, client, emit };
}

// Card frames publish on a timer; wait (bounded) for the client's own cards publish instead of a fixed sleep.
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

const interestFrames = (sent: ReadonlyArray<ClientFrame>) =>
  sent.map((frame) => JSON.stringify(frame)).filter((frame) => frame.includes("set_machine_interest"));

describe("turn thread cards for a thread on another machine", () => {
  it("keeps the machine a remote thread.launch named on the turn's card target", () => {
    const at = (s: number) => new Date(Date.parse("2026-12-01T12:00:00.000Z") + s * 1000).toISOString();
    const lines: LogLine[] = [
      line(1, at(1), { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "Launch it on the studio", clientRequestId: "cr-1" }),
      line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      // The host records the remote launch as a thread_created item, which carries no machine of its own...
      line(3, at(3), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "launch:corr-1", at(3), {
          type: "thread_created", targetThreadId: "t-remote", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "gpt-6",
        } as never),
      }),
      // ...and the tool result names the peer (remote_dispatch.rs launch_on_remote_peer: host + peerNodeId).
      line(4, at(4), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "call-1", at(4), {
          type: "dynamic_tool", toolName: "goat_thread_launch",
          input: { title: "Studio probe", host: "Mac Studio", message: "go" },
          output: { threadId: "t-remote", runId: "rr-1", host: "Mac Studio", peerNodeId: "peer-b" },
        } as never),
      }),
      // A local launch's result names this machine without a peer node id: the thread is here.
      line(5, at(5), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "launch:corr-2", at(5), {
          type: "thread_created", targetThreadId: "t-local", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "gpt-6",
        } as never),
      }),
      line(6, at(6), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "call-2", at(6), {
          type: "dynamic_tool", toolName: "goat_thread_launch",
          input: { title: "Local probe", host: "This Mac", message: "go" },
          output: { threadId: "t-local", runId: "rr-2", host: "This Mac" },
        } as never),
      }),
      // Two different threads with one id: a local send and a send to the studio stay two cards.
      line(7, at(7), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "call-3", at(7), {
          type: "dynamic_tool", toolName: "goat_thread_send",
          input: { threadId: "t-same", text: "hi" },
          output: { threadId: "t-same", messageId: "m-1" },
        } as never),
      }),
      line(8, at(8), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "call-4", at(8), {
          type: "dynamic_tool", toolName: "goat_thread_send",
          input: { threadId: "t-same", text: "hi", host: "Mac Studio" },
          output: { threadId: "t-same", messageId: "m-2", host: "Mac Studio" },
        } as never),
      }),
      line(9, at(9), {
        type: "item.completed", runId: "r1", engineLocator: null,
        item: item("t-parent", "r1", "a1", at(9), { type: "assistant_message", messageId: "m-a1", text: "Started it on the studio.", streaming: false } as never),
      }),
      line(10, at(10), { type: "run.finished", runId: "r1", outcome: "completed" }),
    ];
    const projected = projectGoat2Thread({ threadId: "t-parent", lines, streaming: {} });
    const rows = deriveMessagesTimelineRows({
      timelineEntries: deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] }),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      expandedRunIds: new Set(),
    });
    const cardsRow = rows.find((r): r is CardsRow => r.kind === "thread-cards");
    // Each send also carries what it said (botCrossThread.test.ts).
    expect(cardsRow?.targets.map(({ sentText: _sentText, ...target }) => target)).toEqual([
      { threadId: "t-remote", title: "Studio probe", via: "launch", host: "Mac Studio", nodeId: "peer-b" },
      { threadId: "t-local", title: "Local probe", via: "launch", host: null, nodeId: null },
      { threadId: "t-same", title: null, via: "send", host: null, nodeId: null },
      { threadId: "t-same", title: null, via: "send", host: "Mac Studio", nodeId: null },
    ]);
  });

  it("shows a relayed remote card's live title and status and opens it by its machine-scoped key", () => {
    const byNode = card("t-remote", "Remote Studio Probe", { machine: STUDIO, status: "running" });
    const byLabel = card("t-remote-2", "Second Studio Probe", { machine: STUDIO, status: "idle", latestAnswerExcerpt: "All green." });
    const { container, onOpenThread } = renderCards([byNode, byLabel], [
      { threadId: byNode.id, title: "Studio probe", via: "launch", host: "Mac Studio", nodeId: "peer-b" },
      // An older result without peerNodeId: the label resolves to the machine as the host does (name, any case).
      { threadId: byLabel.id, title: null, via: "send", host: "mac studio", nodeId: null },
    ]);

    expect(container.textContent).not.toContain("Not available in this app");
    expect(container.textContent).not.toContain("open it from that machine");
    const buttons = [...container.querySelectorAll<HTMLButtonElement>("button")];
    expect(buttons).toHaveLength(2);
    expect(buttons[0]!.textContent).toContain("Remote Studio Probe");
    expect(buttons[0]!.textContent).toContain("Working");
    expect(buttons[0]!.textContent).toContain("Mac Studio");
    expect(buttons[1]!.textContent).toContain("Second Studio Probe");
    expect(buttons[1]!.textContent).toContain("Done");
    expect(buttons[1]!.textContent).toContain("All green.");

    act(() => buttons[0]!.click());
    act(() => buttons[1]!.click());
    expect(onOpenThread.mock.calls).toEqual([[threadKey(byNode.id, STUDIO)], [threadKey(byLabel.id, STUDIO)]]);
  });

  it("explains plainly when the machine is unknown or its card has not reached this app", () => {
    const other = card("t-other", "Other studio thread", { machine: STUDIO });
    // A same-id card on this machine is a different thread: a target on another machine never opens it.
    const local = card("t-ssh", "A local thread");
    const { container, onOpenThread, sent } = renderCards([other, local], [
      { threadId: "t-ssh", title: "SSH box job", via: "launch", host: "build-ssh-1", nodeId: null },
      { threadId: "t-missing", title: "Studio job", via: "launch", host: "Mac Studio", nodeId: "peer-b" },
    ]);

    expect(container.querySelectorAll("button")).toHaveLength(0);
    expect(container.textContent).toContain("SSH box job");
    expect(container.textContent).toContain("On build-ssh-1 · that machine isn't connected to this app");
    expect(container.textContent).not.toContain("A local thread");
    expect(container.textContent).toContain("Studio job");
    expect(container.textContent).toContain("On Mac Studio · can't reach it from here right now");
    expect(container.textContent).not.toContain("Not available in this app");
    expect(onOpenThread).not.toHaveBeenCalled();
    // While its card is missing, the card asks the host to link that machine so the card can arrive.
    expect(interestFrames(sent).some((frame) => frame.includes("peer-b") && frame.includes("visible"))).toBe(true);
  });

  it("in a thread on another machine, a child it started there (no host) opens on that machine, never a same-id card here", () => {
    // Owner bug 2026-12-04: a lane on the studio started a review task; from this Mac its card must open on the studio.
    const review = card("t-review", "Review round 1", { machine: STUDIO, status: "running", parent: { threadId: "t-lane", byItemId: "call-1" } as never });
    const sameIdHere = card("t-review", "A local thread with the same id");
    const { container, onOpenThread } = renderCards([review, sameIdHere], [
      { threadId: "t-review", title: "Review", via: "launch", host: null, nodeId: null },
    ], STUDIO.nodeId);
    const button = container.querySelector<HTMLButtonElement>("button");
    expect(button?.textContent).toContain("Review round 1");
    expect(container.textContent).not.toContain("A local thread with the same id");
    act(() => button!.click());
    expect(onOpenThread.mock.calls).toEqual([[threadKey("t-review", STUDIO)]]);
  });

  it("as the timeline draws it (this host's environment, the thread's machine from the seam), a child it started opens on that machine", () => {
    // Review #4697 fix-forward: the timeline names every thread's environment as this host's; the seam's
    // TurnThreadContextNode carries the open thread's machine, so a same-id local card is never the one the card opens.
    const review = card("t-review", "Review round 1", { machine: STUDIO, status: "running" });
    const sameIdHere = card("t-review", "A local thread with the same id");
    const { container, onOpenThread } = renderCards([review, sameIdHere], [
      { threadId: "t-review", title: "Review", via: "launch", host: null, nodeId: null },
    ], GOAT2_ENVIRONMENT_ID, undefined, STUDIO.nodeId);
    const button = container.querySelector<HTMLButtonElement>("button");
    expect(button?.textContent).toContain("Review round 1");
    act(() => button!.click());
    expect(onOpenThread.mock.calls).toEqual([[threadKey("t-review", STUDIO)]]);
  });

  it("in a thread on another machine, a child whose card has not arrived links that machine and says where it is", () => {
    const lane = card("t-lane", "Lane", { machine: STUDIO });
    const { container, onOpenThread, sent } = renderCards([lane], [
      { threadId: "t-gate", title: "Gate runner", via: "launch", host: null, nodeId: null },
    ], STUDIO.nodeId);
    expect(container.querySelectorAll("button")).toHaveLength(0);
    expect(container.textContent).toContain("On Mac Studio · can't reach it from here right now");
    expect(container.textContent).not.toContain("Not available in this app");
    expect(onOpenThread).not.toHaveBeenCalled();
    expect(interestFrames(sent).some((frame) => frame.includes("peer-b") && frame.includes("visible"))).toBe(true);
  });

  it("opens a card whose launch names the peer by a Pen 2 id the cards hold under another id, by its host label", () => {
    // Field P0 (IMG_3258): thread.launch returns the peer's Pen 2 node id; the host relays cc-05 under its device id.
    const cc05 = { nodeId: "ea3c9060-f863-4622-b886-8db4bf74a236", name: "cc-05" };
    const lane = card("t-cc05", "Lane on cc-05", { machine: cc05, status: "running" });
    const { container, onOpenThread } = renderCards([lane], [
      { threadId: "t-cc05", title: "Lane", via: "launch", host: "cc-05", nodeId: "dkekf3ogccyrvukqhztjz2drwq" },
    ]);
    expect(container.textContent).not.toContain("can't reach it from here right now");
    const button = container.querySelector<HTMLButtonElement>("button");
    expect(button?.textContent).toContain("Lane on cc-05");
    act(() => button!.click());
    expect(onOpenThread.mock.calls).toEqual([[threadKey("t-cc05", cc05)]]);
  });

  it("names no machine when a Pen 2 id is unknown and two machines share its host label", () => {
    const onStudio = card("t-dup", "Studio copy", { machine: STUDIO });
    const onMini = card("t-x", "Mini thread", { machine: { nodeId: "peer-c", name: "mac studio" } });
    const { container, onOpenThread } = renderCards([onStudio, onMini], [
      { threadId: "t-dup", title: "Which studio", via: "launch", host: "Mac Studio", nodeId: "pen-unknown" },
    ]);
    expect(container.querySelectorAll("button")).toHaveLength(0);
    expect(container.textContent).toContain("On Mac Studio · more than one machine has that name");
    expect(onOpenThread).not.toHaveBeenCalled();
  });

  it("names no machine when two machines share the host label", () => {
    const onStudio = card("t-dup", "Studio copy", { machine: STUDIO });
    const onMini = card("t-x", "Mini thread", { machine: { nodeId: "peer-c", name: "mac studio" } });
    const { container, onOpenThread } = renderCards([onStudio, onMini], [
      { threadId: "t-dup", title: "Which studio", via: "send", host: "Mac Studio", nodeId: null },
    ]);
    expect(container.querySelectorAll("button")).toHaveLength(0);
    expect(container.textContent).toContain("On Mac Studio · more than one machine has that name");
    expect(onOpenThread).not.toHaveBeenCalled();
  });

  it("keeps the remote machine linked while its card is shown, so the card follows the thread live", async () => {
    const other = card("t-other", "Other studio thread", { machine: STUDIO });
    const { container, sent, client, emit } = renderCards([other], [
      { threadId: "t-live", title: "Live probe", via: "launch", host: "Mac Studio", nodeId: "peer-b" },
    ]);
    const cardsSubId = client.getSnapshot().state.cardsSubId!;
    expect(container.textContent).toContain("On Mac Studio · can't reach it from here right now");

    const live = card("t-live", "Live probe on the studio", { machine: STUDIO, status: "running", cardSeq: 1 });
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId: cardsSubId, card: live });
      await published;
    });
    expect(container.querySelector("button")?.textContent).toContain("Live probe on the studio");
    expect(container.querySelector("button")?.textContent).toContain("Working");

    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId: cardsSubId, card: { ...live, status: "idle", latestAnswerExcerpt: "Finished on the studio.", cardSeq: 2 } });
      await published;
    });
    expect(container.querySelector("button")?.textContent).toContain("Done");
    expect(container.querySelector("button")?.textContent).toContain("Finished on the studio.");
    // The hold never fell back to summary while the card was on screen (summary detaches the machine's link).
    const frames = interestFrames(sent);
    expect(frames.some((frame) => frame.includes("peer-b") && frame.includes("visible"))).toBe(true);
    expect(frames.some((frame) => frame.includes("summary"))).toBe(false);
  });

  it("P2-11: resolves a remote thread's delegation back to this local host when fleet identifies the local machine, with zero self-interest", async () => {
    const localChild = card("t-local-child", "Local Child Task", { status: "running" });
    const studioParent = card("t-studio-parent", "Studio Parent", { machine: STUDIO });
    const { container, onOpenThread, sent, emit } = renderCards(
      [localChild, studioParent],
      [
        // Studio delegated back to this local MacBook Pro, naming it by Pen 2 node id + host label.
        { threadId: "t-local-child", title: "Local Child", via: "launch", host: "MacBook Pro", nodeId: "pen-local-base32" },
      ],
      STUDIO.nodeId,
    );
    const summarySub = sent.find((frame): frame is Extract<ClientFrame, { type: "subscribe_fleet_summary" }> => frame.type === "subscribe_fleet_summary");
    if (summarySub) {
      await act(async () => {
        emit({ type: "error", subId: summarySub.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame);
      });
    }
    const fleetSub = sent.find((frame): frame is Extract<ClientFrame, { type: "subscribe_fleet" }> => frame.type === "subscribe_fleet");
    expect(fleetSub).toBeDefined();
    await act(async () => {
      emit({
        type: "fleet",
        subId: fleetSub!.subId,
        snapshot: {
          localNodeId: "node-local",
          machines: [
            { status: { machine: { nodeId: "node-local", name: "MacBook Pro" }, state: "online" } },
            { status: { machine: STUDIO, state: "online" } },
          ],
        },
      } as unknown as HostFrame);
    });
    const button = container.querySelector<HTMLButtonElement>("button");
    expect(button?.textContent).toContain("Local Child Task");
    expect(button?.textContent).toContain("Working");
    expect(container.textContent).not.toContain("can't reach it from here right now");
    act(() => button!.click());
    expect(onOpenThread.mock.calls).toEqual([["t-local-child"]]);
    expect(interestFrames(sent).some((frame) => frame.includes("node-local"))).toBe(false);
  });

  it("P2-11: ignores whitespace-only host labels so blank-named machines are never matched", () => {
    const blankMachine = { nodeId: "peer-blank", name: "   " };
    const cards = {
      [threadKey("t-ws", blankMachine)]: card("t-ws", "Blank Machine Card", { machine: blankMachine }),
    };
    expect(lookupTurnThreadCard(cards, { threadId: "t-ws", host: "   ", nodeId: null })).toEqual({
      key: null,
      machine: null,
      ambiguous: false,
    });
    expect(lookupTurnThreadCard(cards, { threadId: "t-ws", host: "   ", nodeId: "pen-other" })).toEqual({
      key: null,
      machine: { nodeId: "pen-other", name: "pen-other" },
      ambiguous: false,
    });
  });

  it("P2-11: lookupTurnThreadCard handles local host nodeId, name, and local-vs-remote name ambiguity", () => {
    const localMachine = { nodeId: "node-local", name: "MacBook Pro" };
    const cards = {
      "t-here": card("t-here", "Here"),
      [threadKey("t-here", STUDIO)]: card("t-here", "On Studio", { machine: STUDIO }),
    };
    const known = { localNodeId: "node-local", machines: [localMachine, STUDIO] };
    expect(lookupTurnThreadCard(cards, { threadId: "t-here", host: "MacBook Pro", nodeId: "node-local" }, STUDIO.nodeId, known)).toEqual({
      key: "t-here",
      machine: null,
      ambiguous: false,
    });
    expect(lookupTurnThreadCard(cards, { threadId: "t-here", host: "macbook pro", nodeId: null }, STUDIO.nodeId, known)).toEqual({
      key: "t-here",
      machine: null,
      ambiguous: false,
    });
    // Fail closed when local host and a remote peer share the same display name.
    const twinRemote = { nodeId: "peer-mbp", name: "macbook pro" };
    const ambiguousKnown = { localNodeId: "node-local", machines: [localMachine, twinRemote] };
    expect(lookupTurnThreadCard(cards, { threadId: "t-here", host: "MacBook Pro", nodeId: "pen-unknown" }, STUDIO.nodeId, ambiguousKnown)).toEqual({
      key: null,
      machine: null,
      ambiguous: true,
    });
    expect(lookupTurnThreadCard(cards, { threadId: "t-here", host: "MacBook Pro", nodeId: null }, STUDIO.nodeId, ambiguousKnown)).toEqual({
      key: null,
      machine: null,
      ambiguous: true,
    });
  });
});

// What a reloaded turn holds (owner bug 2026-12-05, Antigravity on mbp-hub launching on cc-03): the host keeps every tool
// output out of the log (thread-store blob.rs prepare_item), so the launch call carries only outputOmitted and its
// compact metadata (the thread id, never host or peerNodeId), and the thread_created item names no machine either.
describe("turn thread cards after a reload, when the log kept no tool output", () => {
  const at = (s: number) => new Date(Date.parse("2026-12-05T08:00:00.000Z") + s * 1000).toISOString();
  const storedLines = (): LogLine[] => [
    line(1, at(1), { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "Dispatch the fix", clientRequestId: "cr-1" }),
    line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["in-1"], generation: 1, engineRef: null }),
    line(3, at(3), {
      type: "item.completed", runId: "r1", engineLocator: null,
      item: { ...item("t-parent", "r1", "launch:corr-1", at(3), {
        type: "thread_created", targetThreadId: "t-remote", targetRunId: null, targetProviderInstanceId: "codex", targetModel: "claude",
      } as never), title: "P0 Fix" } as never,
    }),
    // Antigravity's goat_call as the ACP engine records it: the target path only, and the output left to its blob.
    line(4, at(4), {
      type: "item.completed", runId: "r1", engineLocator: null,
      item: item("t-parent", "r1", "call-1", at(4), {
        type: "dynamic_tool", toolName: "goat.goat_call", input: { path: "thread.launch" },
        outputOmitted: true, outputMeta: { threadId: "t-remote" },
      } as never),
    }),
    // A remote task.create through Antigravity's own spelling of the tool: its thread is on the studio too.
    line(5, at(5), {
      type: "item.completed", runId: "r1", engineLocator: null,
      item: item("t-parent", "r1", "call-2", at(5), {
        type: "dynamic_tool", toolName: "mcp_goat_goat_call", input: { path: "task.create" },
        outputOmitted: true, outputMeta: { threadId: "t-task", taskId: "task-1" },
      } as never),
    }),
    line(6, at(6), {
      type: "item.completed", runId: "r1", engineLocator: null,
      item: item("t-parent", "r1", "a1", at(6), { type: "assistant_message", messageId: "m-a1", text: "Dispatched.", streaming: false } as never),
    }),
    line(7, at(7), { type: "run.finished", runId: "r1", outcome: "completed" }),
  ];
  const storedCardsRow = () => {
    const projected = projectGoat2Thread({ threadId: "t-parent", lines: storedLines(), streaming: {} });
    const rows = deriveMessagesTimelineRows({
      timelineEntries: deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] }),
      isWorking: false,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      expandedRunIds: new Set(),
    });
    return rows.find((r): r is CardsRow => r.kind === "thread-cards");
  };
  // What get_turn_item answers for a call: the host restores its kept output (commands.rs get_turn_item).
  const keptCall = (id: string, path: string, output: Record<string, unknown>) =>
    ({ id, type: "dynamic_tool", status: "completed", toolName: "goat.goat_call", input: { path }, output }) as never;
  const keptSource = (kept: Record<string, unknown>) => {
    const asked: string[] = [];
    const detail = (input: { readonly itemId: string }) => {
      asked.push(input.itemId);
      return Atom.make(AsyncResult.success({ item: kept[input.itemId] ?? null } as never));
    };
    return { asked, source: { detail, commandOutput: () => Atom.make(AsyncResult.initial()) } as never };
  };

  it("keeps the call whose kept output names the machine on each thread the turn started", () => {
    const targets = storedCardsRow()?.targets ?? [];
    expect(targets.map(({ threadId, title, via, host, nodeId }) => ({ threadId, title, via, host, nodeId }))).toEqual([
      { threadId: "t-remote", title: "P0 Fix", via: "launch", host: null, nodeId: null },
      { threadId: "t-task", title: null, via: "launch", host: null, nodeId: null },
    ]);
    expect(targets.map((target) => target.result?.item.id)).toEqual(["call-1", "call-2"]);
  });

  it("reads the kept output when the thread is not here, links its machine and shows the card when it arrives", async () => {
    const targets = storedCardsRow()?.targets ?? [];
    const { asked, source } = keptSource({
      "call-1": keptCall("call-1", "thread.launch", { threadId: "t-remote", runId: "rr-1", host: "Mac Studio", peerNodeId: "peer-b" }),
      "call-2": keptCall("call-2", "task.create", { taskId: "task-1", threadId: "t-task", host: "Mac Studio", peerNodeId: "peer-b" }),
    });
    const { container, sent, client, emit, onOpenThread } = renderCards([], targets, GOAT2_ENVIRONMENT_ID, source);
    expect(asked).toEqual(["call-1", "call-2"]);
    // The machine is named and asked to link, so its cards can arrive; never "not available in this app".
    expect(container.textContent).toContain("On Mac Studio · can't reach it from here right now");
    expect(container.textContent).not.toContain("Not available in this app");
    expect(interestFrames(sent).some((frame) => frame.includes("peer-b") && frame.includes("visible"))).toBe(true);

    const cardsSubId = client.getSnapshot().state.cardsSubId!;
    await act(async () => {
      const published = nextPublish(client);
      emit({ type: "card_changed", subId: cardsSubId, card: card("t-remote", "P0 Fix on the studio", { machine: STUDIO, status: "running" }) });
      await published;
    });
    const button = container.querySelector<HTMLButtonElement>("button");
    expect(button?.textContent).toContain("P0 Fix on the studio");
    expect(button?.textContent).toContain("Working");
    act(() => button!.click());
    expect(onOpenThread.mock.calls).toEqual([[threadKey("t-remote", STUDIO)]]);
  });

  it("does not read the kept output of a thread held on this machine", () => {
    const targets = storedCardsRow()?.targets ?? [];
    const { asked, source } = keptSource({});
    const { container } = renderCards([card("t-remote", "Here"), card("t-task", "Task here")], targets, GOAT2_ENVIRONMENT_ID, source);
    expect(asked).toEqual([]);
    expect(container.querySelectorAll("button")).toHaveLength(2);
  });
});

