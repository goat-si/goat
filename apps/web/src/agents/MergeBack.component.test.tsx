// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { blankCard } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { V1AgentsDetailsSection } from "./V1AgentsDetailsSection.tsx";
import { MergeBackControl } from "./MergeBackControl.tsx";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { createTurnMemoryViewScheduler, timelineMemoryKey, TurnMemoryViewContext, UserMessageTurnMemory } from "../components/chat/TurnMemoryDetails.tsx";
import type { TimelineRow } from "../components/chat/timelineRowContext.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
class RecordingTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  listeners = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.listeners) cb(frame); }
  close() {}
}

it("merges a completed fork run into its recorded origin and opens it after success", async () => {
  const transport = new RecordingTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const card = { ...blankCard("fork", "user", "Fork", "2026-12-01T00:00:00Z", { model: "m", cwd: "/" } as unknown as Parameters<typeof blankCard>[4]), forkedFrom: { threadId: "origin", seq: 1, runId: null } };
  const onOpenThread = vi.fn();
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  try {
    act(() => { client.watchThread("fork"); });
    const sub = transport.sent.find((f) => f.type === "subscribe_thread");
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing thread subscription");
    act(() => {
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: "fork", line: { v: 1, seq: 1, at: "2026-12-01T00:00:00Z", type: "run.finished", runId: "run-1", outcome: "completed" } } as unknown as HostFrame);
      transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "fork", cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);
      root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1AgentsDetailsSection threadId="fork" card={card} cards={{ fork: card }} onOpenThread={onOpenThread} /></HostProvider>);
    });
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.includes("Merge back"));
    expect(button).toBeDefined();
    await act(async () => { button!.click(); });
    const sent = transport.sent.find((f) => f.type === "merge_back");
    expect(sent).toMatchObject({ threadId: "fork", targetThreadId: "origin", runId: "run-1" });
    if (!sent || sent.type !== "merge_back") throw new Error("missing merge");
    await act(async () => { transport.emit({ type: "command_result", reqId: sent.reqId, ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "May have completed", retryable: false } } as unknown as HostFrame); });
    expect(container.textContent).toContain("May have completed");
    await act(async () => { button!.click(); });
    const retry = transport.sent.filter((f) => f.type === "merge_back").at(-1);
    expect(retry).toMatchObject({ clientRequestId: sent.clientRequestId, threadId: "fork", targetThreadId: "origin", runId: "run-1" });
    if (!retry || retry.type !== "merge_back") throw new Error("missing retry");
    await act(async () => { transport.emit({ type: "command_result", reqId: retry.reqId, ok: true } as unknown as HostFrame); });
    expect(onOpenThread).toHaveBeenCalledWith("origin");
    await act(async () => {
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: "fork", line: {
        v: 1, seq: 2, at: "2026-12-01T00:01:00Z", type: "run.finished", runId: "later", outcome: "failed",
      } } as unknown as HostFrame);
      transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "fork", cursor: { epoch: "e1", seq: 2 } } as unknown as HostFrame);
    });
    await vi.waitFor(() => {
      expect(client.getSnapshot().state.threads.fork?.lines.at(-1)?.seq).toBe(2);
      const merge = [...container.querySelectorAll("button")].find(item => item.textContent?.includes("Merge back"));
      expect(merge?.matches(":disabled, [aria-disabled=true]")).toBe(true);
    });
  } finally { act(() => root.unmount()); container.remove(); client.close(); }
});

