// @vitest-environment jsdom
import { threadKey } from "../host/threadIdentity.ts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CommandBody, CommandResult, ThreadCard } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const sent: CommandBody[] = [];
let answers: Array<(r: CommandResult) => void> = [];
let support: boolean | null = true;
let batch = false;
let hostCards: Record<string, ThreadCard> = {};
const listeners = new Set<() => void>();
const hostStatusListeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
const notifyHostStatus = () => { for (const listener of hostStatusListeners) listener(); };
const fakeClient = {
  getSnapshot: () => ({ state: { cards: hostCards } }),
  subscribe: (callback: () => void) => { listeners.add(callback); return () => listeners.delete(callback); },
  watchHostStatus: (callback: () => void) => { hostStatusListeners.add(callback); return () => hostStatusListeners.delete(callback); },
  command: (body: CommandBody) => {
    sent.push(body);
    return new Promise<CommandResult>((resolve) => answers.push(resolve));
  },
  remoteMarkRead: () => support,
  markReadMany: () => batch,
};
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => fakeClient }));
vi.mock("../surfaces.shell.ts", () => ({ remoteReadToast: vi.fn() }));

const { useRemoteReadSync } = await import("./useRemoteReadSync.ts");
const surfaces = await import("../surfaces.shell.ts");
const { hostWithoutRemoteReadsNotice, REMOTE_READ_RETRY_MS } = await import("./remoteReadSync.ts");
const { publishCardRevision } = await import("../host/cardRevisions.ts");

const card = (id: string) => ({ id, machine: { nodeId: "air", name: "macbookair" }, appliedSeq: 3, unread: true }) as unknown as ThreadCard;

afterEach(() => {
  sent.length = 0;
  answers = [];
  support = true;
  batch = false;
  document.body.innerHTML = "";
});

describe("useRemoteReadSync", () => {
  it("does not enumerate replacement card maps for unrelated or eligible changes", async () => {
    let enumerations = 0;
    const watched = (cards: Record<string, ThreadCard>) => new Proxy(cards, {
      ownKeys(target) { enumerations++; return Reflect.ownKeys(target); },
    });
    const positions = { candidate: { seq: 7, excerpt: "" } };
    hostCards = watched({ candidate: card("enumeration-candidate"), other: card("enumeration-other") });
    support = null;
    function Shell() { useRemoteReadSync(positions); return null; }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(createElement(Shell)));
    const first = hostCards;
    const second = watched({ candidate: first.candidate!, other: card("changed") });
    publishCardRevision(first, second, new Set(["other"]));
    enumerations = 0;
    hostCards = second;
    act(notify);
    const third = watched({ candidate: { ...second.candidate!, unread: false }, other: second.other! });
    publishCardRevision(second, third, new Set(["candidate"]));
    hostCards = third;
    act(notify);
    expect(enumerations).toBe(0);
    act(() => root.unmount());
  });
  it("sends every pending remote read through the cap, from the app shell, as earlier sends finish", async () => {
    const cards = Object.fromEntries(Array.from({ length: 6 }, (_, i) => ["k" + i, card("t" + i)]));
    const positions = Object.fromEntries(Object.keys(cards).map((k) => [k, { seq: 3, excerpt: "" }]));
    hostCards = cards;
    function Shell() {
      useRemoteReadSync(positions);
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    await act(async () => root.render(createElement(Shell)));
    expect(sent).toHaveLength(4);
    // Each answer frees a slot; the hook starts the next pending read without any card or position change.
    for (let i = 0; i < 6; i += 1) {
      const answer = answers.shift();
      if (!answer) break;
      await act(async () => answer({ type: "command_result", reqId: "r", ok: true }));
    }
    expect(sent.map((b) => (b as { threadId: string }).threadId).sort()).toEqual(["t0", "t1", "t2", "t3", "t4", "t5"]);
    act(() => root.unmount());
  });
});

