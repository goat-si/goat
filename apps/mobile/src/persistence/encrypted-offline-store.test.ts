import { describe, expect, it } from "vite-plus/test";

import {
  dekKeyName,
  makeEncryptedOfflineStore,
  MAX_SEALED_STATE_CHARS,
  type OfflineFiles,
  type OfflineKeyStore,
  OfflineStoreRefusedError,
  sealedFileName,
  tombstoneFileName,
} from "./encrypted-offline-store";

const ENV = "env/one";

function memory() {
  const files = new Map<string, string>();
  const keys = new Map<string, string>();
  const order: string[] = [];
  const fileStore: OfflineFiles = {
    read: async (name) => files.get(name) ?? null,
    write: async (name, contents) => {
      order.push(`write ${name}`);
      files.set(name, contents);
    },
    remove: async (name) => {
      order.push(`remove ${name}`);
      files.delete(name);
    },
  };
  const keyStore: OfflineKeyStore = {
    getItem: async (key) => keys.get(key) ?? null,
    setItem: async (key, value) => void keys.set(key, value),
    removeItem: async (key) => {
      order.push(`remove-key ${key}`);
      keys.delete(key);
    },
  };
  const store = makeEncryptedOfflineStore({
    files: fileStore,
    keys: keyStore,
    randomBytes: async (n) => new Uint8Array(n).fill(0xab),
  });
  return { store, files, keys, order };
}

