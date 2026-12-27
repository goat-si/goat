// Owner 2026-11-30 (perf.md #14): a 10,000-card reset applies in 50 ms or less in the browser, and one card_changed among
// 10,000 re-renders one row in the same animation frame (the rest keep their card object).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { HostClient } from "./host/client.ts";
import { memoryStorage } from "./host/outbox.ts";
import { blankCard } from "./host/fakeHost.ts";
import { HostProvider, useHostSelector } from "./host/HostProvider.tsx";
import type { ClientFrame, HostFrame, ThreadCard } from "./host/wire.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
}

const N = 10_000;
const AT = "2026-11-30T00:00:00.000Z";
const card = (i: number, seq: number, title = "Thread " + i): ThreadCard =>
  ({ ...blankCard("t" + i, "user", title, AT, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/w" }), cardSeq: seq });
const frame = () => new Promise<void>((r) => requestAnimationFrame(() => r()));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("a 10,000-card reset applies in 50 ms or less in the browser", () => {
  const cards = Array.from({ length: N }, (_, i) => card(i, i + 1));
  let best = Infinity;
  for (let round = 0; round < 3; round++) {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const sub = transport.sent.findLast((f) => f.type === "subscribe_cards");
    if (!sub || sub.type !== "subscribe_cards") throw new Error("no subscribe_cards");
    const t0 = performance.now();
    transport.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "e2" } as HostFrame);
    for (const c of cards) transport.emit({ type: "card_changed", subId: sub.subId, card: c });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e2", cardSeq: N } });
    const snap = client.getSnapshot();
    best = Math.min(best, performance.now() - t0);
    expect(Object.keys(snap.state.cards)).toHaveLength(N);
  }
  expect(best).toBeLessThanOrEqual(50);
});

it("one card_changed among 10,000 re-renders one row", async () => {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  const sub = transport.sent.findLast((f) => f.type === "subscribe_cards");
  if (!sub || sub.type !== "subscribe_cards") throw new Error("no subscribe_cards");
  const subId = sub.subId;
  transport.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: "e2" } as HostFrame);
  for (let i = 0; i < N; i++) transport.emit({ type: "card_changed", subId, card: card(i, i + 1) });
  transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e2", cardSeq: N } });

  const renders = new Map<string, number>();
  function Row({ id }: { id: string }) {
    const c = useHostSelector((s) => s.state.cards[id], Object.is);
    renders.set(id, (renders.get(id) ?? 0) + 1);
    return <li>{c?.title}</li>;
  }
  function List() {
    const ids = useHostSelector((s) => Object.keys(s.state.cards));
    return <ul>{ids.map((id) => <Row key={id} id={id} />)}</ul>;
  }
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}><List /></HostProvider>));
  expect(el.querySelectorAll("li")).toHaveLength(N);
  renders.clear();

  await act(async () => {
    transport.emit({ type: "card_changed", subId, card: card(42, N + 1, "Renamed") });
    // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
    await new Promise((resolve) => setTimeout(resolve, 170));
    await frame();
  });
  expect(el.querySelectorAll("li")[42]!.textContent).toBe("Renamed");
  expect([...renders.entries()]).toEqual([["t42", 1]]);
  await act(async () => root.unmount());
  el.remove();
});