it("sends Mark all as read on many remote threads as one command per machine", async () => {
  batch = true;
  hostCards = Object.fromEntries(Array.from({ length: 60 }, (_, i) => ["m" + i, card("many-" + i)]));
  const positions = Object.fromEntries(Object.keys(hostCards).map((key) => [key, { seq: 3, excerpt: "" }]));
  function Shell() { useRemoteReadSync(positions); return null; }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Shell)));
  expect(sent.map((b) => b.type)).toEqual(["mark_read_many"]);
  expect((sent[0] as unknown as { entries: unknown[] }).entries).toHaveLength(60);
  await act(async () => answers.shift()?.({ type: "command_result", reqId: "r", ok: true, value: { markReadMany: { failed: [] } } } as CommandResult));
  expect(sent).toHaveLength(1);
  act(() => root.unmount());
});

it("reacts to a new remote card without rendering the shell and unsubscribes on unmount", async () => {
  hostCards = {};
  const positions = { early: { seq: 2, excerpt: "" }, late: { seq: 2, excerpt: "" } };
  let renders = 0;
  function Shell() {
    renders++;
    useRemoteReadSync(positions);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Shell)));
  expect(sent).toHaveLength(0);
  hostCards = { early: card("first-arrival") };
  act(notify);
  expect(sent).toEqual([expect.objectContaining({ type: "mark_read", threadId: "first-arrival" })]);
  expect(renders).toBe(1);
  act(() => root.unmount());
  expect(listeners.size).toBe(0);
  hostCards = { ...hostCards, late: card("after-unmount") };
  act(notify);
  await act(async () => answers.shift()?.({ type: "command_result", reqId: "r", ok: true }));
  expect(sent).toHaveLength(1);
});

describe("useRemoteReadSync and this device's own host", () => {
  it("sends nothing until its host says it forwards remote read marks, and tells the person once when it does not", async () => {
    const cards = { h0: card("h0"), h1: card("h1") };
    const positions = { h0: { seq: 3, excerpt: "" }, h1: { seq: 3, excerpt: "" } };
    hostCards = cards;
    function Shell({ tick }: { tick: number }) {
      useRemoteReadSync(tick > 1 ? { ...positions } : positions);
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const toast = vi.mocked(surfaces.remoteReadToast);
    toast.mockClear();
    // No host status yet: nothing goes out, nothing is said.
    support = null;
    await act(async () => root.render(createElement(Shell, { tick: 0 })));
    expect(sent).toEqual([]);
    expect(toast).not.toHaveBeenCalled();
    // An older host (it would ignore the machine and mark a same-id local thread): nothing goes out, one note.
    support = false;
    act(notify);
    await act(async () => root.render(createElement(Shell, { tick: 1 })));
    await act(async () => root.render(createElement(Shell, { tick: 2 })));
    expect(sent).toEqual([]);
    expect(toast.mock.calls).toEqual([[hostWithoutRemoteReadsNotice()]]);
    // The host is updated: the kept reads go to their machine.
    support = true;
    await act(async () => root.render(createElement(Shell, { tick: 3 })));
    expect(sent.map((b) => (b as { threadId: string }).threadId).sort()).toEqual(["h0", "h1"]);
    act(() => root.unmount());
  });
});

it("retries only the offline owner of a shared thread id when the timer expires", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-06T00:00:00Z"));
  const id = "retry-twin";
  const first = { nodeId: "retry-first", name: "First" };
  const second = { nodeId: "retry-second", name: "Second" };
  const firstKey = threadKey(id, first);
  const secondKey = threadKey(id, second);
  hostCards = {
    [firstKey]: { ...card(id), machine: first },
    [secondKey]: { ...card(id), machine: second },
  };
  const positions = {
    [firstKey]: { seq: 7, excerpt: "" },
    [secondKey]: { seq: 13, excerpt: "" },
  };
  function Shell() { useRemoteReadSync(positions); return null; }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(Shell)));
    expect(sent).toMatchObject([
      { type: "mark_read", threadId: id, seq: 7, machine: first },
      { type: "mark_read", threadId: id, seq: 13, machine: second },
    ]);
    const [answerFirst, answerSecond] = answers.splice(0);
    if (!answerFirst || !answerSecond) throw new Error("Expected both owner requests");
    await act(async () => {
      answerFirst({ type: "command_result", reqId: "first", ok: false, error: {
        code: "unavailable", reason: "peer_unreachable", message: "", retryable: true,
      } });
      answerSecond({ type: "command_result", reqId: "second", ok: true });
    });
    await act(async () => vi.advanceTimersByTimeAsync(REMOTE_READ_RETRY_MS - 1));
    expect(sent).toHaveLength(2);
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(sent).toHaveLength(3);
    expect(sent[2]).toMatchObject({ type: "mark_read", threadId: id, seq: 7, machine: first });
    const answerRetry = answers.shift();
    if (!answerRetry) throw new Error("Expected the retry");
    await act(async () => answerRetry({ type: "command_result", reqId: "retry", ok: true }));
    await act(async () => vi.advanceTimersByTimeAsync(REMOTE_READ_RETRY_MS));
    expect(sent).toHaveLength(3);
  } finally {
    act(() => root.unmount());
    vi.useRealTimers();
  }
});

