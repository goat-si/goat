import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, FrameOf, LogLine } from "./wire.ts";
import { blankCard, FakeHost, item, line } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { ScriptedTransport, connectClient } from "./__tests__/clientFixtures.ts";
import { recordHost } from "./__tests__/fakeHostFixtures.ts";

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
  const { frames } = recordHost(fake);
  const waitForOpen = () => vi.waitFor(() => expect(fake.state).toBe("open"));
  const subscribe = async (subId: string, options: Partial<Pick<FrameOf<ClientFrame, "subscribe_thread">, "after" | "compactWindow" | "maxBytes" | "maxTurns">> = {}) => {
    fake.send({ type: "subscribe_thread", subId, threadId: "child", after: null, includeInherited: true, ...options });
    await vi.waitFor(() => expect(frames.some((f) => f.type === "thread_caught_up" && f.subId === subId)).toBe(true));
    return frames.find((f) => f.type === "thread_caught_up" && f.subId === subId)!;
  };
  const readPage = async (reqId: string, before: number, options: Pick<FrameOf<ClientFrame, "read_page">, "limit" | "inheritedCursor"> = { limit: 1 }) => {
    fake.send({ type: "read_page", reqId, threadId: "child", before, includeInherited: true, ...options });
    await vi.waitFor(() => expect(frames.some((f) => f.type === "page" && f.reqId === reqId)).toBe(true));
    return frames.find((f) => f.type === "page" && f.reqId === reqId)!;
  };
  return { fake, frames, world, waitForOpen, subscribe, readPage };
}

describe("FakeHost inherited history", () => {
  it("marks ancestry pending on a truncated child replay until child pages reach the start", async () => {
    const { fake, frames, world, waitForOpen, subscribe, readPage } = fixture();
    const card = world.threads.child!.card;
    const fold = { activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [], lastRunOutcome: "completed" as const, counters: { inputs: 0, runs: 1, items: 0 }, queuedInputs: [], openRequests: [] };
    world.threads.child!.lines = [
      line(1, at, { type: "run.started", runId: "old", inputIds: [], generation: 1, engineRef: null }),
      line(2, at, { type: "run.finished", runId: "old", outcome: "completed" }),
      line(3, at, { type: "checkpoint", card, fold }),
      line(4, at, { type: "run.started", runId: "new", inputIds: [], generation: 1, engineRef: null }),
      line(5, at, { type: "run.finished", runId: "new", outcome: "completed" }),
    ];
    await waitForOpen();
    const caught = await subscribe("tail", { maxTurns: 1 });
    expect(caught.type === "thread_caught_up" && caught.inheritedHistory).toEqual({ status: "pending", segments: [] });
    expect(frames.filter((frame) => frame.type === "thread_event" && frame.subId === "tail").map((frame) => frame.type === "thread_event" && frame.line.seq)).toEqual([3, 4, 5]);
    const older = await readPage("older", 3);
    expect(older.type === "page" && older.inheritedHistory?.status).toBe("pending");
    fake.close();
  });

  it("marks ancestry pending when a compact child replay reaches its byte budget", async () => {
    const { fake, frames, world, waitForOpen, subscribe } = fixture();
    world.threads.child!.lines = [
      line(1, at, { type: "run.started", runId: "large", inputIds: [], generation: 1, engineRef: null }),
      line(2, at, { type: "item.completed", runId: "large", engineLocator: null, item: item("child", "large", "a", at, { type: "assistant_message", messageId: "a", text: "x".repeat(5000), streaming: false }) }),
      line(3, at, { type: "run.finished", runId: "large", outcome: "completed" }),
    ];
    await waitForOpen();
    const caught = await subscribe("bounded", { compactWindow: true, maxBytes: 4096 });
    expect(caught.type === "thread_caught_up" && caught.inheritedHistory?.status).toBe("pending");
    expect(frames.filter((frame) => frame.type === "thread_event" && frame.subId === "bounded").map((frame) => frame.type === "thread_event" && frame.line.seq)).toEqual([3]);
    fake.close();
  });

  it("pages child history first, carries context across inherited pages, and terminates", async () => {
    const { fake, waitForOpen, readPage } = fixture();
    await waitForOpen();
    const local = await readPage("local", 5);
    if (local.type !== "page") throw new Error("expected page");
    expect(local.lines.map((entry) => entry.seq)).toEqual([4]);
    expect(local.inheritedHistory).toEqual({ status: "pending", segments: [] });
    const crossing = await readPage("cross", 2);
    if (crossing.type !== "page" || !crossing.inheritedHistory?.nextCursor) throw new Error("expected inherited cursor");
    expect(crossing.lines.map((entry) => entry.seq)).toEqual([1]);
    expect(crossing.inheritedHistory.segments[0]!.lines.map((entry) => entry.seq)).toEqual([4]);
    expect(crossing.inheritedHistory.segments[0]!.contextLines.map((entry) => entry.seq)).toEqual([1, 2]);
    let cursor = crossing.inheritedHistory.nextCursor;
    const received: number[] = [4];
    for (let n = 0; cursor; n++) {
      const reqId = `page-${n}`;
      const response = await readPage(reqId, 1, { limit: 1, inheritedCursor: cursor });
      if (response.type !== "page" || !response.inheritedHistory) throw new Error("expected inherited history");
      received.push(...response.inheritedHistory.segments.flatMap((segment) => segment.lines.map((entry) => entry.seq)));
      cursor = response.inheritedHistory.nextCursor!;
    }
    expect(received).toEqual([4, 3, 2, 1]);
    fake.close();
  });

  it("retries a cursor deterministically and rejects it when the lineage changes", async () => {
    const { fake, frames, world, waitForOpen, readPage } = fixture();
    await waitForOpen();
    const initial = await readPage("initial", 1);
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
    const { fake, world, waitForOpen, subscribe, readPage } = fixture();
    const parent = world.threads.parent!;
    world.threads.grand = { card: { ...parent.card, id: "grand", forkedFrom: null, appliedSeq: 1 }, lines: [line(1, at, { type: "run.finished", runId: "grand-run", outcome: "completed" })] };
    parent.card.forkedFrom = { threadId: "grand", epoch: world.epoch, seq: 1, runId: "grand-run" };
    await waitForOpen();
    const caught = await subscribe("nested");
    if (caught.type !== "thread_caught_up" || !caught.inheritedHistory?.nextCursor) throw new Error("expected ancestor cursor");
    expect(caught.inheritedHistory.segments.map((segment) => segment.threadId)).toEqual(["parent"]);
    const page = await readPage("grand", 1, { limit: 50, inheritedCursor: caught.inheritedHistory.nextCursor });
    expect(page.type === "page" && page.inheritedHistory?.segments.map((segment) => segment.threadId)).toEqual(["grand"]);
    expect(page.type === "page" && page.inheritedHistory?.nextCursor).toBeUndefined();
    fake.close();
  });

  it("rejects forged cursors, keeps old clients local, and reports missing or oversized sources", async () => {
    const { fake, frames, world, waitForOpen, subscribe } = fixture();
    await waitForOpen();
    fake.send({ type: "subscribe_thread", subId: "old", threadId: "child", after: null });
    fake.send({ type: "subscribe_thread", subId: "new", threadId: "child", after: null, includeInherited: true });
    await vi.waitFor(() => expect(frames.filter((frame) => frame.type === "thread_caught_up").length).toBe(2));
    const old = frames.find((frame) => frame.type === "thread_caught_up" && frame.subId === "old")!;
    expect(old.type === "thread_caught_up" && old.inheritedHistory).toBeUndefined();
    const reset = await subscribe("reset", { after: { epoch: "old-epoch", seq: 1 } });
    expect(frames.some((frame) => frame.type === "thread_reset" && frame.subId === "reset" && frame.reason === "epoch_changed")).toBe(true);
    expect(reset.type === "thread_caught_up" && reset.inheritedHistory?.status).toBe("resolved");
    fake.send({ type: "read_page", reqId: "bad", threadId: "child", before: 1, limit: 1, includeInherited: true, inheritedCursor: { v: 1, threadId: "other", epoch: world.epoch, lineageHash: "0".repeat(64), segment: 0, through: 4 } });
    await vi.waitFor(() => expect(frames.some((frame) => frame.type === "error" && frame.reqId === "bad")).toBe(true));
    delete world.threads.parent;
    const missing = await subscribe("missing");
    expect(missing.type === "thread_caught_up" && missing.inheritedHistory?.status).toBe("incomplete");
    fake.close();

    const huge = line(3, at, { type: "item.completed", runId: "r", engineLocator: null, item: item("parent", "r", "a", at, { type: "assistant_message", messageId: "a", text: "x".repeat(300_000), streaming: false }) });
    const oversized = fixture([huge]);
    await oversized.waitForOpen();
    oversized.fake.send({ type: "subscribe_thread", subId: "huge", threadId: "child", after: null, includeInherited: true });
    await vi.waitFor(() => expect(oversized.frames.some((frame) => frame.type === "thread_caught_up")).toBe(true));
    const caught = oversized.frames.find((frame) => frame.type === "thread_caught_up")!;
    expect(caught.type === "thread_caught_up" && caught.inheritedHistory?.status).toBe("incomplete");
    oversized.fake.close();
  });
});

