// Thread boards on the shared client (board_ws/1): what goes on the wire and which board hears an update.
import { describe, expect, it, vi } from "vitest";
import type { BoardUpdate, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { memoryStorage } from "../outbox.ts";
import { HostClientCore } from "./core.ts";
import type { HostClientPlatform, HostClientTransport } from "./platform.ts";

function setup() {
  const sent: ClientFrame[] = [];
  let deliver: (frame: HostFrame) => void = () => {};
  const transport: HostClientTransport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame: (cb) => { deliver = cb; return () => {}; },
    onState: () => () => {},
    close: () => {},
  };
  const platform = {
    timers: { setTimeout: () => ({}), clearTimeout: () => {} },
    queueMicrotask: (run: () => void) => run(),
    hasAnimationFrames: () => false,
    requestAnimationFrame: vi.fn<(run: () => void) => number>(() => 0),
    cancelAnimationFrame: vi.fn<(handle: number) => void>(),
    documentHidden: () => false,
    perfHook: () => undefined,
    monotonicNow: () => 0,
    recordSendTrace: vi.fn<HostClientPlatform["recordSendTrace"]>(),
    sendTraceDigest: (id: string) => `digest:${id}`,
    recordCardsReset: vi.fn<HostClientPlatform["recordCardsReset"]>(),
    hostHttpBase: () => "http://host.test",
    sanitizeProviders: () => [],
    remoteThreadContextError: () => null,
    remoteProviderFlowsOutdatedError: vi.fn<HostClientPlatform["remoteProviderFlowsOutdatedError"]>(),
    botSessionThreadId: vi.fn<HostClientPlatform["botSessionThreadId"]>(() => "bot-thread"),
    computerUseStopped: vi.fn<HostClientPlatform["computerUseStopped"]>(),
    warn: vi.fn(),
    error: vi.fn(),
  } satisfies HostClientPlatform;
  const client = new HostClientCore(transport, { outbox: memoryStorage(), cache: null, demo: null, platform });
  return { client, sent, deliver: (frame: unknown) => deliver(frame as HostFrame) };
}

const summary = (boardId: string): BoardUpdate => ({
  type: "summary",
  summary: {
    boardId, ownerThreadId: "t-owner", epoch: "e1", highWater: 3, retainedFromSeq: 1,
    activeMemberCount: 1, planRevision: 0, tombstoned: false, readOnly: false,
  },
});

describe("a feed that joins later", () => {
  it("opens at once on an open connection, takes its own frames and names a subscription like the others", () => {
    const { client, sent, deliver } = setup();
    const opened = vi.fn();
    const taken = vi.fn((frame: HostFrame) => "subId" in frame && frame.subId === "late-1");
    client.joinFeed((send, nextSubId) => ({
      onOpen: () => { opened(); send({ type: "unsubscribe", subId: nextSubId("late") }); },
      onClosed: () => {},
      onFrame: taken,
    }));
    if (opened.mock.calls.length === 0) throw new Error("the feed did not open");
    expect((sent.at(-1) as { subId: string }).subId).toMatch(/^late-\d+$/);
    deliver({ type: "external_jobs", subId: "late-1" });
    expect(taken).toHaveBeenCalledTimes(1);
  });
});

