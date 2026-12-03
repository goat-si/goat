import { describe, expect, it } from "vitest";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { REMOTE_READ_RETRY_MS, RemoteReadSync, classifyRemoteReadFailure, pendingRemoteReads, remoteReadNotice, sendRemoteRead } from "./remoteReadSync.ts";

const air = { nodeId: "air", name: "macbookair" };
const remote = (over: Partial<{ unread: boolean; appliedSeq: number }> = {}) => ({ id: "t1", machine: air, appliedSeq: 5, unread: true, ...over });
const done: CommandResult = { type: "command_result", reqId: "r", ok: true };
const offline: CommandResult = { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "peer_unreachable", message: "", retryable: true } };
const outdated: CommandResult = { type: "command_result", reqId: "r", ok: false, error: { code: "failed_precondition", reason: "remote_outdated", message: "", retryable: false } };
const client = (results: CommandResult[]) => {
  const sent: CommandBody[] = [];
  return { sent, command: (body: CommandBody) => { sent.push(body); return Promise.resolve(results.shift() ?? done); } };
};
async function pass(c: ReturnType<typeof client>, sync: RemoteReadSync, cards: Record<string, ReturnType<typeof remote>>, positions: Record<string, { seq: number }>, now: number, notices: string[]) {
  for (const p of pendingRemoteReads(cards, positions, sync, now)) await sendRemoteRead(c, sync, p.key, p.card, p.seq, (m) => notices.push(m), () => now);
}

describe("remote read sync", () => {
  it("sends mark_read with the read position to the machine that owns the thread, once", async () => {
    const c = client([done]);
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    await pass(c, sync, { k: remote() }, { k: { seq: 5 } }, 0, notices);
    expect(c.sent).toEqual([{ type: "mark_read", threadId: "t1", seq: 5, machine: air }]);
    // Confirmed: the same card (or the owner still reporting it unread for newer work) is not sent again.
    await pass(c, sync, { k: remote() }, { k: { seq: 5 } }, 1, notices);
    await pass(c, sync, { k: remote({ appliedSeq: 9 }) }, { k: { seq: 5 } }, 2, notices);
    expect(c.sent).toHaveLength(1);
    expect(notices).toEqual([]);
  });

  it("does not send what this device has not read, what the owner shows read, or local cards", () => {
    const sync = new RemoteReadSync();
    expect(pendingRemoteReads({ k: remote() }, {}, sync, 0)).toEqual([]);
    expect(pendingRemoteReads({ k: remote({ unread: false }) }, { k: { seq: 5 } }, sync, 0)).toEqual([]);
    expect(pendingRemoteReads({ l: { id: "l", appliedSeq: 1, unread: true } }, { l: { seq: 1 } }, sync, 0)).toEqual([]);
  });

  it("a read made while the machine is offline is retried on the same card, after the wait", async () => {
    const c = client([offline, done]);
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    const card = remote();
    await pass(c, sync, { k: card }, { k: { seq: 5 } }, 0, notices);
    expect(notices).toEqual([remoteReadNotice("pending", "macbookair")]);
    // The link resumed without sending the card again: the unchanged card is retried once the wait is over.
    await pass(c, sync, { k: card }, { k: { seq: 5 } }, REMOTE_READ_RETRY_MS - 1, notices);
    expect(c.sent).toHaveLength(1);
    expect(sync.hasRetries()).toBe(true);
    await pass(c, sync, { k: card }, { k: { seq: 5 } }, REMOTE_READ_RETRY_MS, notices);
    expect(c.sent).toHaveLength(2);
    expect(sync.hasRetries()).toBe(false);
  });

  it("keeps the older read position when the card moved on while the machine was away", async () => {
    const c = client([offline, done]);
    const sync = new RemoteReadSync();
    await pass(c, sync, { k: remote() }, { k: { seq: 5 } }, 0, []);
    await pass(c, sync, { k: remote({ appliedSeq: 8 }) }, { k: { seq: 5 } }, REMOTE_READ_RETRY_MS, []);
    expect(c.sent.map((b) => (b as { seq: number }).seq)).toEqual([5, 5]);
  });

  it("one send at a time per thread", () => {
    const sync = new RemoteReadSync();
    sync.begin("k");
    expect(pendingRemoteReads({ k: remote() }, { k: { seq: 5 } }, sync, 0)).toEqual([]);
  });

  it("an older machine: told to update it once, and not asked again", async () => {
    const c = client([outdated]);
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    await pass(c, sync, { k: remote() }, { k: { seq: 5 } }, 0, notices);
    expect(notices[0]).toContain("Update macbookair");
    await pass(c, sync, { k: remote() }, { k: { seq: 5 } }, REMOTE_READ_RETRY_MS * 2, notices);
    expect(c.sent).toHaveLength(1);
  });

  it("tells the person once per machine, and again after the machine took a read and went away", async () => {
    const c = client([offline, offline, done, offline]);
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    await pass(c, sync, { a: remote(), b: { ...remote(), id: "t2" } }, { a: { seq: 5 }, b: { seq: 5 } }, 0, notices);
    expect(notices).toHaveLength(1);
    await pass(c, sync, { a: remote() }, { a: { seq: 5 } }, REMOTE_READ_RETRY_MS, notices);
    await pass(c, sync, { b: { ...remote(), id: "t2" } }, { b: { seq: 5 } }, REMOTE_READ_RETRY_MS, notices);
    expect(notices).toHaveLength(2);
  });

  it("classifies failures: offline is retried, an older machine keeps reads here, refusals are failures", () => {
    expect(classifyRemoteReadFailure({ code: "unavailable", reason: "peer_unreachable", message: "", retryable: true })).toBe("pending");
    expect(classifyRemoteReadFailure({ code: "unavailable", reason: "not_connected", message: "", retryable: false })).toBe("pending");
    expect(classifyRemoteReadFailure({ code: "failed_precondition", reason: "remote_outdated", message: "", retryable: false })).toBe("local_only");
    expect(classifyRemoteReadFailure({ code: "not_found", reason: "thread_not_found", message: "", retryable: false })).toBe("failed");
  });
});