describe("encrypted offline store", () => {
  it("keeps the sealed state in a file and the data key in the Keychain", async () => {
    const { store, files, keys } = memory();
    expect(await store.load(ENV)).toEqual({ kind: "empty", floorMs: 0 });
    const dek = await store.ensureDek(ENV);
    expect(dek).toBe("ab".repeat(32));
    expect(await store.ensureDek(ENV)).toBe(dek);
    await store.save(ENV, "c2VhbGVk");
    expect(JSON.parse(files.get(sealedFileName(ENV)) ?? "null")).toEqual({ g: 0, s: "c2VhbGVk" });
    expect(keys.get(dekKeyName(ENV))).toBe(dek);
    expect([...files.values()].some((v) => v.includes(dek))).toBe(false);
    expect(await store.load(ENV)).toEqual({ kind: "sealed", sealed: "c2VhbGVk", dek, floorMs: 0 });
  });

  it("reports a lost data key when the sealed state outlived it", async () => {
    const { store, keys } = memory();
    await store.ensureDek(ENV);
    await store.save(ENV, "c2VhbGVk");
    keys.delete(dekKeyName(ENV));
    expect(await store.load(ENV)).toEqual({ kind: "key-lost" });
  });

  it("writes the tombstone before deleting anything and then refuses", async () => {
    const { store, files, keys, order } = memory();
    await store.ensureDek(ENV);
    await store.save(ENV, "c2VhbGVk");
    order.length = 0;
    const tombstone = await store.wipe(ENV, "ws-4401", 1_000, { active: true });
    expect(tombstone).toEqual({ reason: "ws-4401", atMs: 1_000, active: true });
    expect(order[0]).toBe(`write ${tombstoneFileName(ENV)}`);
    expect(order[3]).toBe(`write ${tombstoneFileName(ENV)}`);
    expect(order.slice(1, 3).sort()).toEqual(
      [`remove ${sealedFileName(ENV)}`, `remove-key ${dekKeyName(ENV)}`].sort(),
    );
    expect(files.has(sealedFileName(ENV))).toBe(false);
    expect(keys.has(dekKeyName(ENV))).toBe(false);
    expect(await store.load(ENV)).toEqual({ kind: "tombstoned", tombstone });
    await expect(store.save(ENV, "bmV3")).rejects.toBeInstanceOf(OfflineStoreRefusedError);
    await expect(store.ensureDek(ENV)).rejects.toBeInstanceOf(OfflineStoreRefusedError);
  });

  it("re-pairing lifts the refusal and keeps the floor", async () => {
    const { store } = memory();
    await store.wipe(ENV, "room-revoked", 5_000, { active: true });
    await store.reinstate(ENV);
    expect(await store.load(ENV)).toEqual({ kind: "empty", floorMs: 5_000 });
    // a later wipe never moves the floor back
    expect(await store.wipe(ENV, "environment-removed", 10, { active: false })).toEqual({
      reason: "environment-removed",
      atMs: 5_000,
      active: false,
    });
  });

  it("reads an unreadable tombstone as the strictest one", async () => {
    const { store, files } = memory();
    files.set(tombstoneFileName(ENV), "{not json");
    const loaded = await store.load(ENV);
    expect(loaded.kind).toBe("tombstoned");
  });

  it("caps the sealed state", async () => {
    const { store } = memory();
    await expect(store.save(ENV, "")).rejects.toBeInstanceOf(RangeError);
    await expect(store.save(ENV, "a".repeat(MAX_SEALED_STATE_CHARS + 1))).rejects.toBeInstanceOf(
      RangeError,
    );
  });

  it("finishes a wipe that was interrupted before the deletes", async () => {
    const { store, files, keys } = memory();
    await store.ensureDek(ENV);
    await store.save(ENV, "c2VhbGVk");
    const failing = makeEncryptedOfflineStore({
      files: {
        read: async (n) => files.get(n) ?? null,
        write: async (n, c) => void files.set(n, c),
        remove: async () => {
          throw new Error("disk went away");
        },
      },
      keys: {
        getItem: async (k) => keys.get(k) ?? null,
        setItem: async (k, v) => void keys.set(k, v),
        removeItem: async () => {
          throw new Error("keychain went away");
        },
      },
      randomBytes: async (n) => new Uint8Array(n),
    });
    await expect(
      failing.wipe(ENV, "environment-removed", 2_000, { active: false }),
    ).rejects.toThrow();
    // the sealed state is still on disk, but it never loads again
    expect(files.has(sealedFileName(ENV))).toBe(true);
    expect(await store.load(ENV)).toEqual({ kind: "empty", floorMs: 2_000 });
    expect(files.has(sealedFileName(ENV))).toBe(false);
    expect(keys.has(dekKeyName(ENV))).toBe(false);
    expect(JSON.parse(files.get(tombstoneFileName(ENV)) ?? "null")).toMatchObject({
      pending: false,
    });
  });

  it("never restores state saved before the last wipe", async () => {
    const { store, files, keys } = memory();
    const dek = await store.ensureDek(ENV);
    await store.wipe(ENV, "sealed-key-lost", 3_000, { active: false });
    // what a save that raced past the wipe leaves behind
    files.set(sealedFileName(ENV), JSON.stringify({ g: 0, s: "b2xk" }));
    keys.set(dekKeyName(ENV), dek);
    expect(await store.load(ENV)).toEqual({ kind: "empty", floorMs: 3_000 });
    expect(files.has(sealedFileName(ENV))).toBe(false);
    // a save after the wipe is current
    await store.ensureDek(ENV);
    await store.save(ENV, "bmV3");
    expect((await store.load(ENV)).kind).toBe("sealed");
  });

  it("only re-pairing clears an active revocation", async () => {
    const { store } = memory();
    await store.wipe(ENV, "ws-4401", 1_000, { active: true });
    for (const reason of ["environment-removed", "sealed-key-lost"] as const) {
      expect(await store.wipe(ENV, reason, 2_000, { active: false })).toEqual({
        reason: "ws-4401",
        atMs: 2_000,
        active: true,
      });
    }
    expect((await store.load(ENV)).kind).toBe("tombstoned");
    await store.reinstate(ENV);
    expect(await store.load(ENV)).toEqual({ kind: "empty", floorMs: 2_000 });
  });

  it("serializes wipes so a stale inactive write never clears a revocation", async () => {
    const files = new Map<string, string>();
    const gate = Promise.withResolvers<void>();
    const reachedGate = Promise.withResolvers<void>();
    let gated = true;
    const store = makeEncryptedOfflineStore({
      files: {
        read: async (n) => files.get(n) ?? null,
        write: async (n, c) => {
          if (gated && n === tombstoneFileName(ENV)) {
            gated = false;
            reachedGate.resolve();
            await gate.promise;
          }
          files.set(n, c);
        },
        remove: async (n) => void files.delete(n),
      },
      keys: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} },
      randomBytes: async (n) => new Uint8Array(n),
    });
    // forgetting the machine reads no tombstone and stalls on its first write...
    const forget = store.wipe(ENV, "environment-removed", 1_000, { active: false });
    await reachedGate.promise;
    // ...while the machine's 4401 revocation arrives
    const revoke = store.wipe(ENV, "ws-4401", 1_001, { active: true });
    // give the revocation every microtask turn it needs to finish if nothing holds it back
    let revoked = false;
    void revoke.then(() => {
      revoked = true;
    });
    for (let turn = 0; turn < 100 && !revoked; turn += 1) await Promise.resolve();
    gate.resolve();
    await Promise.all([forget, revoke]);
    expect(await store.load(ENV)).toEqual({
      kind: "tombstoned",
      tombstone: { reason: "ws-4401", atMs: 1_001, active: true },
    });
  });
});
