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
    expect(files.get(sealedFileName(ENV))).toBe("c2VhbGVk");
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
    expect(order.slice(1).sort()).toEqual(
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
});
