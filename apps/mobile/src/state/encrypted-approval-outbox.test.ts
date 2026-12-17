import { describe, expect, it, vi } from "vite-plus/test";

import {
  makeEncryptedOfflineStore,
  type OfflineFiles,
  sealedFileName,
  tombstoneFileName,
} from "../persistence/encrypted-offline-store";
import {
  adoptEncryptedApprovalOutbox,
  MAX_OFFLINE_APPROVAL_BYTES,
  MAX_OFFLINE_APPROVALS,
  OfflineOutboxClosedError,
  offlineErrorCode,
  type OfflineOutboxNative,
  openEncryptedApprovalOutbox,
} from "./encrypted-approval-outbox";

const ENV = "env-a";

class CodedError extends Error {
  constructor(readonly code: string) {
    super(`${code}: native refused`);
  }
}

/**
 * A stand-in for the goat-pen OfflineOutbox handle with the bridge's behavior: first reply wins,
 * 256 entries, 64 KiB, expiry, leases, sealed export that only its own data key opens, revoke.
 */
function fakeNative(sealedKeys: Map<string, string>) {
  type Entry = {
    sequence: number;
    requestId: string;
    expiresMs: number;
    token?: string;
    until?: number;
  };
  let entries: Entry[] = [];
  const answered = new Set<string>();
  let next = 1;
  let revoked = false;
  const native: OfflineOutboxNative & { revokedWith?: string } = {
    enqueueApproval: async (requestId, payload, ttlMs, nowMs) => {
      if (revoked) throw new CodedError("ERR_OFFLINE_REVOKED");
      if (payload.byteLength > MAX_OFFLINE_APPROVAL_BYTES)
        throw new CodedError("ERR_OFFLINE_PAYLOAD_TOO_LARGE");
      if (answered.has(requestId)) throw new CodedError("ERR_OFFLINE_ALREADY_ANSWERED");
      if (entries.length >= MAX_OFFLINE_APPROVALS) throw new CodedError("ERR_OFFLINE_QUEUE_FULL");
      answered.add(requestId);
      entries.push({ sequence: next, requestId, expiresMs: nowMs + ttlMs });
      return next++;
    },
    leaseJSON: async (max, leaseMs, nowMs) => {
      const token = `t${nowMs}`;
      const items = entries
        .filter((e) => e.token === undefined || (e.until ?? 0) <= nowMs)
        .slice(0, max)
        .map((e) => {
          e.token = token;
          e.until = nowMs + leaseMs;
          return { sequence: e.sequence, requestId: e.requestId, envelope: `sealed-${e.sequence}` };
        });
      return JSON.stringify({ token, items });
    },
    ack: async (token, csv, nowMs) => {
      const want = new Set(csv.split(",").map(Number));
      const before = entries.length;
      entries = entries.filter(
        (e) => !(want.has(e.sequence) && e.token === token && (e.until ?? 0) > nowMs),
      );
      return before - entries.length;
    },
    purge: async (nowMs) => {
      const before = entries.length;
      entries = entries.filter((e) => e.expiresMs > nowMs);
      return before - entries.length;
    },
    pendingCount: async () => entries.length,
    exportSealedState: async (dek) => {
      const sealed = `sealed:${entries.length}:${sealedKeys.size}`;
      sealedKeys.set(sealed, dek);
      return sealed;
    },
    revoke: async (reason) => {
      revoked = true;
      entries = [];
      native.revokedWith = reason;
      return JSON.stringify({ reason });
    },
  };
  return native;
}

function setup(start = 1_000_000) {
  const files = new Map<string, string>();
  const keys = new Map<string, string>();
  const fileStore: OfflineFiles = {
    read: async (n) => files.get(n) ?? null,
    write: async (n, c) => void files.set(n, c),
    remove: async (n) => void files.delete(n),
  };
  const store = makeEncryptedOfflineStore({
    files: fileStore,
    keys: {
      getItem: async (k) => keys.get(k) ?? null,
      setItem: async (k, v) => void keys.set(k, v),
      removeItem: async (k) => void keys.delete(k),
    },
    randomBytes: async (n) => new Uint8Array(n).fill(7),
  });
  const sealedKeys = new Map<string, string>();
  let clock = start;
  const now = () => clock;
  const advance = (ms: number) => {
    clock += ms;
  };
  const natives: Array<ReturnType<typeof fakeNative>> = [];
  const factory = {
    restore: async (sealed: string, dek: string) => {
      if (sealedKeys.get(sealed) !== dek) throw new CodedError("ERR_SEALED_KEY_LOST");
      const n = fakeNative(sealedKeys);
      natives.push(n);
      return n;
    },
  };
  return { store, files, keys, sealedKeys, now, advance, factory, natives };
}

