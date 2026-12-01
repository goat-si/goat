// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../host/wire.ts";
import { setGoat2InboxSource } from "@v1/surfaces";
import { InboxBridge, isRemoteCard, waitsOnLocalPerson, waitsOnPerson } from "./InboxBridge.tsx";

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
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
};

const makeCard = (id: string, cardSeq: number, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "thread", id, `2026-12-01T00:00:${String(cardSeq % 60).padStart(2, "0")}Z`, {
    botId: null,
    parent: null,
    model: "m",
    cwd: "/tmp",
  }),
  cardSeq,
  ...patch,
});

afterEach(() => {
  setGoat2InboxSource(null);
  document.body.innerHTML = "";
  vi.useRealTimers();
});

describe("InboxBridge remote card guard", () => {
  it("classifies local vs remote waiting cards without breaking waitsOnPerson", () => {
    const localWaiting = makeCard("local-1", 1, { status: "needs_you", openAsks: 1 });
    const remoteWaiting = makeCard("remote-1", 2, {
      status: "needs_you",
      openAsks: 1,
      machine: { nodeId: "remote-1", name: "Worker 001" },
    });

    expect(waitsOnPerson(localWaiting)).toBe(true);
    expect(waitsOnPerson(remoteWaiting)).toBe(true);
    expect(isRemoteCard(localWaiting)).toBe(false);
    expect(isRemoteCard(remoteWaiting)).toBe(true);
    expect(waitsOnLocalPerson(localWaiting)).toBe(true);
    expect(waitsOnLocalPerson(remoteWaiting)).toBe(false);
  });

  it("never calls subscribe_thread / watchThread for 50 remote needs_you cards while still watching local needs_you cards", () => {
    vi.useFakeTimers();
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const watchSpy = vi.spyOn(client, "watchThread");
    transport.open();

    const sub = transport.sent.find(
      (f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards",
    )!;
    transport.emit({
      type: "card_changed",
      subId: sub.subId,
      card: makeCard("local-wait-1", 1, { status: "needs_you", openAsks: 1 }),
    });
    for (let i = 1; i <= 50; i++) {
      transport.emit({
        type: "card_changed",
        subId: sub.subId,
        card: makeCard(`remote-wait-${i}`, i + 1, {
          status: "needs_you",
          openAsks: 1,
          machine: { nodeId: `remote-${i}`, name: `Worker ${i}` },
        }),
      });
    }
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: 51 } });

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

    const threadSubs = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread",
    );
    expect(watchSpy).toHaveBeenCalledTimes(1);
    expect(watchSpy).toHaveBeenCalledWith("local-wait-1");
    expect(threadSubs.map((f) => f.threadId)).toEqual(["local-wait-1"]);

    // Additional remote needs_you churn must not trigger watchThread or subscribe_thread.
    act(() => {
      for (let i = 51; i <= 60; i++) {
        transport.emit({
          type: "card_changed",
          subId: sub.subId,
          card: makeCard(`remote-wait-${i}`, i + 1, {
            status: "needs_you",
            openAsks: 2,
            machine: { nodeId: `remote-${i}`, name: `Worker ${i}` },
          }),
        });
      }
      vi.advanceTimersByTime(50);
    });

    expect(watchSpy).toHaveBeenCalledTimes(1);
    expect(
      transport.sent
        .filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread")
        .map((f) => f.threadId),
    ).toEqual(["local-wait-1"]);

    act(() => {
      root.unmount();
    });
    container.remove();
    client.close();
  });
});
