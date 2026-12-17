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
