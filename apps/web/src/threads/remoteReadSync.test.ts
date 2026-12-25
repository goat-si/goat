import { describe, expect, it } from "vitest";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { attendRemoteReads, MAX_REMOTE_READS_IN_FLIGHT, REMOTE_READ_RETRY_MS, RemoteReadSync, classifyRemoteReadFailure, pendingRemoteReads, remoteReadCommands, remoteReadNotice, sendRemoteRead, sendRemoteReads } from "./remoteReadSync.ts";

const air = { nodeId: "air", name: "macbookair" };
const remote = (over: Partial<{ unread: boolean; appliedSeq: number }> = {}) => ({ id: "t1", machine: air, appliedSeq: 5, unread: true, ...over });
const done: CommandResult = { type: "command_result", reqId: "r", ok: true };
const offline: CommandResult = { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "peer_unreachable", message: "", retryable: true } };
const outdated: CommandResult = { type: "command_result", reqId: "r", ok: false, error: { code: "failed_precondition", reason: "remote_outdated", message: "", retryable: false } };
const client = (results: CommandResult[]) => {
  const sent: CommandBody[] = [];
  return { sent, readAttended: () => true, command: (body: CommandBody) => { sent.push(body); return Promise.resolve(results.shift() ?? done); } };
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
    // The browser gives up after 15 s while the peer route may take 30 s: that is not a refusal.
    expect(classifyRemoteReadFailure({ code: "unknown_outcome", reason: "no_answer", message: "", retryable: false })).toBe("pending");
    expect(classifyRemoteReadFailure({ code: "timeout", reason: "no_answer", message: "", retryable: true })).toBe("pending");
  });
});

describe("remote read load", () => {
  const card = (id: string, nodeId = "air") => ({ id, machine: { nodeId, name: nodeId }, appliedSeq: 5, unread: true });

  it("starts at most MAX_REMOTE_READS_IN_FLIGHT sends at once, and the next ones as sends finish", () => {
    const sync = new RemoteReadSync();
    const cards = Object.fromEntries(Array.from({ length: 10 }, (_, i) => ["k" + i, card("t" + i)]));
    const positions = Object.fromEntries(Object.keys(cards).map((k) => [k, { seq: 5 }]));
    const first = pendingRemoteReads(cards, positions, sync, 0);
    expect(first).toHaveLength(MAX_REMOTE_READS_IN_FLIGHT);
    for (const p of first) sync.begin(p.key);
    expect(pendingRemoteReads(cards, positions, sync, 0)).toEqual([]);
    sync.synced(first[0]!.key, "air", 5);
    expect(pendingRemoteReads(cards, positions, sync, 0)).toHaveLength(1);
  });

  it("a machine that could not be reached is not tried again, for any thread, until the wait is over", () => {
    const sync = new RemoteReadSync();
    sync.begin("k0");
    sync.failed("k0", { nodeId: "air", name: "air" }, "pending", 0, 5);
    const cards = { k1: card("t1"), k2: card("t2"), k3: card("t3", "studio") };
    const positions = { k1: { seq: 5 }, k2: { seq: 5 }, k3: { seq: 5 } };
    expect(pendingRemoteReads(cards, positions, sync, 1).map((p) => p.key)).toEqual(["k3"]);
    expect(pendingRemoteReads(cards, positions, sync, REMOTE_READ_RETRY_MS).map((p) => p.key)).toEqual(["k1", "k2", "k3"]);
  });

  it("a read the machine refused is not sent again at that position", () => {
    const sync = new RemoteReadSync();
    sync.begin("k");
    sync.failed("k", { nodeId: "air", name: "air" }, "failed", 0, 5);
    expect(pendingRemoteReads({ k: card("t") }, { k: { seq: 5 } }, sync, REMOTE_READ_RETRY_MS * 3)).toEqual([]);
    expect(pendingRemoteReads({ k: card("t") }, { k: { seq: 6 } }, sync, REMOTE_READ_RETRY_MS * 3)).toHaveLength(1);
  });
});

