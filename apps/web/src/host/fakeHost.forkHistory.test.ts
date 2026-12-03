import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, LogLine } from "./wire.ts";
import { blankCard, FakeHost, item, line } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";

const at = "2026-12-03T00:00:00Z";
const accepted = line(1, at, { type: "input.accepted", inputId: "i", from: { kind: "user" }, mode: "followup", text: "question", clientRequestId: "request" });
const started = line(2, at, { type: "run.started", runId: "r", inputIds: ["i"], generation: 1, engineRef: null });
const answer = line(3, at, { type: "item.completed", runId: "r", engineLocator: null, item: item("parent", "r", "a", at, { type: "assistant_message", messageId: "a", text: "answer", streaming: false }) });
const finished = line(4, at, { type: "run.finished", runId: "r", outcome: "completed" });

function fixture(parentLines: LogLine[] = [accepted, started, answer, finished]) {
  const world = demoWorld();
  const base = blankCard("parent", "user", "parent", at, { botId: null, parent: null, model: "m", cwd: "/repo" });
  const parent = { ...base, epoch: world.epoch, appliedSeq: parentLines.at(-1)!.seq };
  const child = { ...parent, id: "child", forkedFrom: { threadId: "parent", epoch: world.epoch, seq: parentLines.at(-1)!.seq, runId: "r" } };
  world.threads.parent = { card: parent, lines: parentLines };
  world.threads.child = { card: child, lines: [1, 2, 3, 4].map((seq) => line(seq, at, { type: "run.finished", runId: `child-${seq}`, outcome: "completed" })) };
  const fake = new FakeHost(world, { connect: "open" });
  const frames: HostFrame[] = [];
  fake.onFrame((frame) => frames.push(frame));
  return { fake, frames, world };
}

