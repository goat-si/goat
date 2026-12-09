// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { AtomRegistry as Registry } from "effect/reactivity";
import { threadKey } from "../../../host/threadIdentity.ts";
import { HostClient } from "../../../host/client.ts";
import { blankCard } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import type { ClientFrame, HostFrame, ThreadCard } from "../../../host/wire.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import { InboxBridge } from "../../../inbox/InboxBridge.tsx";
import { currentGoat2InboxSource, setGoat2InboxSource } from "./inbox/source.ts";
import { environmentCatalog } from "../connection/catalog.ts";
import { installTimelineHost } from "./timeline/hostItems.ts";
import { GOAT2_ENVIRONMENT_ID } from "./environment.ts";
import { SubagentElapsed } from "../components/chat/V2LifecycleRow.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() { this.state = "closed"; }
  open() { this.state = "open"; for (const cb of this.states) cb("open"); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const memoryStorage = () => {
  let entries: import("../../../host/outbox.ts").OutboxEntry[] = [];
  return { load: () => entries, save: (next: import("../../../host/outbox.ts").OutboxEntry[]) => { entries = next; } };
};

describe("100-machine v1 seam renderer perf defenses", () => {
  it("environmentCatalog.stateAtom ignores unrelated streaming deltas when connection phase is unchanged", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const uninstall = installTimelineHost(client);
    const registry = Registry.make();
    let updates = 0;
    const cancel = registry.subscribe(environmentCatalog.stateAtom(GOAT2_ENVIRONMENT_ID), () => {
      updates++;
    });

    const stop = client.watchThread("t-1");
    const tSub = transport.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread").at(-1)!;
    for (let i = 0; i < 25; i++) {
      transport.emit({ type: "text_append", subId: tSub.subId, threadId: "t-1", itemId: "a1", offset: i, text: "x" });
    }
    expect(updates).toBe(0);

    stop();
    cancel();
    uninstall();
    client.close();
  });

  it("SubagentElapsed shares one visibility-aware clock instead of creating N setIntervals", () => {
    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    setIntervalSpy.mockClear();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const startedAt = new Date(Date.now() - 5_000).toISOString();
    act(() => {
      root.render(
        createElement(
          "div",
          null,
          ...Array.from({ length: 10 }, (_, i) =>
            createElement(SubagentElapsed, {
              key: i,
              agent: { status: "running", startedAt, completedAt: null },
            }),
          ),
        ),
      );
    });
    expect(setIntervalSpy).toHaveBeenCalledTimes(0);

    act(() => { root.unmount(); });
    container.remove();
    setIntervalSpy.mockRestore();
  });

  it("InboxBridge does not republish inbox source when unrelated non-waiting cards churn", () => {
    vi.useFakeTimers();
    const card = (id: string, cardSeq: number, patch: Partial<ThreadCard> = {}): ThreadCard => ({
      ...blankCard(id, "thread", id, `2026-12-01T00:00:${String(cardSeq % 60).padStart(2, "0")}Z`, {
        botId: null,
        parent: null,
        model: "m",
        cwd: "/tmp",
      }),
      cardSeq,
      ...patch,
    });
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const sub = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    transport.emit({ type: "card_changed", subId: sub.subId, card: card("wait-1", 1, { status: "needs_you", openAsks: 1 }) });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: 1 } });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(InboxBridge),
        }),
      );
    });
    const before = currentGoat2InboxSource();
    // On a host serving subscribe_inbox nothing is watched; before its snapshot the waiting thread is a card row.
    expect(before.waiting).toEqual([]);
    expect(before.unwatched).toEqual(["wait-1"]);

    act(() => {
      for (let i = 2; i <= 31; i++) {
        transport.emit({ type: "card_changed", subId: sub.subId, card: card(`bg-${i}`, i, { status: "running" }) });
      }
      vi.advanceTimersByTime(50);
    });
    const after = currentGoat2InboxSource();
    expect(after).toBe(before);

    act(() => { root.unmount(); });
    container.remove();
    setGoat2InboxSource(null);
    client.close();
    vi.useRealTimers();
  });

  it("InboxBridge watches the oldest waits per owner scope and ignores non-waiting remote churn", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const sub = transport.sent.find((f) => f.type === "subscribe_cards")!;
    let seq = 0;
    const emit = (card: ThreadCard) => {
      transport.emit({ type: "card_changed", subId: sub.subId, card: { ...card, cardSeq: ++seq } });
    };
    const local = Array.from({ length: 201 }, (_, i): ThreadCard => {
      const at = new Date(Date.UTC(2026, 11, 1, 0, 0, i)).toISOString();
      return {
        ...blankCard(`wait-${i}`, "thread", `Wait ${i}`, at, { botId: null, parent: null, model: "m", cwd: "/tmp" }),
        status: "needs_you", openAsks: 1, needsYouAt: at,
      };
    });
    // Reuse the local thread IDs across 100 owners so dropping machine scope is observable.
    const remote = local.map((card, i) => ({
      ...card, machine: { nodeId: `remote-${i % 100}`, name: `Worker ${i % 100}` },
    }));
    const key = (card: ThreadCard) => threadKey(card.id, card.machine);
    const route = (card: ThreadCard) => [card.machine?.nodeId, card.id];
    const subscriptions = () => transport.sent
      .filter((frame) => frame.type === "subscribe_thread")
      .map((frame) => [frame.machine?.nodeId, frame.threadId]);
    emit(local[0]!);
    remote.slice(0, 50).forEach(emit);
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: seq } });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(InboxBridge),
        }),
      );
    });
    // The per-thread watches are the fallback for a host that refuses subscribe_inbox.
    expect(transport.sent.filter((frame) => frame.type === "subscribe_thread")).toEqual([]);
    const inboxSub = transport.sent.find((frame): frame is Extract<ClientFrame, { type: "subscribe_inbox" }> => frame.type === "subscribe_inbox");
    act(() => transport.emit({ type: "error", subId: inboxSub?.subId ?? "", code: "not_available", message: "older host" }));

    const initial = [local[0]!, ...remote.slice(0, 50)];
    expect(subscriptions()).toEqual(initial.map(route));
    expect(currentGoat2InboxSource().waiting).toEqual(initial.map(key));

    act(() => {
      remote.slice(50, 60).forEach(emit);
      vi.advanceTimersByTime(50);
    });
    const waiting = [local[0]!, ...remote.slice(0, 60)];
    expect(subscriptions()).toEqual(waiting.map(route));
    const listed = currentGoat2InboxSource();
    expect(listed.waiting).toEqual(waiting.map(key));

    const sentBeforeChurn = transport.sent.length;
    act(() => {
      for (const card of remote.slice(0, 30)) {
        emit({ ...card, id: `busy-${card.id}`, status: "running", openAsks: 0, needsYouAt: null });
      }
      vi.advanceTimersByTime(50);
    });
    expect(currentGoat2InboxSource()).toBe(listed);
    expect(transport.sent).toHaveLength(sentBeforeChurn);

    act(() => {
      // Newer cards arrive first. Each group's oldest 200 still get its watches.
      local.slice(1).reverse().forEach(emit);
      remote.slice(60).reverse().forEach(emit);
      vi.advanceTimersByTime(50);
    });
    const capped = currentGoat2InboxSource();
    const watched = [...local.slice(0, 200), ...remote.slice(0, 200)];
    expect(capped.waiting).toEqual(watched.map(key));
    expect([...(capped.unwatched ?? [])].sort()).toEqual([key(local[200]!), key(remote[200]!)].sort());
    const sent = subscriptions();
    expect(sent).toHaveLength(400);
    expect(sent).toEqual(expect.arrayContaining(watched.map(route)));

    act(() => { root.unmount(); });
    container.remove();
    setGoat2InboxSource(null);
    client.close();
    vi.useRealTimers();
  });
});