it("loads and displays the remote fork's projected turn memory despite colliding local ids", async () => {
  const transport = new RecordingTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const machine = { nodeId: "peer-memory", name: "Peer" };
  const key = threadKey("fork", machine);
  const scheduler = createTurnMemoryViewScheduler(client);
  const row = { kind: "message", id: "row", showMemoryWork: true, message: { id: "message", role: "user", text: "hello", runId: "run" }, projectedItem: { sourceThreadId: "fork", sourceItemId: "item", item: { threadId: "fork" } } } as unknown as Extract<TimelineRow, { kind: "message" }>;
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  try {
    const status = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (!status || status.type !== "subscribe_host_status") throw new Error("missing status subscription");
    act(() => {
      transport.emit({ type: "host_status", subId: status.subId, remoteMergeAndReceipts: true } as unknown as HostFrame);
      scheduler.beginView(key);
      root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><TimelineThreadContext.Provider value={key}><TurnMemoryViewContext.Provider value={scheduler}><UserMessageTurnMemory row={row} /></TurnMemoryViewContext.Provider></TimelineThreadContext.Provider></HostProvider>);
      scheduler.updateVisible([timelineMemoryKey(row, client, key)!]);
    });
    await act(async () => {});
    const request = transport.sent.find((f) => f.type === "memory_turn_receipt");
    expect(request).toMatchObject({ threadId: "fork", machine: { nodeId: "peer-memory" }, turnId: "run" });
    if (!request || request.type !== "memory_turn_receipt") throw new Error("missing receipt request");
    await act(async () => { transport.emit({ type: "command_result", reqId: request.reqId, ok: true, value: { memoryTurnReceipt: { threadId: "fork", turnId: "run", updatedAt: "2026-12-01T00:00:00Z", entries: [{ id: "m", kind: "recalled", excerpt: "Owner memory", recordedAt: "2026-12-01T00:00:00Z" }] } } } as unknown as HostFrame); });
    expect(container.textContent).toContain("Recalled 1 memory");
    act(() => container.querySelector<HTMLElement>('[data-turn-memory="recalled"] [role=button]')?.click());
    expect(container.textContent).toContain("Owner memory");
  } finally { act(() => { scheduler.endView(); root.unmount(); }); container.remove(); client.close(); }
});