describe("board watch", () => {
  it("subscribes with the resume cursor, routes updates to their board and unsubscribes once", async () => {
    const { client, sent, deliver } = setup();
    const heard = vi.fn();
    const watch = client.subscribeBoard("brd_t-owner", heard, { afterSeq: 2, epoch: "e1" });
    const frame = sent.at(-1) as { type: string; reqId: string; boardId: string; afterSeq: number; epoch: string };
    expect(frame).toMatchObject({ type: "subscribe_board", boardId: "brd_t-owner", afterSeq: 2, epoch: "e1" });
    expect(frame).not.toHaveProperty("clientRequestId");
    deliver({ type: "command_result", reqId: frame.reqId, ok: true, value: { boardSubscription: { boardId: "brd_t-owner", afterSeq: 2 } } });
    await expect(watch.answer).resolves.toMatchObject({ ok: true });

    deliver({ type: "board_update", boardId: "brd_t-owner", update: summary("brd_t-owner") });
    deliver({ type: "board_update", boardId: "brd_t-other", update: summary("brd_t-other") });
    expect(heard).toHaveBeenCalledTimes(1);
    expect(heard).toHaveBeenCalledWith(summary("brd_t-owner"));

    watch.close();
    watch.close();
    expect(sent.filter((f) => f.type === "unsubscribe_board")).toHaveLength(1);
    deliver({ type: "board_update", boardId: "brd_t-owner", update: summary("brd_t-owner") });
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("opts in to channels without a resume cursor", async () => {
    const { client, sent, deliver } = setup();
    const heard = vi.fn();
    const boardId = "brd_t-owner";
    const watch = client.subscribeBoard(boardId, heard, { v2: true });
    const frame = sent.at(-1) as { reqId: string };
    expect(frame).toMatchObject({ type: "subscribe_board", boardId, v2: true });
    expect(frame).not.toHaveProperty("afterSeq");
    deliver({ type: "command_result", reqId: frame.reqId, ok: true, value: { boardSubscription: { boardId, afterSeq: 0 } } });
    await watch.answer;
    const update = { type: "channels", boardId, revision: 1, channels: [] };
    deliver({ type: "board_update", boardId, update });
    expect(heard).toHaveBeenCalledWith(update);
    watch.close();
  });

  it("sends a board action as a command with its own request ids", () => {
    const { client, sent } = setup();
    void client.boardAction({ action: "join_thread", boardId: "brd_t-owner", threadId: "t-worker" });
    expect(sent.at(-1)).toMatchObject({
      type: "board_action",
      action: { action: "join_thread", boardId: "brd_t-owner", threadId: "t-worker" },
      reqId: expect.any(String),
      clientRequestId: expect.any(String),
    });
  });
});

it("isolates local and remote watches and targets board commands by machine", () => {
  const { client, sent, deliver } = setup();
  const machine = { nodeId: "peer", name: "Studio" };
  const boardId = "brd_t-owner";
  const status = sent.find(f => f.type === "subscribe_host_status")!;
  deliver({ type: "host_status", subId: status.subId, remoteBoard: true, boardWs: true });
  const local = vi.fn(), remote = vi.fn();
  const here = client.subscribeBoard(boardId, local);
  const there = client.subscribeBoard(boardId, remote, undefined, machine);
  deliver({ type: "board_update", boardId, update: summary(boardId), machine: { ...machine, name: "Renamed" } });
  expect(remote).toHaveBeenCalledOnce();
  expect(local).not.toHaveBeenCalled();
  deliver({ type: "board_update", boardId, update: summary(boardId) });
  expect(local).toHaveBeenCalledOnce();
  expect(remote).toHaveBeenCalledOnce();
  void client.boardAction({ action: "summary", boardId }, machine);
  there.close();
  here.close();
  expect(sent.filter(f => f.type === "subscribe_board" || f.type === "unsubscribe_board" || f.type === "board_action")
    .map(f => [f.type, "machine" in f ? f.machine : null])).toEqual([
      ["subscribe_board", null], ["subscribe_board", machine], ["board_action", machine],
      ["unsubscribe_board", machine], ["unsubscribe_board", null],
    ]);
});

it("never sends a remote board command to an older host that could ignore machine", async () => {
  const { client, sent } = setup();
  const machine = { nodeId: "peer", name: "Studio" };
  const watch = client.subscribeBoard("brd_t", vi.fn(), undefined, machine);
  await expect(watch.answer).resolves.toMatchObject({ ok: false, error: { reason: "remote_outdated" } });
  watch.close();
  await expect(client.boardAction({ action: "summary", boardId: "brd_t" }, machine)).resolves.toMatchObject({ ok: false });
  expect(sent.some(f => f.type.includes("board"))).toBe(false);
});