describe("FakeHost inherited history", () => {
  it("marks ancestry pending on a truncated child replay until child pages reach the start", async () => {
    const { fake, frames, world } = fixture();
    const card = world.threads.child!.card;
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: "completed" as const, counters: { inputs: 0, runs: 1, items: 0 }, queuedInputs: [], openRequests: [] };
    world.threads.child!.lines = [
      line(1, at, { type: "run.started", runId: "old", inputIds: [], generation: 1, engineRef: null }),
      line(2, at, { type: "run.finished", runId: "old", outcome: "completed" }),
      line(3, at, { type: "checkpoint", card, fold }),
      line(4, at, { type: "run.started", runId: "new", inputIds: [], generation: 1, engineRef: null }),
      line(5, at, { type: "run.finished", runId: "new", outcome: "completed" }),
    ];
    await vi.waitFor(() => expect(fake.state).toBe("open"));
    fake.send({ type: "subscribe_thread", subId: "tail", threadId: "child", after: null, includeInherited: true, maxTurns: 1 });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "thread_caught_up" && frame.subId === "tail")).toBe(true));
    const caught = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "tail")!;
    expect(caught.type === "thread_caught_up" && caught.inheritedHistory).toEqual({ status: "pending", segments: [] });
    expect(frames.filter((frame) => frame.type === "thread_event" && frame.subId === "tail").map((frame) => frame.type === "thread_event" && frame.line.seq)).toEqual([3, 4, 5]);
    fake.send({ type: "read_page", reqId: "older", threadId: "child", before: 3, limit: 1, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "page" && frame.reqId === "older")).toBe(true));
    const older = frames.find((frame) => frame.type === "page" && frame.reqId === "older")!;
    expect(older.type === "page" && older.inheritedHistory?.status).toBe("pending");
    fake.close();
  });

  it("marks ancestry pending when a compact child replay reaches its byte budget", async () => {
    const { fake, frames, world } = fixture();
    world.threads.child!.lines = [
      line(1, at, { type: "run.started", runId: "large", inputIds: [], generation: 1, engineRef: null }),
      line(2, at, { type: "item.completed", runId: "large", engineLocator: null, item: item("child", "large", "a", at, { type: "assistant_message", messageId: "a", text: "x".repeat(5000), streaming: false }) }),
      line(3, at, { type: "run.finished", runId: "large", outcome: "completed" }),
    ];
    await vi.waitFor(() => expect(fake.state).toBe("open"));
    fake.send({ type: "subscribe_thread", subId: "bounded", threadId: "child", after: null, includeInherited: true, compactWindow: true, maxBytes: 4096 });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "thread_caught_up" && frame.subId === "bounded")).toBe(true));
    const caught = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "bounded")!;
    expect(caught.type === "thread_caught_up" && caught.inheritedHistory?.status).toBe("pending");
    expect(frames.filter((frame) => frame.type === "thread_event" && frame.subId === "bounded").map((frame) => frame.type === "thread_event" && frame.line.seq)).toEqual([3]);
    fake.close();
  });

  it("pages child history first, carries context across inherited pages, and terminates", async () => {
    const { fake, frames } = fixture();
    await vi.waitFor(() => expect(fake.state).toBe("open"));
    fake.send({ type: "read_page", reqId: "local", threadId: "child", before: 5, limit: 1, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "page" && frame.reqId === "local")).toBe(true));
    const local = frames.find((frame) => frame.type === "page" && frame.reqId === "local")!;
    if (local.type !== "page") throw new Error("expected page");
    expect(local.lines.map((entry) => entry.seq)).toEqual([4]);
    expect(local.inheritedHistory).toEqual({ status: "pending", segments: [] });
    fake.send({ type: "read_page", reqId: "cross", threadId: "child", before: 2, limit: 1, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "page" && frame.reqId === "cross")).toBe(true));
    const crossing = frames.find((frame) => frame.type === "page" && frame.reqId === "cross")!;
    if (crossing.type !== "page" || !crossing.inheritedHistory?.nextCursor) throw new Error("expected inherited cursor");
    expect(crossing.lines.map((entry) => entry.seq)).toEqual([1]);
    expect(crossing.inheritedHistory.segments[0]!.lines.map((entry) => entry.seq)).toEqual([4]);
    expect(crossing.inheritedHistory.segments[0]!.contextLines.map((entry) => entry.seq)).toEqual([1, 2]);
    let cursor = crossing.inheritedHistory.nextCursor;
    const received: number[] = [4];
    for (let n = 0; cursor; n++) {
      const reqId = `page-${n}`;
      fake.send({ type: "read_page", reqId, threadId: "child", before: 1, limit: 1, includeInherited: true, inheritedCursor: cursor });
      await vi.waitFor(() => expect(frames.some((frame) => frame.type === "page" && frame.reqId === reqId)).toBe(true));
      const response = frames.find((frame) => frame.type === "page" && frame.reqId === reqId)!;
      if (response.type !== "page" || !response.inheritedHistory) throw new Error("expected inherited history");
      received.push(...response.inheritedHistory.segments.flatMap((segment) => segment.lines.map((entry) => entry.seq)));
      cursor = response.inheritedHistory.nextCursor!;
    }
    expect(received).toEqual([4, 3, 2, 1]);
    fake.close();
  });

  it("retries a cursor deterministically and rejects it when the lineage changes", async () => {
    const { fake, frames, world } = fixture();
    await vi.waitFor(() => expect(fake.state).toBe("open"));
    fake.send({ type: "read_page", reqId: "initial", threadId: "child", before: 1, limit: 1, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "page" && frame.reqId === "initial")).toBe(true));
    const initial = frames.find((frame) => frame.type === "page" && frame.reqId === "initial")!;
    if (initial.type !== "page" || !initial.inheritedHistory?.nextCursor) throw new Error("expected cursor");
    const cursor = initial.inheritedHistory.nextCursor;
    for (const reqId of ["retry-a", "retry-b"]) fake.send({ type: "read_page", reqId, threadId: "child", before: 1, limit: 1, includeInherited: true, inheritedCursor: cursor });
    await vi.waitFor(() => expect(frames.filter((frame) => frame.type === "page" && frame.reqId?.startsWith("retry-")).length).toBe(2));
    const pages = frames.filter((frame) => frame.type === "page" && frame.reqId?.startsWith("retry-"));
    expect(pages[0]!.type === "page" && pages[0]!.inheritedHistory).toEqual(pages[1]!.type === "page" && pages[1]!.inheritedHistory);
    world.threads.child!.card.forkedFrom = { ...world.threads.child!.card.forkedFrom!, seq: 3 };
    fake.send({ type: "read_page", reqId: "stale", threadId: "child", before: 1, limit: 1, includeInherited: true, inheritedCursor: cursor });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "error" && frame.reqId === "stale")).toBe(true));
    fake.close();
  });

  it("moves from the parent segment to the older ancestor segment", async () => {
    const { fake, frames, world } = fixture();
    const parent = world.threads.parent!;
    world.threads.grand = { card: { ...parent.card, id: "grand", forkedFrom: null, appliedSeq: 1 }, lines: [line(1, at, { type: "run.finished", runId: "grand-run", outcome: "completed" })] };
    parent.card.forkedFrom = { threadId: "grand", epoch: world.epoch, seq: 1, runId: "grand-run" };
    await vi.waitFor(() => expect(fake.state).toBe("open"));
    fake.send({ type: "subscribe_thread", subId: "nested", threadId: "child", after: null, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "thread_caught_up" && frame.subId === "nested")).toBe(true));
    const caught = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "nested")!;
    if (caught.type !== "thread_caught_up" || !caught.inheritedHistory?.nextCursor) throw new Error("expected ancestor cursor");
    expect(caught.inheritedHistory.segments.map((segment) => segment.threadId)).toEqual(["parent"]);
    fake.send({ type: "read_page", reqId: "grand", threadId: "child", before: 1, limit: 50, includeInherited: true, inheritedCursor: caught.inheritedHistory.nextCursor });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "page" && frame.reqId === "grand")).toBe(true));
    const page = frames.find((frame) => frame.type === "page" && frame.reqId === "grand")!;
    expect(page.type === "page" && page.inheritedHistory?.segments.map((segment) => segment.threadId)).toEqual(["grand"]);
    expect(page.type === "page" && page.inheritedHistory?.nextCursor).toBeUndefined();
    fake.close();
  });

  it("rejects forged cursors, keeps old clients local, and reports missing or oversized sources", async () => {
    const { fake, frames, world } = fixture();
    await vi.waitFor(() => expect(fake.state).toBe("open"));
    fake.send({ type: "subscribe_thread", subId: "old", threadId: "child", after: null });
    fake.send({ type: "subscribe_thread", subId: "new", threadId: "child", after: null, includeInherited: true });
    await vi.waitFor(() => expect(frames.filter((frame) => frame.type === "thread_caught_up").length).toBe(2));
    const old = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "old")!;
    expect(old.type === "thread_caught_up" && old.inheritedHistory).toBeUndefined();
    fake.send({ type: "subscribe_thread", subId: "reset", threadId: "child", after: { epoch: "old-epoch", seq: 1 }, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "thread_caught_up" && frame.subId === "reset")).toBe(true));
    expect(frames.some((frame) => frame.type === "thread_reset" && frame.subId === "reset" && frame.reason === "epoch_changed")).toBe(true);
    const reset = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "reset")!;
    expect(reset.type === "thread_caught_up" && reset.inheritedHistory?.status).toBe("resolved");
    fake.send({ type: "read_page", reqId: "bad", threadId: "child", before: 1, limit: 1, includeInherited: true, inheritedCursor: { v: 1, threadId: "other", epoch: world.epoch, lineageHash: "0".repeat(64), segment: 0, through: 4 } });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "error" && frame.reqId === "bad")).toBe(true));
    delete world.threads.parent;
    fake.send({ type: "subscribe_thread", subId: "missing", threadId: "child", after: null, includeInherited: true });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "thread_caught_up" && frame.subId === "missing")).toBe(true));
    const missing = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "missing")!;
    expect(missing.type === "thread_caught_up" && missing.inheritedHistory?.status).toBe("incomplete");
    fake.close();

    const huge = line(3, at, { type: "item.completed", runId: "r", engineLocator: null, item: item("parent", "r", "a", at, { type: "assistant_message", messageId: "a", text: "x".repeat(300_000), streaming: false }) });
    const oversized = fixture([huge]);
    await vi.waitFor(() => expect(oversized.fake.state).toBe("open"));
    oversized.fake.send({ type: "subscribe_thread", subId: "huge", threadId: "child", after: null, includeInherited: true });
    await vi.waitFor(() => expect(oversized.frames.some((frame) => frame.type === "thread_caught_up")).toBe(true));
    const caught = oversized.frames.find((frame) => frame.type === "thread_caught_up")!;
    expect(caught.type === "thread_caught_up" && caught.inheritedHistory?.status).toBe("incomplete");
    oversized.fake.close();
  });
});

