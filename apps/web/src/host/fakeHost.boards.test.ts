import { expect, it, vi } from "vitest";
import { FakeBoards } from "./fake-host/boards.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost, FAKE_BOARD_OWNER_THREAD_ID } from "./fakeHost.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

const boardId = `brd_${FAKE_BOARD_OWNER_THREAD_ID}`;

it("serves the fixture board, cursors, subscriptions and actions", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-11-28T15:41:00.000Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  // The fake host opens on its own schedule; frames sent before that are dropped.
  await vi.waitFor(() => { if (host.state !== "open") throw new Error("not open yet"); });
  const result = (reqId: string) => frames.find((f) => f.type === "command_result" && f.reqId === reqId);
  // Each frame is answered (its command_result, or the status a subscribe starts); pushed updates follow in order.
  const send = async (frame: { readonly type: string; readonly reqId?: string; readonly subId?: string; readonly [field: string]: unknown }) => {
    host.send(frame as ClientFrame);
    await vi.waitFor(() => {
      const answered = frame.reqId ? result(frame.reqId) : frames.some((f) => "subId" in f && f.subId === frame.subId);
      if (!answered) throw new Error("not answered yet");
    });
  };
  const act = (reqId: string, action: object) => send({ type: "board_action", reqId, clientRequestId: reqId, action });
  await send({ type: "subscribe_host_status", subId: "status" });
  expect(frames).toContainEqual(expect.objectContaining({ type: "host_status", boardWs: true }));
  await send({ type: "subscribe_board", reqId: "sub", boardId });
  expect(result("sub")).toMatchObject({ ok: true, value: { boardSubscription: { boardId, afterSeq: 14, summary: { highWater: 14 } } } });
  await act("read", { action: "read", input: { boardId, limit: 3 } });
  expect(result("read")).toMatchObject({ value: { boardAction: { result: { events: [{ seq: 12 }, { seq: 13 }, { seq: 14 }], nextAfterSeq: 14, more: false } } } });
  await act("page", { action: "read", input: { boardId, afterSeq: 2, epoch: "e1", limit: 2 } });
  expect(result("page")).toMatchObject({ value: { boardAction: { result: { events: [{ seq: 3 }, { seq: 4 }], nextAfterSeq: 4, more: true } } } });
  await act("epoch", { action: "read", input: { boardId, afterSeq: 1, epoch: "old" } });
  expect(result("epoch")).toMatchObject({ ok: false, error: { reason: "epoch_mismatch", details: { currentEpoch: "e1" } } });
  const input = { boardId, kind: "instruction", text: "Ship it", clientRequestId: "post-key" };
  await act("expired", { action: "read", input: { boardId, afterSeq: -1, epoch: "e1" } });
  expect(result("expired")).toMatchObject({ ok: false, error: { reason: "cursor_expired", details: { retainedFromSeq: 1 } } });
  await send({ type: "subscribe_board", reqId: "resume", boardId, afterSeq: 12, epoch: "e1" });
  expect(frames.filter((f) => f.type === "board_update" && f.update.type === "event").map((f) => f.type === "board_update" && f.update.type === "event" && f.update.event.seq)).toEqual([13, 14]);
  await act("post1", { action: "post", input });
  await act("post2", { action: "post", input });
  expect(result("post1")).toMatchObject({ value: { boardAction: { result: { event: { seq: 15 }, replayed: false } } } });
  expect(result("post2")).toMatchObject({ value: { boardAction: { result: { event: { seq: 15 }, replayed: true } } } });
  expect(frames.filter((f) => f.type === "board_update" && f.update.type === "event" && f.update.event.seq === 15)).toHaveLength(1);
  await act("conflict", { action: "plan_update", input: { boardId, expectedRevision: 0, outcomes: [] } });
  expect(result("conflict")).toMatchObject({ ok: false, error: { reason: "plan_conflict", details: { currentRevision: 1 } } });
  await act("plan", { action: "plan_update", input: { boardId, expectedRevision: 1, outcomes: [] } });
  expect(result("plan")).toMatchObject({ ok: true, value: { boardAction: { result: { plan: { revision: 2 } } } } });
  expect(frames).toContainEqual(expect.objectContaining({ type: "board_update", update: expect.objectContaining({ type: "plan" }) }));
  await act("join", { action: "join_thread", boardId, threadId: "t-billing" });
  expect(result("join")).toMatchObject({ value: { boardAction: { result: { membership: { threadKey: "t-billing", origin: "explicit_join", joinedAtSeq: 16 } } } } });
  expect(frames).toContainEqual(expect.objectContaining({ type: "board_update", update: expect.objectContaining({ type: "member" }) }));
  await send({ type: "subscribe_board", reqId: "unknown", boardId: "brd_missing" });
  expect(result("unknown")).toMatchObject({ value: { boardSubscription: { boardId: "brd_missing", afterSeq: 0 } } });
  expect(result("unknown")).not.toHaveProperty("value.boardSubscription.summary");
  await send({ type: "unsubscribe_board", reqId: "unsub", boardId });
  const before = frames.length;
  await act("post3", { action: "post", input: { ...input, clientRequestId: "other" } });
  expect(frames.slice(before).filter((f) => f.type === "board_update")).toHaveLength(0);
  const machine = { nodeId: "peer", name: "Studio" };
  await send({ type: "subscribe_board", reqId: "remote", boardId, machine });
  expect(result("remote")).toMatchObject({ value: { boardSubscription: { summary: { highWater: 14 } } } });
  await send({ type: "board_action", reqId: "remotePost", clientRequestId: "remotePost", machine, action: { action: "post", input } });
  expect(frames).toContainEqual(expect.objectContaining({ type: "board_update", machine, boardId,
    update: expect.objectContaining({ type: "event", event: expect.objectContaining({ seq: 15 }) }) }));
  host.close();
});