const bytes = (s: string) => new TextEncoder().encode(s);

describe("encrypted approval outbox", () => {
  it("queues once per request, saves sealed, and delivers by lease and ack", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native,
      now: s.now,
    });
    expect(
      await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() }),
    ).toEqual({
      kind: "queued",
      sequence: 1,
    });
    expect(
      await outbox.answer({ requestId: "req-1", payload: bytes("deny"), decidedAtMs: s.now() }),
    ).toEqual({
      kind: "already-answered",
    });
    const loaded = await s.store.load(ENV);
    expect(loaded.kind).toBe("sealed");

    // a send that fails acks nothing; the lease runs out and the approval goes again
    expect(await outbox.deliver(async () => [])).toBe(0);
    s.advance(30_000);
    const sent: string[] = [];
    expect(
      await outbox.deliver(async (items) => {
        sent.push(...items.map((i) => i.requestId));
        return items.map((i) => i.sequence);
      }),
    ).toBe(1);
    expect(sent).toEqual(["req-1"]);
    expect(await outbox.pendingCount()).toBe(0);
  });

  it("caps entries and payload size", async () => {
    const s = setup();
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: fakeNative(s.sealedKeys),
      now: s.now,
    });
    expect(
      await outbox.answer({
        requestId: "big",
        payload: new Uint8Array(MAX_OFFLINE_APPROVAL_BYTES + 1),
        decidedAtMs: s.now(),
      }),
    ).toEqual({ kind: "too-large" });
    for (let i = 0; i < MAX_OFFLINE_APPROVALS; i += 1) {
      expect(
        (await outbox.answer({ requestId: `r${i}`, payload: bytes("ok"), decidedAtMs: s.now() }))
          .kind,
      ).toBe("queued");
    }
    expect(
      await outbox.answer({ requestId: "one-more", payload: bytes("ok"), decidedAtMs: s.now() }),
    ).toEqual({
      kind: "queue-full",
    });
  });

  it("expires approvals before delivery", async () => {
    const s = setup();
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: fakeNative(s.sealedKeys),
      now: s.now,
    });
    await outbox.answer({
      requestId: "short",
      payload: bytes("ok"),
      decidedAtMs: s.now(),
      ttlMs: 1_000,
    });
    s.advance(1_000);
    const sent: string[] = [];
    await outbox.deliver(async (items) => {
      sent.push(...items.map((i) => i.requestId));
      return [];
    });
    expect(sent).toEqual([]);
    expect(await outbox.pendingCount()).toBe(0);
  });

  it("a lost data key fails closed on open and stale approvals never come back", async () => {
    const s = setup();
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: fakeNative(s.sealedKeys),
      now: s.now,
    });
    const decidedBefore = s.now();
    await outbox.answer({
      requestId: "req-1",
      payload: bytes("accept"),
      decidedAtMs: decidedBefore,
    });
    s.keys.clear(); // the Keychain lost the data key
    s.advance(10);
    const opened = await openEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      factory: s.factory,
      now: s.now,
    });
    expect(opened).toEqual({
      kind: "refused",
      tombstone: { reason: "sealed-key-lost", atMs: s.now(), active: false },
    });
    expect(await s.store.load(ENV)).toEqual({ kind: "empty", floorMs: s.now() });

    // a fresh outbox after re-keying refuses the approval decided before the loss
    s.advance(10);
    const fresh = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: fakeNative(s.sealedKeys),
      now: s.now,
    });
    expect(
      await fresh.answer({
        requestId: "req-1",
        payload: bytes("accept"),
        decidedAtMs: decidedBefore,
      }),
    ).toEqual({
      kind: "stale",
    });
    expect(
      (await fresh.answer({ requestId: "req-2", payload: bytes("ok"), decidedAtMs: s.now() })).kind,
    ).toBe("queued");
  });

  it("a data key that does not open the sealed state is a lost key", async () => {
    const s = setup();
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: fakeNative(s.sealedKeys),
      now: s.now,
    });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    s.sealedKeys.clear(); // the native side no longer opens it with this key
    const opened = await openEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      factory: s.factory,
      now: s.now,
    });
    expect(opened.kind).toBe("refused");
    expect(s.natives).toHaveLength(0);
  });

  it("restores across a restart with its data key", async () => {
    const s = setup();
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: fakeNative(s.sealedKeys),
      now: s.now,
    });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const opened = await openEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      factory: s.factory,
      now: s.now,
    });
    expect(opened.kind).toBe("open");
  });

  it("revocation zeroes the native outbox, tombstones and refuses", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native,
      now: s.now,
    });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const tombstone = await outbox.failClosed("ws-4401");
    expect(tombstone).toEqual({ reason: "ws-4401", atMs: s.now(), active: true });
    expect(native.revokedWith).toBe("ws-4401");
    expect(await native.pendingCount()).toBe(0);
    expect(JSON.parse(s.files.get(tombstoneFileName(ENV)) ?? "null")).toMatchObject(tombstone);
    expect(
      await outbox.answer({ requestId: "req-2", payload: bytes("ok"), decidedAtMs: s.now() + 1 }),
    ).toEqual({
      kind: "refused",
      tombstone,
    });
    expect(await outbox.deliver(async () => [1])).toBe(0);
    expect(
      await openEncryptedApprovalOutbox({
        environmentId: ENV,
        store: s.store,
        factory: s.factory,
        now: s.now,
      }),
    ).toEqual({
      kind: "refused",
      tombstone,
    });
    await expect(
      adoptEncryptedApprovalOutbox({
        environmentId: ENV,
        store: s.store,
        native: fakeNative(s.sealedKeys),
        now: s.now,
      }),
    ).rejects.toThrow(/refused/);
  });

  it("reads bridge error codes from CodedError and from the message", () => {
    expect(offlineErrorCode(new CodedError("ERR_SEALED_KEY_LOST"))).toBe("ERR_SEALED_KEY_LOST");
    expect(offlineErrorCode(new Error("ERR_OFFLINE_REVOKED: mobile: offline outbox revoked"))).toBe(
      "ERR_OFFLINE_REVOKED",
    );
    expect(offlineErrorCode(new Error("plain"))).toBeNull();
    expect(offlineErrorCode("x")).toBeNull();
  });

  it("revocation does not wait for a send in flight, and nothing is acked or saved after it", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native,
      now: s.now,
    });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const ack = vi.spyOn(native, "ack");
    const sending = Promise.withResolvers<ReadonlyArray<number>>();
    const started = Promise.withResolvers<void>();
    const delivery = outbox.deliver(() => {
      started.resolve();
      return sending.promise;
    });
    await started.promise;
    // the send is stalled; revocation lands anyway
    const tombstone = await outbox.failClosed("ws-4401");
    expect(tombstone.active).toBe(true);
    expect(native.revokedWith).toBe("ws-4401");
    expect(s.files.has(sealedFileName(ENV))).toBe(false);
    sending.resolve([1]);
    expect(await delivery).toBe(0);
    expect(ack).not.toHaveBeenCalled();
    expect(s.files.has(sealedFileName(ENV))).toBe(false);
    expect(
      await outbox.answer({ requestId: "req-2", payload: bytes("ok"), decidedAtMs: s.now() + 1 }),
    ).toEqual({
      kind: "refused",
      tombstone,
    });
  });
});