it("merges and returns to the remote origin even when local ids collide", async () => {
  const transport = new RecordingTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const machine = { nodeId: "peer", name: "Peer" };
  const card = { ...blankCard("fork", "user", "Remote fork", "2026-12-01T00:00:00Z", { model: "m", cwd: "/" } as unknown as Parameters<typeof blankCard>[4]), machine, forkedFrom: { threadId: "origin", seq: 1, runId: null } };
  const localFork = blankCard("fork", "user", "Local fork", "2026-12-01T00:00:00Z", { model: "m", cwd: "/" } as unknown as Parameters<typeof blankCard>[4]);
  const localOrigin = blankCard("origin", "user", "Local origin", "2026-12-01T00:00:00Z", { model: "m", cwd: "/" } as unknown as Parameters<typeof blankCard>[4]);
  const key = threadKey(card.id, machine);
  const onOpenThread = vi.fn();
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  try {
    const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
    const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status");
    if (!cardsSub || cardsSub.type !== "subscribe_cards" || !statusSub || statusSub.type !== "subscribe_host_status") throw new Error("missing subscriptions");
    await act(async () => {
      for (const c of [card, localFork, localOrigin]) transport.emit({ type: "card_changed", subId: cardsSub.subId, card: c } as unknown as HostFrame);
      transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } } as unknown as HostFrame);
      transport.emit({ type: "host_status", subId: statusSub.subId, remoteMergeAndReceipts: false } as unknown as HostFrame);
      await Promise.resolve();
    });
    act(() => { client.watchThread(key); });
    const sub = transport.sent.find((f) => f.type === "subscribe_thread" && f.machine?.nodeId === machine.nodeId);
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing remote subscription");
    act(() => {
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: card.id, machine, line: { v: 1, seq: 1, at: "2026-12-01T00:00:00Z", type: "run.finished", runId: "remote-run", outcome: "completed" } } as unknown as HostFrame);
      transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: card.id, machine, cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);
      root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1AgentsDetailsSection threadId={key} card={card} cards={{ fork: localFork, origin: localOrigin, [key]: card }} onOpenThread={onOpenThread} /></HostProvider>);
    });
    const button = [...container.querySelectorAll("button")].find((item) => item.textContent?.includes("Merge back"));
    expect(button).toBeDefined();
    await act(async () => { button!.click(); });
    expect(transport.sent.filter((f) => f.type === "merge_back")).toHaveLength(0);
    expect(container.textContent).toContain("Update GOAT 2");
    act(() => { transport.emit({ type: "host_status", subId: statusSub.subId, remoteMergeAndReceipts: true } as unknown as HostFrame); });
    await act(async () => { button!.click(); });
    const sent = transport.sent.find((f) => f.type === "merge_back");
    expect(sent).toMatchObject({ threadId: "fork", machine, targetThreadId: "origin", runId: "remote-run" });
    if (!sent || sent.type !== "merge_back") throw new Error("missing merge");
    await act(async () => { transport.emit({ type: "command_result", reqId: sent.reqId, ok: true } as unknown as HostFrame); });
    expect(onOpenThread).toHaveBeenCalledWith(threadKey("origin", machine));
  } finally { act(() => root.unmount()); container.remove(); client.close(); }
});
it("clears an uncertain merge on every row of the fork once a retry from one row succeeds", async () => {
  const transport = new RecordingTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const card = { ...blankCard("fork", "user", "Fork", "2026-12-01T00:00:00Z", { model: "m", cwd: "/" } as unknown as Parameters<typeof blankCard>[4]), forkedFrom: { threadId: "origin", seq: 1, runId: null } };
  const onOpen = vi.fn();
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  const mergeButton = (row: string) => [...container.querySelectorAll(`[data-row="${row}"] button`)].find((item) => item.textContent?.includes("Merge back"));
  const isDisabled = (row: string) => mergeButton(row)?.matches(":disabled, [aria-disabled=true]");
  try {
    act(() => { client.watchThread("fork"); });
    const sub = transport.sent.find((f) => f.type === "subscribe_thread");
    if (!sub || sub.type !== "subscribe_thread") throw new Error("missing thread subscription");
    act(() => {
      transport.emit({ type: "thread_event", subId: sub.subId, threadId: "fork", line: { v: 1, seq: 1, at: "2026-12-01T00:00:00Z", type: "run.finished", runId: "run-1", outcome: "completed" } } as unknown as HostFrame);
      transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "fork", cursor: { epoch: "e1", seq: 1 } } as unknown as HostFrame);
      root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <div data-row="a"><MergeBackControl threadId="fork" card={card} onOpen={onOpen} /></div>
        <div data-row="b"><MergeBackControl threadId="fork" card={card} onOpen={onOpen} /></div>
      </HostProvider>);
    });
    await act(async () => { (mergeButton("a") as HTMLElement).click(); });
    const sent = transport.sent.find((f) => f.type === "merge_back");
    if (!sent || sent.type !== "merge_back") throw new Error("missing merge");
    await act(async () => { transport.emit({ type: "command_result", reqId: sent.reqId, ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "May have completed", retryable: false } } as unknown as HostFrame); });
    // A newer run starts: only the uncertain request keeps merge back available, on both rows.
    act(() => { transport.emit({ type: "thread_event", subId: sub.subId, threadId: "fork", line: { v: 1, seq: 2, at: "2026-12-01T00:01:00Z", type: "run.started", runId: "run-2" } } as unknown as HostFrame); });
    expect(isDisabled("a")).toBe(false);
    expect(isDisabled("b")).toBe(false);
    await act(async () => { (mergeButton("a") as HTMLElement).click(); });
    const retry = transport.sent.filter((f) => f.type === "merge_back").at(-1);
    expect(retry).toMatchObject({ clientRequestId: sent.clientRequestId });
    if (!retry || retry.type !== "merge_back") throw new Error("missing retry");
    await act(async () => { transport.emit({ type: "command_result", reqId: retry.reqId, ok: true } as unknown as HostFrame); });
    expect(onOpen).toHaveBeenCalledWith("origin");
    // Row b changed no state of its own: it learns that the request settled from the uncertain-merge store.
    expect(isDisabled("a")).toBe(true);
    expect(isDisabled("b")).toBe(true);
  } finally { act(() => root.unmount()); container.remove(); client.close(); }
});