it("exercises typed v2 routing, compact reads, archives and negotiated updates", () => {
  const fake = new FakeBoards(() => "2026-12-17T12:00:00Z");
  fake.subscribe(boardId);
  expect(fake.action({ action: "channel", input: { boardId, op: "create", channel: "test" } })).toMatchObject({ updates: [{ type: "summary" }] });
  fake.subscribe(boardId, undefined, undefined, true);
  expect(fake.action({ action: "channel", input: { boardId, op: "subscribe", channel: "#test", memberId: "@release-bot" } }))
    .toMatchObject({ updates: [{ type: "channels" }, { type: "summary" }] });
  const input = { boardId, kind: "instruction" as const, text: "가".repeat(3000), clientRequestId: "p", to: ["@owner", "@release-bot", "#test"], outcomeId: "out_2" };
  expect(fake.action({ action: "post", input })).toMatchObject({ value: { result: { event: { seq: 15, channel: "test", outcomeId: "out_2", to: ["mem_1", "mem_2"] } } } });
  const compact = fake.action({ action: "read", input: { boardId, channel: "test", tail: 1, compact: true } });
  expect(compact).toMatchObject({ value: { result: { events: [{ seq: 15 }] } } });
  expect(new TextEncoder().encode(JSON.stringify(compact)).length).toBeLessThanOrEqual(6144);
  expect(fake.action({ action: "read", input: { boardId, seqs: [15, 1, 90, 90] } })).toMatchObject({
    value: { result: { events: [{ seq: 1 }, { seq: 15, text: input.text }], unavailableSeqs: [90] } },
  });
  expect(fake.action({ action: "channel", input: { boardId, op: "archive", channel: "test" } })).toMatchObject({ value: { result: { channel: { archived: true } } } });
  expect(fake.action({ action: "post", input: { ...input, clientRequestId: "after" } })).toMatchObject({ error: { reason: "invalid_input" } });

  // Board status returns live roster + unread counts + healthy stall state while a member is working.
  expect(fake.action({ action: "status", boardId })).toMatchObject({
    value: {
      action: "status",
      result: {
        boardId,
        summary: { highWater: 15 },
        roster: expect.arrayContaining([
          expect.objectContaining({ memberId: "mem_1", isOwner: true, state: "waiting", readSeq: 9, unreadCount: 6 }),
          expect.objectContaining({ memberId: "mem_2", state: "working" }),
        ]),
        stall: { stalled: false, alertsSent: 0, dormant: false },
      },
    },
  });

  // Explicit operator wake resolves owner (default), @alias, and refuses unknown targets.
  expect(fake.action({ action: "wake", input: { boardId, urgent: true } })).toMatchObject({
    value: { action: "wake", result: { boardId, memberId: "mem_1", threadKey: FAKE_BOARD_OWNER_THREAD_ID, urgent: true, delivered: true } },
  });
  expect(fake.action({ action: "wake", input: { boardId, member: "@release-bot" } })).toMatchObject({
    value: { action: "wake", result: { boardId, memberId: "mem_2", urgent: false, delivered: true } },
  });
  expect(fake.action({ action: "wake", input: { boardId, member: "@nobody" } })).toMatchObject({
    error: { reason: "invalid_input" },
  });
});