describe("encrypted approval outbox lifecycle (L2-D-wire)", () => {
  function closable(s: ReturnType<typeof setup>) {
    const native = fakeNative(s.sealedKeys);
    const close = vi.fn(async () => undefined);
    return { native: Object.assign(native, { close }), close };
  }

  it("a change whose sealed state cannot be saved closes the native outbox; the rejected answer never goes out", async () => {
    for (const failure of ["export", "save", "dek"] as const) {
      const s = setup();
      const { native, close } = closable(s);
      const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
      const savedBefore = s.files.get(sealedFileName(ENV));
      const lease = vi.spyOn(native, "leaseJSON");
      if (failure === "export") {
        vi.spyOn(native, "exportSealedState").mockRejectedValueOnce(new CodedError("ERR_OFFLINE_UNAVAILABLE"));
      } else if (failure === "save") {
        vi.spyOn(s.store, "save").mockRejectedValueOnce(new Error("disk full"));
      } else {
        vi.spyOn(s.store, "existingDek").mockRejectedValueOnce(new Error("keychain locked"));
      }
      await expect(
        outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() }),
      ).rejects.toBeDefined();
      // a failed data key read happens before any native change, so the outbox stays usable
      if (failure === "dek") {
        expect(close).not.toHaveBeenCalled();
        continue;
      }
      expect(close).toHaveBeenCalledTimes(1);
      await expect(
        outbox.answer({ requestId: "req-2", payload: bytes("ok"), decidedAtMs: s.now() }),
      ).rejects.toMatchObject({ code: "ERR_OFFLINE_CLOSED" });
      expect(await outbox.deliver(async (items) => items.map((i) => i.sequence))).toBe(0);
      expect(lease).not.toHaveBeenCalled();
      expect(s.files.get(sealedFileName(ENV))).toBe(savedBefore);
      // reopening from disk shows the truth: the rejected answer was never queued
      const opened = await openEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, factory: s.factory, now: s.now });
      if (opened.kind !== "open") throw new Error(opened.kind);
      expect(await opened.outbox.pendingCount()).toBe(0);
      expect(
        await opened.outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() }),
      ).toEqual({ kind: "queued", sequence: 1 });
    }
  });

  it("an ack whose state cannot be saved closes the native outbox", async () => {
    const s = setup();
    const { native, close } = closable(s);
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    vi.spyOn(s.store, "save").mockRejectedValueOnce(new Error("disk full"));
    await expect(outbox.deliver(async (items) => items.map((i) => i.sequence))).rejects.toThrow("disk full");
    expect(close).toHaveBeenCalledTimes(1);
    await expect(outbox.pendingCount()).rejects.toMatchObject({ code: "ERR_OFFLINE_CLOSED" });
  });

  it("fail closed drops the native keys even when the wipe or the revoke throws", async () => {
    for (const failure of ["wipe", "revoke"] as const) {
      const s = setup();
      const { native, close } = closable(s);
      const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
      if (failure === "wipe") vi.spyOn(s.store, "wipe").mockRejectedValueOnce(new Error("disk full"));
      else vi.spyOn(native, "revoke").mockRejectedValueOnce(new Error("gone"));
      const closing = outbox.failClosed("ws-4401");
      if (failure === "wipe") await expect(closing).rejects.toThrow("disk full");
      else expect((await closing).reason).toBe("ws-4401");
      expect(close).toHaveBeenCalledTimes(1);
    }
  });

  it("dispose is idempotent and refuses every later call", async () => {
    const s = setup();
    const { native, close } = closable(s);
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.dispose();
    await outbox.dispose();
    expect(close).toHaveBeenCalledTimes(1);
    await expect(
      outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() }),
    ).rejects.toBeInstanceOf(OfflineOutboxClosedError);
    expect(await outbox.deliver(async () => [])).toBe(0);
    await expect(outbox.pendingCount()).rejects.toMatchObject({ code: "ERR_OFFLINE_CLOSED" });
  });

  it("a failed adoption closes the native outbox it was handed", async () => {
    for (let i = 0; i < 3; i += 1) {
      const s = setup();
      const { native, close } = closable(s);
      vi.spyOn(s.store, "save").mockRejectedValueOnce(new Error("disk full"));
      await expect(
        adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now }),
      ).rejects.toThrow("disk full");
      expect(close).toHaveBeenCalledTimes(1);
    }
  });
});