describe("remote reads in batches", () => {
  const cards = (n: number, nodeId: string) => Object.fromEntries(Array.from({ length: n }, (_, i) => [nodeId + i, { id: nodeId + "-t" + i, machine: { nodeId, name: nodeId }, unread: true }]));
  const at5 = (all: Record<string, unknown>) => Object.fromEntries(Object.keys(all).map((key) => [key, { seq: 5 }]));
  const marked = (failed: unknown[] = []) => ({ type: "command_result", reqId: "r", ok: true, value: { markReadMany: { failed } } }) as CommandResult;
  const commands = (all: ReturnType<typeof cards>, sync: RemoteReadSync, now = 0) => remoteReadCommands(pendingRemoteReads(all, at5(all), sync, now, true), sync, true);

  it("sends one command per machine, whatever the number of threads", async () => {
    const all = { ...cards(120, "air"), ...cards(700, "studio"), ...cards(1, "mini") };
    const sync = new RemoteReadSync();
    const c = client([]);
    c.command = (body: CommandBody) => { c.sent.push(body); return Promise.resolve(marked()); };
    const first = commands(all, sync);
    expect(first.map((reads) => reads.length)).toEqual([120, 500, 1]);
    await Promise.all(first.map((reads) => sendRemoteReads(c, sync, reads, () => {})));
    expect(c.sent.map((b) => b.type)).toEqual(["mark_read_many", "mark_read_many", "mark_read"]);
    expect(commands(all, sync).map((reads) => reads.length)).toEqual([200]);
  });

  it("says which reads no person made and never sends them with a person's own", async () => {
    const all = cards(4, "air");
    const sync = new RemoteReadSync();
    const c = client([]);
    c.command = (body: CommandBody) => { c.sent.push(body); return Promise.resolve(marked()); };
    attendRemoteReads(["air0", "air1"], false);
    await Promise.all(commands(all, sync).map((reads) => sendRemoteReads(c, sync, reads, () => {})));
    const sent = (c.sent as Array<{ entries: Array<{ threadId: string }>; attended?: boolean }>).map((b) => [b.attended, b.entries.map((e) => e.threadId)]);
    expect(sent).toEqual([[false, ["air-t0", "air-t1"]], [undefined, ["air-t2", "air-t3"]]]);
    // The person touches one of them; a host that cannot tell reads apart gets the older command.
    attendRemoteReads(["air0"], true);
    c.sent.length = 0;
    await sendRemoteRead(c, sync, "air0", all.air0!, 6, () => {});
    c.readAttended = () => false;
    await sendRemoteRead(c, sync, "air1", all.air1!, 6, () => {});
    expect(c.sent.map((b) => "attended" in b)).toEqual([false, false]);
    attendRemoteReads(["air1"], true);
  });

  it("keeps to the limit of commands on the way, with one batch per machine", () => {
    const all = Object.assign({}, ...["a", "b", "c", "d", "e"].map((node) => cards(10, node))) as ReturnType<typeof cards>;
    const sync = new RemoteReadSync();
    const first = commands(all, sync);
    expect(first).toHaveLength(MAX_REMOTE_READS_IN_FLIGHT);
    for (const { key, card } of first[0]!.slice(0, 5)) sync.begin(key, "batch:" + card.machine!.nodeId);
    expect(commands(cards(10, "a"), sync)).toEqual([]);
    expect(sync.room()).toBe(MAX_REMOTE_READS_IN_FLIGHT - 1);
  });

  it("an older machine gets single reads after it refused the batch, without a notice or a wait", async () => {
    const all = cards(6, "air");
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    const c = client([outdated]);
    for (const reads of commands(all, sync)) await sendRemoteReads(c, sync, reads, (m) => notices.push(m), () => 0);
    const next = commands(all, sync);
    expect(next.map((reads) => reads.length)).toEqual([1, 1, 1, 1]);
    for (const reads of next) await sendRemoteReads(c, sync, reads, (m) => notices.push(m), () => 0);
    expect(c.sent.map((b) => b.type)).toEqual(["mark_read_many", "mark_read", "mark_read", "mark_read", "mark_read"]);
    expect(notices).toEqual([]);
  });

  it("a thread that is gone fails alone; the others are confirmed", async () => {
    const all = cards(3, "air");
    const sync = new RemoteReadSync();
    const c = client([marked([{ threadId: "air-t1", code: "not_found", reason: "thread_not_found" }])]);
    for (const reads of commands(all, sync)) await sendRemoteReads(c, sync, reads, () => {}, () => 0);
    const later = Object.fromEntries(Object.keys(all).map((key) => [key, { seq: 6 }]));
    expect(pendingRemoteReads(all, at5(all), sync, REMOTE_READ_RETRY_MS, true)).toEqual([]);
    expect(pendingRemoteReads(all, later, sync, REMOTE_READ_RETRY_MS, true)).toHaveLength(3);
  });

  it("an unreachable machine keeps the whole batch for one retry after the wait", async () => {
    const all = cards(3, "air");
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    for (const reads of commands(all, sync)) await sendRemoteReads(client([offline]), sync, reads, (m) => notices.push(m), () => 0);
    expect(notices).toHaveLength(1);
    expect(commands(all, sync, 1)).toEqual([]);
    expect(commands(all, sync, REMOTE_READ_RETRY_MS).map((reads) => reads.length)).toEqual([3]);
  });
});
