// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopThreadPopoutRef, DesktopThreadPopoutsBridge } from "../env.d.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { localStorageOutbox, memoryStorage, Outbox, type OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { adoptThreadPopoutOutbox, startThreadPopoutOutboxAdoption, threadPopoutOutboxKey } from "./threadPopoutOutbox.ts";

const entry = (clientRequestId: string, status: OutboxEntry["status"], threadId = "t-pop"): OutboxEntry => ({
  clientRequestId,
  target: { threadId },
  text: "typed in the popout",
  mode: "followup",
  reqIds: status === "queued" ? [] : ["r-" + clientRequestId],
  status,
  error: null,
  createdAt: "2026-12-12T00:00:00.000Z",
});
let id = 0;
const ids = () => "main-" + id++;
const adopting = (outbox: Outbox) => ({ adoptOutboxEntries: (entries: ReadonlyArray<OutboxEntry>) => outbox.adopt(entries) });

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.states) cb("open"); }
  close() { this.state = "closed"; for (const cb of this.states) cb("closed"); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

afterEach(() => window.localStorage.clear());

describe("thread popout outboxes", () => {
  it("keeps a popout's messages apart from the main window's, and the main window takes them over when it closes", async () => {
    const main = new Outbox(localStorageOutbox(), ids);
    main.add({ threadId: "t-main" }, "typed in the main window", "followup");
    // The popout's own client saves its list under its own key: the main window's list is never overwritten.
    const ref: DesktopThreadPopoutRef = { threadId: "t-pop", machineId: "node-b" };
    const popout = new Outbox(localStorageOutbox(threadPopoutOutboxKey(ref)), () => "pop-1");
    popout.add({ threadId: "t-pop" }, "typed in the popout", "followup");
    expect(JSON.parse(window.localStorage.getItem("goat2.outbox.v1") ?? "[]")).toHaveLength(1);

    let closed: ((ref: DesktopThreadPopoutRef) => void) | undefined;
    const bridge: DesktopThreadPopoutsBridge = {
      open: vi.fn(), close: vi.fn(), dock: vi.fn(),
      list: vi.fn(async () => [ref]),
      onClosed: (listener) => {
        closed = listener;
        return () => (closed = undefined);
      },
    };
    const stop = startThreadPopoutOutboxAdoption(adopting(main), bridge);
    await Promise.resolve();
    expect(main.list().map((e) => e.text)).toEqual(["typed in the main window"]); // still open: still the popout's

    closed?.(ref);
    expect(main.list().map((e) => e.text)).toEqual(["typed in the main window", "typed in the popout"]);
    expect(window.localStorage.getItem(threadPopoutOutboxKey(ref))).toBeNull();
    expect(JSON.parse(window.localStorage.getItem("goat2.outbox.v1") ?? "[]")).toHaveLength(2);
    stop();
    expect(closed).toBeUndefined();
  });

  it("takes over, at start, the outboxes of popouts that closed while the main window was away", async () => {
    const gone: DesktopThreadPopoutRef = { threadId: "t-gone", machineId: null };
    const open: DesktopThreadPopoutRef = { threadId: "t-open", machineId: null };
    window.localStorage.setItem(threadPopoutOutboxKey(gone), JSON.stringify([entry("g-1", "sending", "t-gone"), { junk: true }]));
    window.localStorage.setItem(threadPopoutOutboxKey(open), JSON.stringify([entry("o-1", "queued", "t-open")]));
    const main = new Outbox(memoryStorage(), ids);
    const bridge: DesktopThreadPopoutsBridge = { open: vi.fn(), close: vi.fn(), dock: vi.fn(), list: vi.fn(async () => [open]) };
    startThreadPopoutOutboxAdoption(adopting(main), bridge);
    await Promise.resolve();
    await Promise.resolve();
    expect(main.list().map((e) => [e.clientRequestId, e.status])).toEqual([["g-1", "unconfirmed"]]);
    expect(window.localStorage.getItem(threadPopoutOutboxKey(gone))).toBeNull();
    expect(window.localStorage.getItem(threadPopoutOutboxKey(open))).not.toBeNull();
  });

  it("sends a message the popout still had queued once the main window's client takes it over", () => {
    const card = demoWorld().threads["t-main"]?.card;
    if (!card) throw new Error("demo thread missing");
    const t = new ScriptedTransport();
    const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
    t.open();
    const sub = t.sent.find((f) => f.type === "subscribe_cards");
    if (sub?.type !== "subscribe_cards") throw new Error("missing cards subscription");
    t.emit({ type: "card_changed", subId: sub.subId, card });
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: card.cardSeq } });
    client.watchThread(card.id);
    const ref: DesktopThreadPopoutRef = { threadId: card.id, machineId: null };
    window.localStorage.setItem(threadPopoutOutboxKey(ref), JSON.stringify([entry("pop-queued", "queued", card.id)]));

    expect(adoptThreadPopoutOutbox(client, threadPopoutOutboxKey(ref))).toBe(1);
    const inputs = t.sent.filter((f) => f.type === "send_input");
    expect(inputs).toEqual([expect.objectContaining({ type: "send_input", clientRequestId: "pop-queued", threadId: card.id, text: "typed in the popout" })]);
    expect(client.getSnapshot().outbox.map((e) => [e.clientRequestId, e.status])).toEqual([["pop-queued", "sending"]]);
  });
});