describe("encrypted approval outbox ownership and key loss (L2-D-wire)", () => {
  it("opening again supersedes the live wrapper after its change in flight, so nothing is lost or sent twice", async () => {
    const s = setup();
    const first = fakeNative(s.sealedKeys);
    const firstClose = vi.fn(async () => undefined);
    const a = await adoptEncryptedApprovalOutbox({
      environmentId: ENV,
      store: s.store,
      native: Object.assign(first, { close: firstClose }),
      now: s.now,
    });
    // a's answer is in flight (its save is slow) when b opens
    const save = Promise.withResolvers<void>();
    const realSave = s.store.save;
    vi.spyOn(s.store, "save").mockImplementationOnce(async (id, sealed) => {
      await save.promise;
      return realSave(id, sealed);
    });
    const answering = a.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const restore = vi.spyOn(s.factory, "restore");
    const opening = openEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, factory: s.factory, now: s.now });
    await Promise.resolve();
    save.resolve();
    expect(await answering).toEqual({ kind: "queued", sequence: 1 });
    const b = await opening;
    if (b.kind !== "open") throw new Error(b.kind);
    // b read the disk after a's save (the fake export names its queue length), and a is closed
    expect(restore).toHaveBeenCalledTimes(1);
    expect(restore.mock.calls[0]![0]).toMatch(/^sealed:1:/);
    expect(firstClose).toHaveBeenCalledTimes(1);
    const lease = vi.spyOn(first, "leaseJSON");
    expect(await a.deliver(async (items) => items.map((i) => i.sequence))).toBe(0);
    expect(lease).not.toHaveBeenCalled();
    await expect(a.answer({ requestId: "req-2", payload: bytes("x"), decidedAtMs: s.now() })).rejects.toMatchObject({
      code: "ERR_OFFLINE_CLOSED",
    });
    // revocation through the live wrapper refuses everything
    const tombstone = await b.outbox.failClosed("ws-4401");
    expect(await b.outbox.answer({ requestId: "req-3", payload: bytes("x"), decidedAtMs: s.now() + 1 })).toEqual({
      kind: "refused",
      tombstone,
    });
  });

  it("two opens at once are serialized: the first is superseded by the second", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    const [x, y] = await Promise.all([
      openEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, factory: s.factory, now: s.now }),
      openEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, factory: s.factory, now: s.now }),
    ]);
    if (x.kind !== "open" || y.kind !== "open") throw new Error("not open");
    await expect(x.outbox.pendingCount()).rejects.toMatchObject({ code: "ERR_OFFLINE_CLOSED" });
    expect(await y.outbox.pendingCount()).toBe(0);
  });

  it("a data key deleted while the outbox is open fails it closed instead of making a new one", async () => {
    const s = setup();
    const { native, close } = (() => {
      const n = fakeNative(s.sealedKeys);
      const c = vi.fn(async () => undefined);
      return { native: Object.assign(n, { close: c }), close: c };
    })();
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    s.keys.clear();
    const enqueue = vi.spyOn(native, "enqueueApproval");
    const result = await outbox.answer({ requestId: "req-2", payload: bytes("ok"), decidedAtMs: s.now() });
    expect(result).toMatchObject({ kind: "refused", tombstone: { reason: "sealed-key-lost" } });
    expect(enqueue).not.toHaveBeenCalled();
    expect(s.keys.size).toBe(0);
    expect(s.files.has(sealedFileName(ENV))).toBe(false);
    expect(close).toHaveBeenCalledTimes(1);
    expect(await outbox.deliver(async (items) => items.map((i) => i.sequence))).toBe(0);
  });

  it("an ack waits for the existing data key and sends nothing more once it is gone", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const ack = vi.spyOn(native, "ack");
    expect(await outbox.deliver(async (items) => {
      s.keys.clear();
      return items.map((i) => i.sequence);
    })).toBe(0);
    expect(ack).not.toHaveBeenCalled();
    expect(await s.store.tombstone(ENV)).toMatchObject({ reason: "sealed-key-lost" });
  });

  it("dispose during a lease stops the send", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const leased = Promise.withResolvers<void>();
    const realLease = native.leaseJSON;
    vi.spyOn(native, "leaseJSON").mockImplementationOnce(async (...args) => {
      await leased.promise;
      return realLease(...args);
    });
    const send = vi.fn(async (items: ReadonlyArray<{ sequence: number }>) => items.map((i) => i.sequence));
    const delivering = outbox.deliver(send);
    await Promise.resolve();
    void outbox.dispose();
    leased.resolve();
    expect(await delivering).toBe(0);
    expect(send).not.toHaveBeenCalled();
  });
});