it("keeps zero background timers when idle and disarms the retry timer once retries confirm", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-06T00:00:00Z"));
  const key = threadKey("idle-timer", { nodeId: "idle-peer" });
  hostCards = { [key]: { ...card("idle-timer"), machine: { nodeId: "idle-peer", name: "Peer" } } };
  const positions = { [key]: { seq: 5, excerpt: "" } };
  function Shell() { useRemoteReadSync(positions); return null; }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(Shell)));
    // In-flight request succeeded: zero retry timers should be armed.
    const answer1 = answers.shift();
    expect(answer1).toBeDefined();
    await act(async () => answer1!({ type: "command_result", reqId: "ok", ok: true }));
    expect(vi.getTimerCount()).toBe(0);

    // Trigger a new position that fails so a single retry timer is armed.
    const nextPositions = { [key]: { seq: 6, excerpt: "" } };
    function ShellNext() { useRemoteReadSync(nextPositions); return null; }
    await act(async () => root.render(createElement(ShellNext)));
    const answerFail = answers.shift();
    expect(answerFail).toBeDefined();
    await act(async () => answerFail!({
      type: "command_result",
      reqId: "fail",
      ok: false,
      error: { code: "unavailable", reason: "peer_unreachable", message: "", retryable: true },
    }));
    expect(vi.getTimerCount()).toBe(1);

    // Retry fires after REMOTE_READ_RETRY_MS, succeeds, and leaves zero timers behind.
    await act(async () => vi.advanceTimersByTimeAsync(REMOTE_READ_RETRY_MS));
    expect(sent).toHaveLength(3);
    const answerRecovered = answers.shift();
    expect(answerRecovered).toBeDefined();
    await act(async () => answerRecovered!({ type: "command_result", reqId: "rec", ok: true }));
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    act(() => root.unmount());
    vi.useRealTimers();
  }
});

it("wakes immediately via watchHostStatus when remoteMarkRead transitions from null to true without card changes", async () => {
  const key = threadKey("status-wake", { nodeId: "status-peer" });
  hostCards = { [key]: { ...card("status-wake"), machine: { nodeId: "status-peer", name: "Peer" } } };
  const positions = { [key]: { seq: 4, excerpt: "" } };
  support = null;
  function Shell() { useRemoteReadSync(positions); return null; }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(Shell)));
    expect(sent).toHaveLength(0);
    support = true;
    act(notifyHostStatus);
    expect(sent).toEqual([expect.objectContaining({ type: "mark_read", threadId: "status-wake", seq: 4 })]);
  } finally {
    act(() => root.unmount());
    expect(hostStatusListeners.size).toBe(0);
  }
});
