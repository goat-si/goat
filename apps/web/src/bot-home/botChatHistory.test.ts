import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LogLine } from "../host/wire.ts";
import { ChatHistoryError, readWholeChat, type ChatHistoryClient } from "./botChatHistory.ts";

const lines = (count: number): LogLine[] => Array.from({ length: count }, (_, i) => ({ v: 1, seq: i + 1, at: "2026-12-24T00:00:00Z", type: "thread.changed" }) as unknown as LogLine);

/** A client over one log. `before` runs ahead of each page and may change or break it. */
function fakeClient(log: LogLine[], opts: { caughtUp?: boolean; epoch?: string | undefined; before?: (call: number, state: { epoch: string | undefined; connection: string }, limit: number) => void } = {}) {
  const listeners = new Set<() => void>();
  const state = { epoch: "epoch" in opts ? opts.epoch : "e1", connection: "open" };
  const view = () => ({ caughtUp: true, cursor: { epoch: state.epoch ?? "e1", seq: log.at(-1)?.seq ?? 0 }, subscriptionError: null, lines: [] });
  let threads: Record<string, unknown> = opts.caughtUp === false ? {} : { t: view() };
  const send = () => { threads = { t: view() }; for (const listener of [...listeners]) listener(); };
  const stop = vi.fn();
  const pages: Array<{ before: number; limit: number }> = [];
  const client = {
    commandTimeoutMs: 5_000,
    getSnapshot: () => ({ connection: state.connection, state: { threads, cards: {} } }),
    subscribe: (onChange: () => void) => { listeners.add(onChange); return () => listeners.delete(onChange); },
    watchThread: vi.fn(() => stop),
    readAgentHistoryPage: (threadId: string, before: number, limit: number) => {
      pages.push({ before, limit });
      const promise = (async () => {
        opts.before?.(pages.length, state, limit);
        const older = log.filter((line) => line.seq < before);
        const page = older.slice(-limit);
        return { type: "page", reqId: "r", threadId, lines: page, hasMore: older.length > page.length, ...(state.epoch ? { epoch: state.epoch } : {}) };
      })();
      return { promise, cancel: vi.fn() };
    },
  };
  return {
    client: client as unknown as ChatHistoryClient, pages, stop, state,
    catchUp: send,
  };
}

describe("readWholeChat", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("reads every line of a long chat once, in order, and lets go of it", async () => {
    const f = fakeClient(lines(1_700));
    const progress: number[] = [];
    const chat = await readWholeChat(f.client, "t", { onProgress: (count) => progress.push(count) });
    expect(chat.map((line) => line.seq)).toEqual(lines(1_700).map((line) => line.seq));
    expect(progress.at(-1)).toBe(1_700);
    expect(f.pages).toHaveLength(7);
    expect(f.stop).toHaveBeenCalledOnce();
  });

  it("waits for a chat that was never opened instead of calling it empty", async () => {
    const f = fakeClient(lines(3), { caughtUp: false });
    const reading = readWholeChat(f.client, "t");
    expect(f.pages).toHaveLength(0);
    f.catchUp();
    expect(await reading).toHaveLength(3);
  });

  it("gives up on a chat that never arrives, and lets go of it", async () => {
    const f = fakeClient(lines(3), { caughtUp: false });
    const reading = readWholeChat(f.client, "t").catch((error: unknown) => error);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(await reading).toMatchObject({ reason: "timeout" });
    expect(f.stop).toHaveBeenCalledOnce();
  });

  it("fails as a whole when the connection drops between pages", async () => {
    const f = fakeClient(lines(600), { before: (call, state) => { if (call === 2) { state.connection = "closed"; throw new Error("lost"); } } });
    const error: unknown = await readWholeChat(f.client, "t").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ChatHistoryError);
    expect(error).toMatchObject({ reason: "disconnected" });
  });

  it("asks for less when the host refuses a page, down to one line", async () => {
    const f = fakeClient(lines(300), { before: (_, __, limit) => { if (limit > 32) throw new Error("payload_too_large"); } });
    expect(await readWholeChat(f.client, "t")).toHaveLength(300);
    const none = fakeClient(lines(3), { before: () => { throw new Error("one line is too large"); } });
    await expect(readWholeChat(none.client, "t")).rejects.toMatchObject({ reason: "failed", message: "one line is too large" });
    expect(none.pages.at(-1)?.limit).toBe(1);
  });

  it("starts over once when the log was rewritten, then gives up", async () => {
    const once = fakeClient(lines(600), { before: (call, state) => { if (call === 2) state.epoch = "e2"; } });
    const reading = readWholeChat(once.client, "t");
    // The open view still names the old log: the read waits for the new one instead of comparing with the old again.
    await vi.waitFor(() => expect(once.pages).toHaveLength(2));
    await Promise.resolve();
    expect(once.pages).toHaveLength(2);
    once.catchUp();
    expect(await reading).toHaveLength(600);
    const always = fakeClient(lines(600), { before: (call, state) => { state.epoch = "e" + (call + 1); } });
    const failing = readWholeChat(always.client, "t").catch((error: unknown) => error);
    await vi.waitFor(() => expect(always.pages).toHaveLength(1));
    always.catchUp();
    expect(await failing).toMatchObject({ reason: "failed" });
  });

  it("says when the chat's machine cannot be reached", async () => {
    const offline = fakeClient(lines(3));
    Object.assign(offline.client.getSnapshot().state.threads.t!, { subscriptionError: "Remote machine is unavailable.", subscriptionErrorCode: "remote_unreachable" });
    await expect(readWholeChat(offline.client, "t")).rejects.toMatchObject({ reason: "unreachable" });
    const noCard = fakeClient(lines(3));
    (noCard.client as { readAgentHistoryPage: unknown }).readAgentHistoryPage = () => { throw new Error("no card"); };
    await expect(readWholeChat(noCard.client, "t")).rejects.toMatchObject({ reason: "unreachable" });
    expect(noCard.stop).toHaveBeenCalledOnce();
  });

  it("reads from an older host that names no epoch", async () => {
    expect(await readWholeChat(fakeClient(lines(600), { epoch: undefined }).client, "t")).toHaveLength(600);
  });

  it("stops when cancelled", async () => {
    const abort = new AbortController();
    const f = fakeClient(lines(600), { before: (call) => { if (call === 1) abort.abort(); } });
    await expect(readWholeChat(f.client, "t", { signal: abort.signal })).rejects.toMatchObject({ reason: "cancelled" });
    expect(f.pages).toHaveLength(1);
    expect(f.stop).toHaveBeenCalledOnce();
  });
});