describe("encrypted approval outbox delivery edges (L2-D-wire review round 2)", () => {
  it("a data key deleted before a delivery sends nothing", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    s.keys.clear();
    const send = vi.fn(async (items: ReadonlyArray<{ sequence: number }>) => items.map((i) => i.sequence));
    expect(await outbox.deliver(send)).toBe(0);
    expect(send).not.toHaveBeenCalled();
    expect(await s.store.tombstone(ENV)).toMatchObject({ reason: "sealed-key-lost" });
  });

  it("reopening the environment from inside a send does not deadlock, and the old delivery acks nothing", async () => {
    const s = setup();
    const native = fakeNative(s.sealedKeys);
    const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
    await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
    const ack = vi.spyOn(native, "ack");
    let reopened: Awaited<ReturnType<typeof openEncryptedApprovalOutbox>> | null = null;
    const delivery = outbox.deliver(async (items) => {
      reopened = await openEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, factory: s.factory, now: s.now });
      return items.map((i) => i.sequence);
    });
    // the fakes settle through microtasks only: a delivery still pending after many turns waits on itself
    const stalled = (async () => {
      for (let turn = 0; turn < 1_000; turn += 1) await Promise.resolve();
      return "deadlock" as const;
    })();
    expect(await Promise.race([delivery, stalled])).toBe(0);
    expect(reopened).toMatchObject({ kind: "open" });
    expect(ack).not.toHaveBeenCalled();
  });

  it("a superseded wrapper's fail closed revokes through the live one", async () => {
    const s = setup();
    const first = fakeNative(s.sealedKeys);
    const old = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native: first, now: s.now });
    const opened = await openEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, factory: s.factory, now: s.now });
    if (opened.kind !== "open") throw new Error(opened.kind);
    const live = s.natives.at(-1)!;
    const tombstone = await old.failClosed("ws-4401");
    expect(tombstone).toMatchObject({ reason: "ws-4401", active: true });
    expect(live.revokedWith).toBe("ws-4401");
    expect(await opened.outbox.answer({ requestId: "req-1", payload: bytes("x"), decidedAtMs: s.now() + 1 })).toEqual({
      kind: "refused",
      tombstone,
    });
  });
});