describe("fork client replay", () => {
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
  const finishedCard = () => {
    const card = { ...demoWorld().threads["t-main"]!.card, latestRunOutcome: "completed" as const };
    delete (card as { activeRunId?: unknown }).activeRunId;
    return card;
  };
  const question = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "input.accepted" as const, inputId: `i${seq}`, from: { kind: "user" as const }, mode: "followup" as const, text: "q", clientRequestId: `c${seq}` });
  const done = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "run.finished" as const, runId: `r${seq}`, outcome: "completed" as const });
  const subscribes = (t: ScriptedTransport) => t.sent.filter((f): f is Extract<ClientFrame, { type: "subscribe_thread" }> => f.type === "subscribe_thread");

  it("starts a cached fork fresh even when its replay rule matches", () => {
    const transport = new ScriptedTransport();
    const card = { ...finishedCard(), forkedFrom: { threadId: "parent", epoch: "e", seq: 4, runId: "r" } };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card }, bots: {}, lines: { "t-main": [question(9), done(10)] }, replayRules: { "t-main": 1 } }), save: () => {} }, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    expect(subscribes(transport).at(-1)).toMatchObject({ after: null, includeInherited: true });
    expect(client.getSnapshot().state.threads["t-main"]!.lines).toEqual([]);
    stop();
  });

  it("reads trimmed child lines before an already loaded inherited cursor", () => {
    const transport = new ScriptedTransport();
    const card = { ...finishedCard(), forkedFrom: { threadId: "parent", epoch: "e", seq: 4, runId: "r" } };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    const sub = subscribes(transport).at(-1)!;
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: "completed" as const, counters: { inputs: 0, runs: 0, items: 0 }, queuedInputs: [], openRequests: [] };
    transport.emit({ type: "thread_event", subId: sub.subId, threadId: "t-main", line: { v: 1, seq: 10, at: "2026-11-30T00:00:00Z", type: "checkpoint", card, fold } });
    const cursor = { v: 1 as const, threadId: "t-main", epoch: card.epoch, lineageHash: "a".repeat(64), segment: 0, through: 4 };
    transport.emit({ type: "thread_caught_up", subId: sub.subId, threadId: "t-main", cursor: { epoch: card.epoch, seq: 10 }, inheritedHistory: { status: "resolved", segments: [], nextCursor: cursor } });
    client.readOlder("t-main");
    const page = transport.sent.at(-1)!;
    expect(page).toMatchObject({ type: "read_page", before: 10, includeInherited: true });
    if (page.type !== "read_page") throw new Error("expected page request");
    expect(page.inheritedCursor).toBeUndefined();
    transport.emit({ type: "page", reqId: page.reqId, threadId: "t-main", lines: [question(5)], hasMore: true, inheritedHistory: { status: "pending", segments: [] } });
    expect(client.getSnapshot().state.threads["t-main"]!.inherited?.nextCursor).toEqual(cursor);
    client.readOlder("t-main");
    const childPage = transport.sent.at(-1)!;
    if (childPage.type !== "read_page") throw new Error("expected child page");
    expect(childPage.inheritedCursor).toBeUndefined();
    transport.emit({ type: "page", reqId: childPage.reqId, threadId: "t-main", lines: [question(1)], hasMore: false, inheritedHistory: { status: "resolved", segments: [], nextCursor: cursor } });
    client.readOlder("t-main");
    expect(transport.sent.at(-1)).toMatchObject({ type: "read_page", inheritedCursor: cursor });
    stop();
  });

});
