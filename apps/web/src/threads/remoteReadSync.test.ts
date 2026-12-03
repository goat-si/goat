import { describe, expect, it } from "vitest";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { RemoteReadSync, classifyRemoteReadFailure, pendingRemoteReads, remoteReadNotice, sendRemoteRead } from "./remoteReadSync.ts";

const machine = { nodeId: "air", name: "macbookair" };
const card = (over: Partial<{ unread: boolean; appliedSeq: number }> = {}) => ({ id: "t1", machine, appliedSeq: 5, unread: true, ...over });

describe("remote read sync", () => {
  it("sends a remote read once per card version while the owner still reports it unread", () => {
    const sync = new RemoteReadSync();
    const c = card();
    expect(sync.needsSync(c, { seq: 5 })).toBe(true);
    sync.claim(c);
    expect(sync.needsSync(c, { seq: 5 })).toBe(false);
    // The machine reconnects and sends the card again: a new object, tried again.
    expect(sync.needsSync(card(), { seq: 5 })).toBe(true);
  });

  it("does not send what this device has not read, what the owner already shows read, or local cards", () => {
    const sync = new RemoteReadSync();
    expect(sync.needsSync(card(), undefined)).toBe(false);
    expect(sync.needsSync(card({ appliedSeq: 9 }), { seq: 5 })).toBe(false);
    expect(sync.needsSync(card({ unread: false }), { seq: 5 })).toBe(false);
    expect(sync.needsSync({ id: "l", appliedSeq: 1, unread: true }, { seq: 1 })).toBe(false);
  });

  it("classifies failures: offline is retried, an older machine keeps reads here, refusals are failures", () => {
    expect(classifyRemoteReadFailure({ code: "unavailable", reason: "peer_unreachable", message: "", retryable: true })).toBe("pending");
    expect(classifyRemoteReadFailure({ code: "unavailable", reason: "not_connected", message: "", retryable: false })).toBe("pending");
    expect(classifyRemoteReadFailure({ code: "failed_precondition", reason: "remote_outdated", message: "", retryable: false })).toBe("local_only");
    expect(classifyRemoteReadFailure({ code: "not_found", reason: "thread_not_found", message: "", retryable: false })).toBe("failed");
  });

  it("tells the person once per machine, and again after the machine took a read and went away", () => {
    const sync = new RemoteReadSync();
    expect(sync.failed(machine, "pending")).toBe(remoteReadNotice("pending", "macbookair"));
    expect(sync.failed(machine, "pending")).toBeNull();
    sync.synced("air");
    expect(sync.failed(machine, "pending")).toContain("macbookair");
  });

  it("stops sending to a machine too old to take read marks", () => {
    const sync = new RemoteReadSync();
    expect(sync.failed(machine, "local_only")).toContain("Update macbookair");
    expect(sync.needsSync(card(), { seq: 5 })).toBe(false);
  });
});

describe("remote read sending", () => {
  const done: CommandResult = { type: "command_result", reqId: "r", ok: true };
  const air = { nodeId: "air", name: "macbookair" };
  const remote = (over: Partial<{ unread: boolean; appliedSeq: number }> = {}) => ({ id: "t1", machine: air, appliedSeq: 5, unread: true, ...over });
  const client = (results: CommandResult[]) => {
    const sent: CommandBody[] = [];
    return { sent, command: (body: CommandBody) => { sent.push(body); return Promise.resolve(results.shift() ?? done); } };
  };

  it("sends mark_read to the machine that owns the thread", async () => {
    const c = client([done]);
    const notices: string[] = [];
    await sendRemoteRead(c, new RemoteReadSync(), remote(), (m) => notices.push(m));
    expect(c.sent).toEqual([{ type: "mark_read", threadId: "t1", seq: 5, machine: air }]);
    expect(notices).toEqual([]);
  });

  it("an offline machine: told once, kept here, and sent again when its cards come back", async () => {
    const offline: CommandResult = { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "peer_unreachable", message: "", retryable: true } };
    const c = client([offline, offline, done]);
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    const positions = { "t1@air": { seq: 5 } };
    const first = remote();
    for (const card of pendingRemoteReads({ "t1@air": first }, positions, sync)) await sendRemoteRead(c, sync, card, (m) => notices.push(m));
    // The same card version is not sent again while nothing changed.
    expect(pendingRemoteReads({ "t1@air": first }, positions, sync)).toEqual([]);
    const second = remote({ appliedSeq: 5 });
    const other = { id: "t2", machine: air, appliedSeq: 2, unread: true };
    for (const card of pendingRemoteReads({ "t1@air": second, "t2@air": other }, { ...positions, "t2@air": { seq: 2 } }, sync)) await sendRemoteRead(c, sync, card, (m) => notices.push(m));
    expect(c.sent).toHaveLength(3);
    expect(notices).toEqual([remoteReadNotice("pending", "macbookair")]);
  });

  it("an older machine: told to update it, and not asked again", async () => {
    const c = client([{ type: "command_result", reqId: "r", ok: false, error: { code: "failed_precondition", reason: "remote_outdated", message: "", retryable: false } }]);
    const sync = new RemoteReadSync();
    const notices: string[] = [];
    await sendRemoteRead(c, sync, remote(), (m) => notices.push(m));
    expect(notices[0]).toContain("Update macbookair");
    expect(pendingRemoteReads({ k: remote() }, { k: { seq: 5 } }, sync)).toEqual([]);
  });
});