describe("encrypted approval outbox revocation at the send boundary (L2-D-wire confirm round)", () => {
  it("no send starts once a revocation landed, at any microtask after the lease", async () => {
    let stopped = 0;
    for (let ticks = 0; ticks <= 20; ticks += 1) {
      const s = setup();
      const native = fakeNative(s.sealedKeys);
      const outbox = await adoptEncryptedApprovalOutbox({ environmentId: ENV, store: s.store, native, now: s.now });
      await outbox.answer({ requestId: "req-1", payload: bytes("accept"), decidedAtMs: s.now() });
      const leased = Promise.withResolvers<void>();
      const realLease = native.leaseJSON;
      vi.spyOn(native, "leaseJSON").mockImplementationOnce(async (...args) => {
        await leased.promise;
        return realLease(...args);
      });
      let revoked = false;
      let sentAfterRevoke = false;
      const send = vi.fn(async (items: ReadonlyArray<{ sequence: number }>) => {
        sentAfterRevoke ||= revoked;
        return items.map((i) => i.sequence);
      });
      const delivering = outbox.deliver(send);
      // let the delivery reach the lease, then release it and revoke after the given number of microtask turns
      for (let turn = 0; turn < 50; turn += 1) await Promise.resolve();
      leased.resolve();
      for (let turn = 0; turn < ticks; turn += 1) await Promise.resolve();
      revoked = true;
      const closing = outbox.failClosed("ws-4401");
      await delivering;
      await closing;
      expect(sentAfterRevoke, `revoked ${ticks} turns after the lease`).toBe(false);
      if (send.mock.calls.length === 0) stopped += 1;
    }
    // the window covers revocations that stop the send as well as ones after it started
    expect(stopped).toBeGreaterThan(0);
    expect(stopped).toBeLessThan(21);
  });
});