describe("fork client replay", () => {
  const forkCard = () => {
    const card = { ...demoWorld().threads["t-main"]!.card, latestRunOutcome: "completed" as const };
    delete (card as { activeRunId?: unknown }).activeRunId;
    return { ...card, forkedFrom: { threadId: "parent", epoch: "e", seq: 4, runId: "r" } };
  };
  const question = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "input.accepted" as const, inputId: `i${seq}`, from: { kind: "user" as const }, mode: "followup" as const, text: "q", clientRequestId: `c${seq}` });
  const done = (seq: number) => ({ v: 1, seq, at: "2026-11-30T00:00:00Z", type: "run.finished" as const, runId: `r${seq}`, outcome: "completed" as const });

  it("starts a cached fork fresh even when its replay rule matches", () => {
    const transport = new ScriptedTransport();
    const card = forkCard();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { "t-main": card }, bots: {}, lines: { "t-main": [question(9), done(10)] }, replayRules: { "t-main": 1 } }), save: () => {} }, demo: null });
    transport.open();
    const stop = client.watchThread("t-main");
    expect(transport.sentFrames("subscribe_thread").at(-1)).toMatchObject({ after: null, includeInherited: true });
    expect(client.getSnapshot().state.threads["t-main"]!.lines).toEqual([]);
    stop();
  });

  it("reads trimmed child lines before an already loaded inherited cursor", () => {
    const transport = new ScriptedTransport();
    const card = forkCard();
    const { client } = connectClient(transport);
    const stop = client.watchThread("t-main");
    const sub = transport.sentFrames("subscribe_thread").at(-1)!;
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
