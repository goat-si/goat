import { describe, expect, it, vi } from "vite-plus/test";

import {
  makeEncryptedOfflineStore,
  sealedFileName,
  tombstoneFileName,
} from "../persistence/encrypted-offline-store";
import type { EncryptedApprovalOutbox } from "../state/encrypted-approval-outbox";
import {
  clearEncryptedOfflineDataForEnvironment,
  isRevocationClose,
  registerOfflineOutbox,
  wipeOnRevocationClose,
  wipeRevokedEnvironment,
} from "./revocation-wipe";

vi.mock("../persistence/namespaced-secure-store", () => {
  throw new Error("tests must not reach the real Keychain");
});

function deps() {
  const files = new Map<string, string>();
  const keys = new Map<string, string>();
  const store = makeEncryptedOfflineStore({
    files: {
      read: async (n) => files.get(n) ?? null,
      write: async (n, c) => void files.set(n, c),
      remove: async (n) => void files.delete(n),
    },
    keys: {
      getItem: async (k) => keys.get(k) ?? null,
      setItem: async (k, v) => void keys.set(k, v),
      removeItem: async (k) => void keys.delete(k),
    },
    randomBytes: async (n) => new Uint8Array(n).fill(1),
  });
  return { files, keys, store, now: () => 42_000 };
}

function fakeOutbox() {
  const failClosed = vi.fn<EncryptedApprovalOutbox["failClosed"]>(async (reason) => ({
    reason,
    atMs: 41_000,
    active: true,
  }));
  const outbox: EncryptedApprovalOutbox = {
    answer: vi.fn(),
    deliver: vi.fn(),
    pendingCount: vi.fn(),
    failClosed,
    dispose: vi.fn(),
  };
  return { outbox, failClosed };
}

describe("revocation wipe", () => {
  it("only close code 4401 counts as a revocation", () => {
    expect(isRevocationClose(4401)).toBe(true);
    for (const code of [1000, 1006, 4404, 4430, null, undefined])
      expect(isRevocationClose(code)).toBe(false);
  });

  it("a 4401 close fails the open outbox closed and leaves an active tombstone", async () => {
    const d = deps();
    await d.store.ensureDek("env");
    await d.store.save("env", "c2VhbGVk");
    const { outbox, failClosed } = fakeOutbox();
    registerOfflineOutbox("env", outbox);

    expect(await wipeOnRevocationClose("env", 1006, d)).toBeNull();
    expect(failClosed).not.toHaveBeenCalled();
    expect(d.files.has(sealedFileName("env"))).toBe(true);

    const tombstone = await wipeOnRevocationClose("env", 4401, d);
    expect(failClosed).toHaveBeenCalledWith("ws-4401");
    expect(tombstone).toEqual({ reason: "ws-4401", atMs: 42_000, active: true });
    expect(d.files.has(sealedFileName("env"))).toBe(false);
    expect(d.keys.size).toBe(0);
    expect(await d.store.load("env")).toEqual({ kind: "tombstoned", tombstone });
  });

  it("wipes a machine whose outbox is not open, and still wipes when the native handle fails", async () => {
    const d = deps();
    await d.store.ensureDek("env-b");
    await d.store.save("env-b", "c2VhbGVk");
    const { outbox, failClosed } = fakeOutbox();
    failClosed.mockRejectedValueOnce(new Error("handle gone"));
    registerOfflineOutbox("env-b", outbox);
    const tombstone = await wipeRevokedEnvironment("env-b", "room-revoked", d);
    expect(tombstone.active).toBe(true);
    expect(d.files.has(sealedFileName("env-b"))).toBe(false);

    const lost = await wipeRevokedEnvironment("env-c", "sealed-key-lost", d);
    expect(lost).toEqual({ reason: "sealed-key-lost", atMs: 42_000, active: false });
  });

  it("forgetting a machine wipes without refusing a later pairing", async () => {
    const d = deps();
    await d.store.ensureDek("env-d");
    await d.store.save("env-d", "c2VhbGVk");
    const tombstone = await clearEncryptedOfflineDataForEnvironment("env-d", d);
    expect(tombstone).toEqual({ reason: "environment-removed", atMs: 42_000, active: false });
    expect(JSON.parse(d.files.get(tombstoneFileName("env-d")) ?? "null")).toMatchObject(tombstone);
    expect(await d.store.load("env-d")).toEqual({ kind: "empty", floorMs: 42_000 });
  });

  it("an unregistered outbox no longer receives revocations", async () => {
    const d = deps();
    const { outbox, failClosed } = fakeOutbox();
    const unregister = registerOfflineOutbox("env-e", outbox);
    unregister();
    await wipeRevokedEnvironment("env-e", "ws-4401", d);
    expect(failClosed).not.toHaveBeenCalled();
  });
});
