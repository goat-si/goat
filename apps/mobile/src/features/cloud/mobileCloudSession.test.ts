import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-secure-store", () => ({
  getItemAsync: vi.fn(async () => null),
  setItemAsync: vi.fn(async () => undefined),
  deleteItemAsync: vi.fn(async () => undefined),
}));

vi.mock("react-native", () => ({
  AppState: { addEventListener: vi.fn(() => ({ remove: vi.fn() })) },
}));
import {
  MOBILE_CLOUD_ENTITLEMENT_KEY,
  MOBILE_CLOUD_META_KEY,
  MOBILE_CLOUD_NOISE_KEY,
  MOBILE_CLOUD_ROOM_KEY,
  createMobileCloudSessionController,
  pruneAccountPenMachines,
  type MobileAccountRoomBridge,
  type SecureKeyValueStore,
} from "./mobileCloudSession";

function makeMemoryStore(): SecureKeyValueStore & { readonly map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItemAsync: async (k) => map.get(k) ?? null,
    setItemAsync: async (k, v) => {
      map.set(k, v);
    },
    deleteItemAsync: async (k) => {
      map.delete(k);
    },
  };
}

function makeFakeBridge() {
  let presenceCb: ((ev: { roomId: string; snapshotJson: string }) => void) | null = null;
  let stateCb: ((ev: { roomId: string; state: string }) => void) | null = null;
  const stopAccountRoom = vi.fn(async () => undefined);
  const subscribeAccountRoom = vi.fn(async () => "room_1");
  const requestAccountPhoneAdmit = vi.fn(async () => ({
    requestId: "req_phone_1",
    code: "482913",
    machineName: "Mac Studio",
    nodeId: "node_mac_1",
    noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    expiresAt: "2026-12-10T05:00:00Z",
  }));
  const bridge: MobileAccountRoomBridge = {
    newIdentity: async () => ({
      noiseKey: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
      noisePub: "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
    }),
    signPubFromKey: async () => "DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD",
    subscribeAccountRoom,
    updateAccountRoomNetworkState: vi.fn(async () => undefined),
    stopAccountRoom,
    // Same shape as @goat/mobile-pen-native: (roomId, listener), events only for that room.
    onAccountRoomPresence: (roomId, cb) => {
      if (roomId === "room_1") presenceCb = cb;
      return { remove: () => { presenceCb = null; } };
    },
    onAccountRoomState: (roomId, cb) => {
      if (roomId === "room_1") stateCb = cb;
      return { remove: () => { stateCb = null; } };
    },
    onAccountRoomError: (_roomId, _cb) => ({ remove: () => undefined }),
    requestAccountPhoneAdmit,
  };
  return {
    bridge,
    stopAccountRoom,
    subscribeAccountRoom,
    requestAccountPhoneAdmit,
    emitPresence: (json: string) => presenceCb?.({ roomId: "room_1", snapshotJson: json }),
    emitState: (state: string) => stateCb?.({ roomId: "room_1", state }),
  };
}

describe("mobileCloudSession Keychain, T6 SAS approval, Account Room & Sign-Out fencing", () => {
  it("persists secrets only in SecureStore, requests T6 Desktop SAS approval, subscribes to E2EE room, and wipes everything on sign-out", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => fake.bridge,
    });

    await ctrl.applySignedInPayload({
      accountId: "acct_mobile_1",
      email: "owner@trygoat.ai",
      provider: "google",
      meshId: "mesh_1",
      entitlement: "ent_jwt_token",
      members: [
        {
          nodeId: "node_mac_1",
          name: "Mac Studio",
          noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
          relays: ["https://relay.trygoat.ai"],
        },
      ],
    });

    expect(store.map.has(MOBILE_CLOUD_META_KEY)).toBe(true);
    expect(store.map.get(MOBILE_CLOUD_ENTITLEMENT_KEY)).toBe("ent_jwt_token");
    expect(ctrl.getSnapshot().status).toBe("signed_in");

    // Request 1-click Desktop approval -> surfaces 6-digit SAS code (T6).
    const pending = await ctrl.requestDesktopApproval({
      machine: ctrl.getSnapshot().account!.machines[0]!,
      assertionJson: `{"body":"x","sig":"y"}`,
      deviceName: "Jun's iPhone",
      platform: "ios",
      requestId: "req-1",
    });
    expect(pending.code).toBe("482913");
    expect(ctrl.getSnapshot().status).toBe("awaiting_approval");
    expect(store.map.has(MOBILE_CLOUD_NOISE_KEY)).toBe(true);

    // Provision 32-byte E2EE roomKey received over listed-client Noise_IK session -> subscribes to Account Room.
    await ctrl.provisionAccountRoomKey({
      roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE",
      relayUrl: "https://relay.trygoat.ai",
    });
    expect(store.map.get(MOBILE_CLOUD_ROOM_KEY)).toBe("EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE");
    expect(fake.subscribeAccountRoom).toHaveBeenCalledTimes(1);

    fake.emitState("connected");
    fake.emitPresence(
      JSON.stringify({
        accountId: "acct_mobile_1",
        nodes: [{ nodeId: "node_mac_1", name: "Mac Studio", online: true, lastSeenMs: 12345 }],
      }),
    );
    expect(ctrl.getSnapshot().roomState).toBe("connected");
    expect(ctrl.getSnapshot().account?.machines[0]?.lastSeenMs).toBe(12345);

    // Revocation (4401) marks machine revoked immediately.
    await ctrl.markMachineRevoked("node_mac_1", 99999);
    expect(ctrl.getSnapshot().account?.machines[0]?.revokedAt).toBe(99999);
    expect(ctrl.getSnapshot().account?.machines[0]?.online).toBe(false);

    // Sign-out (T4) immediately stops Account Room and deletes all Keychain items!
    await ctrl.signOut();
    expect(fake.stopAccountRoom).toHaveBeenCalledWith("room_1");
    expect(store.map.size).toBe(0);
    expect(ctrl.getSnapshot().status).toBe("signed_out");
    expect(ctrl.getSnapshot().account).toBeNull();
  });

  it("refuses oversized payloads (>2048B) before writing to Keychain/Keystore", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => fake.bridge,
    });
    await expect(
      ctrl.provisionAccountRoomKey({ roomKey: "A".repeat(2500) }),
    ).rejects.toThrow(/2048/);
    expect(store.map.size).toBe(0);
  });

  it("stops an in-flight subscribeAccountRoom immediately when signOut races it (P1 #6)", async () => {
    const store = makeMemoryStore();
    let resolveSub!: (id: string) => void;
    let markSubStarted!: () => void;
    const subStarted = new Promise<void>((r) => { markSubStarted = r; });
    const stopAccountRoom = vi.fn(async () => undefined);
    const bridge: MobileAccountRoomBridge = {
      newIdentity: async () => ({
        noiseKey: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        noisePub: "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
      }),
      signPubFromKey: async () => "DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD",
      subscribeAccountRoom: () => {
        markSubStarted();
        return new Promise<string>((r) => { resolveSub = r; });
      },
      updateAccountRoomNetworkState: vi.fn(async () => undefined),
      stopAccountRoom,
      onAccountRoomPresence: () => ({ remove: () => undefined }),
      onAccountRoomState: () => ({ remove: () => undefined }),
      onAccountRoomError: () => ({ remove: () => undefined }),
    };
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => bridge,
    });
    await ctrl.applySignedInPayload({
      accountId: "acct_race_1",
      email: "race@trygoat.ai",
      provider: "google",
      members: [
        {
          nodeId: "node_1",
          name: "Mac",
          noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
          relays: ["https://relay.trygoat.ai"],
        },
      ],
    });
    await ctrl.ensurePhoneIdentity();

    // Start async provision/subscribe, then immediately signOut before subscribe resolves.
    const provisionPromise = ctrl.provisionAccountRoomKey({
      roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE",
      relayUrl: "https://relay.trygoat.ai",
    });
    // Wait deterministically until subscribeAccountRoom is in flight, then signOut.
    await subStarted;
    await ctrl.signOut();
    resolveSub("room_stale_99");
    await provisionPromise;

    expect(stopAccountRoom).toHaveBeenCalledWith("room_stale_99");
    expect(ctrl.getSnapshot().status).toBe("signed_out");
    expect(store.map.size).toBe(0);
  });

  it("fences restore and applySignedInPayload against racing signOut, retains activeRoomId on stop failure, and refuses signed_in when machine registration fails", async () => {
    const map = new Map<string, string>();
    const metaHold: { resolve?: (v: string | null) => void; held: boolean } = { held: false };
    const store: SecureKeyValueStore = {
      getItemAsync: async (k) => {
        if (k === MOBILE_CLOUD_META_KEY && !metaHold.held) {
          metaHold.held = true;
          return new Promise<string | null>((r) => { metaHold.resolve = r; });
        }
        return map.get(k) ?? null;
      },
      setItemAsync: async (k, v) => { map.set(k, v); },
      deleteItemAsync: async (k) => { map.delete(k); },
    };
    let failNextStop = true;
    const stopCalls: string[] = [];
    const fake = makeFakeBridge();
    fake.bridge.stopAccountRoom = async (roomId) => {
      stopCalls.push(roomId);
      if (failNextStop) {
        failNextStop = false;
        throw new Error("transient native stop error");
      }
    };
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => fake.bridge,
    });

    // 1. restore() racing signOut() MUST NOT resurrect signed-in state.
    const restorePromise = ctrl.restore();
    await ctrl.signOut();
    metaHold.resolve?.(
      JSON.stringify({
        accountId: "acct_stale",
        email: "stale@trygoat.ai",
        provider: "google",
        machines: [],
      }),
    );
    await restorePromise;
    expect(ctrl.getSnapshot().status).toBe("signed_out");
    expect(ctrl.getSnapshot().account).toBeNull();

    // 2. Machine registration failure inside completeApprovedMachineConnection MUST NOT emit signed_in.
    await ctrl.applySignedInPayload({
      accountId: "acct_2",
      email: "owner@trygoat.ai",
      provider: "google",
      members: [
        {
          nodeId: "node_mac_2",
          name: "Mac Mini",
          noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
          relays: ["https://relay.trygoat.ai"],
        },
      ],
    });
    await ctrl.requestDesktopApproval({
      machine: ctrl.getSnapshot().account!.machines[0]!,
      assertionJson: `{"body":"x","sig":"y"}`,
      deviceName: "iPhone",
      platform: "ios",
      requestId: "req-2",
    });
    await expect(
      ctrl.completeApprovedMachineConnection({
        machine: ctrl.getSnapshot().account!.machines[0]!,
        fetchRoomKeyOverPen: async () => ({
          roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE",
          relayUrl: "https://relay.trygoat.ai",
        }),
        onConnected: async () => {
          throw new Error("registerPen failed");
        },
      }),
    ).rejects.toThrow(/registerPen failed/);
    expect(ctrl.getSnapshot().status).toBe("awaiting_approval");

    // 3. stopAccountRoom failure retains activeRoomId so a retry signOut actually stops it.
    await ctrl.provisionAccountRoomKey({
      roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE",
      relayUrl: "https://relay.trygoat.ai",
    });
    await ctrl.signOut();
    expect(stopCalls).toEqual(["room_1"]);
    expect(ctrl.getSnapshot().error).toContain("transient native stop error");
    await ctrl.signOut();
    expect(stopCalls).toEqual(["room_1", "room_1"]);
    expect(ctrl.getSnapshot().error).toBeNull();
  });
});


describe("mobileCloudSession Account Room listeners, large accounts and sign-out pruning", () => {
  const NOISE_PUB = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

  function membersFor(count: number) {
    return Array.from({ length: count }, (_, i) => ({
      nodeId: "node_" + "abcdefghijklmnopqrstuvwxyz".slice(0, 20) + String(i).padStart(4, "0"),
      name: "Workstation number " + i + " in the studio",
      noisePub: NOISE_PUB,
      relays: ["https://relay.trygoat.ai", "https://158-180-76-7.sslip.io"],
    }));
  }

  it("subscribes to Account Room events with the native (roomId, listener) signature", async () => {
    const store = makeMemoryStore();
    const roomListeners = new Map<string, Map<string, (ev: never) => void>>();
    const on = (kind: string) => (roomId: string, cb: (ev: never) => void) => {
      // The native module keys listeners by room; a call without a room id registers nothing usable.
      const byRoom = roomListeners.get(kind) ?? new Map<string, (ev: never) => void>();
      byRoom.set(roomId, cb);
      roomListeners.set(kind, byRoom);
      return { remove: () => byRoom.delete(roomId) };
    };
    const emit = (kind: string, roomId: string, ev: unknown) => {
      const cb = roomListeners.get(kind)?.get(roomId);
      if (typeof cb === "function") (cb as (e: unknown) => void)(ev);
    };
    const fake = makeFakeBridge();
    const bridge: MobileAccountRoomBridge = {
      ...fake.bridge,
      onAccountRoomPresence: on("presence"),
      onAccountRoomState: on("state"),
      onAccountRoomError: on("error"),
    };
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => bridge });
    await ctrl.applySignedInPayload({
      accountId: "acct_rooms",
      email: "rooms@trygoat.ai",
      provider: "google",
      members: [{ nodeId: "node_mac_1", name: "Mac Studio", noisePub: NOISE_PUB, relays: ["https://relay.trygoat.ai"] }],
    });
    await ctrl.ensurePhoneIdentity();
    await ctrl.provisionAccountRoomKey({ roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE", relayUrl: "https://relay.trygoat.ai" });

    emit("state", "room_1", { roomId: "room_1", state: "connected" });
    emit("presence", "room_1", {
      roomId: "room_1",
      snapshotJson: JSON.stringify({ accountId: "acct_rooms", nodes: [{ nodeId: "node_mac_1", name: "Mac Studio", online: true, lastSeenMs: 4242 }] }),
    });
    emit("error", "room_1", { roomId: "room_1", message: "relay dropped" });

    expect(ctrl.getSnapshot().account?.machines[0]?.lastSeenMs).toBe(4242);
    expect(ctrl.getSnapshot().roomState).toBe("error");
    expect(ctrl.getSnapshot().error).toContain("relay dropped");
  });

  it("signs in to an account with more than nine machines without exceeding the 2048-byte SecureStore item cap", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });

    await ctrl.applySignedInPayload({
      accountId: "acct_many",
      email: "many@trygoat.ai",
      provider: "google",
      meshId: "mesh_many",
      members: membersFor(12),
    });

    expect(ctrl.getSnapshot().status).toBe("signed_in");
    expect(ctrl.getSnapshot().account?.machines).toHaveLength(12);
    for (const [key, value] of store.map) {
      expect(new TextEncoder().encode(value).length, key).toBeLessThanOrEqual(2048);
    }

    // A fresh launch restores every machine from the stored items.
    const relaunched = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await relaunched.restore();
    expect(relaunched.getSnapshot().status).toBe("signed_in");
    expect(relaunched.getSnapshot().account?.machines.map((m) => m.nodeId)).toEqual(membersFor(12).map((m) => m.nodeId));

    // Signing out removes every stored item, chunks included.
    await relaunched.signOut();
    expect(store.map.size).toBe(0);
  });

  it("prunes the Pen machines registered with the account key when signing out", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const pruneAccountMachines = vi.fn(async (_phoneKeyRef: string) => undefined);
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => fake.bridge,
      pruneAccountMachines,
    } as Parameters<typeof createMobileCloudSessionController>[0]);
    await ctrl.applySignedInPayload({
      accountId: "acct_prune",
      email: "prune@trygoat.ai",
      provider: "google",
      members: [{ nodeId: "node_mac_1", name: "Mac Studio", noisePub: NOISE_PUB, relays: ["https://relay.trygoat.ai"] }],
    });

    await ctrl.signOut();

    expect(pruneAccountMachines).toHaveBeenCalledTimes(1);
    expect(pruneAccountMachines).toHaveBeenCalledWith(MOBILE_CLOUD_NOISE_KEY);
    expect(ctrl.getSnapshot().status).toBe("signed_out");
  });
});

describe("mobileCloudSession chunked metadata durability", () => {
  const NOISE_PUB = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
  const manyMembers = (count: number, tag: string) =>
    Array.from({ length: count }, (_, i) => ({
      nodeId: "node_" + tag + "_" + "abcdefghijklmnop" + String(i).padStart(4, "0"),
      name: "Machine " + tag + " " + i + " in the studio",
      noisePub: NOISE_PUB,
      relays: ["https://relay.trygoat.ai", "https://158-180-76-7.sslip.io"],
    }));
  const payload = (accountId: string, count: number, tag: string) => ({
    accountId,
    email: accountId + "@trygoat.ai",
    provider: "google" as const,
    members: manyMembers(count, tag),
  });

  it("keeps the previous account readable when a chunked write stops part-way", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await ctrl.applySignedInPayload(payload("acct_v1", 12, "a"));

    // The next write dies after its first part, as if the app were killed.
    let partWrites = 0;
    const setItem = store.setItemAsync;
    store.setItemAsync = async (k, v) => {
      if (k.includes(".part")) {
        partWrites += 1;
        if (partWrites > 1) throw new Error("app killed");
      }
      await setItem(k, v);
    };
    await expect(ctrl.applySignedInPayload(payload("acct_v1", 14, "b"))).rejects.toThrow(/app killed/);
    store.setItemAsync = setItem;

    const relaunched = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await relaunched.restore();
    expect(relaunched.getSnapshot().status).toBe("signed_in");
    expect(relaunched.getSnapshot().account?.machines.map((m) => m.nodeId)).toEqual(manyMembers(12, "a").map((m) => m.nodeId));

    // Sign-out also removes the half-written slot.
    await relaunched.signOut();
    expect([...store.map.keys()]).toEqual([]);
  });

  it("serializes concurrent writers so the stored account is one complete version", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await ctrl.applySignedInPayload(payload("acct_c", 11, "a"));
    await Promise.all([
      ctrl.applySignedInPayload(payload("acct_c", 13, "b")),
      ctrl.markMachineRevoked(manyMembers(11, "a")[0]!.nodeId, 777),
      ctrl.applySignedInPayload(payload("acct_c", 15, "c")),
    ]);
    const relaunched = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await relaunched.restore();
    const restored = relaunched.getSnapshot().account?.machines ?? [];
    const expected = ctrl.getSnapshot().account?.machines ?? [];
    expect(restored.map((m) => m.nodeId)).toEqual(expected.map((m) => m.nodeId));
    // Only one slot holds parts after the writes settle.
    const slots = new Set([...store.map.keys()].filter((k) => k.includes(".part")).map((k) => k.split(".part")[0]));
    expect(slots.size).toBe(1);
  });

  it("wipes orphan parts on sign-out and reports a part that could not be deleted", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    // Orphans left by an interrupted first chunked write: parts with no header pointing at them.
    store.map.set(MOBILE_CLOUD_META_KEY + ".s0.part0", "orphan-a");
    store.map.set(MOBILE_CLOUD_META_KEY + ".s1.part3", "orphan-b");
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await ctrl.signOut();
    expect(store.map.size).toBe(0);
    expect(ctrl.getSnapshot().error).toBeNull();

    await ctrl.applySignedInPayload(payload("acct_w", 12, "a"));
    const failingKey = MOBILE_CLOUD_META_KEY + ".s0.part1";
    const del = store.deleteItemAsync;
    store.deleteItemAsync = async (k) => {
      if (k === failingKey) throw new Error("keychain busy");
      await del(k);
    };
    await ctrl.signOut();
    expect(ctrl.getSnapshot().status).toBe("signed_out");
    expect(ctrl.getSnapshot().error).toMatch(/could not be erased/);
    // Everything else was still attempted and removed.
    expect([...store.map.keys()]).toEqual([failingKey]);
  });

  it("never lets a stale restore delete the metadata of a newer session", async () => {
    const map = new Map<string, string>();
    let hold: ((v: string | null) => void) | null = null;
    let held = false;
    const store: SecureKeyValueStore = {
      getItemAsync: async (k) => {
        if (k === MOBILE_CLOUD_META_KEY && !held) {
          held = true;
          return new Promise<string | null>((r) => { hold = r; });
        }
        return map.get(k) ?? null;
      },
      setItemAsync: async (k, v) => { map.set(k, v); },
      deleteItemAsync: async (k) => { map.delete(k); },
    };
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    const staleRestore = ctrl.restore();
    await ctrl.signOut();
    await ctrl.applySignedInPayload(payload("acct_new", 12, "n"));
    // The stale restore now reads damaged metadata and would clean it up.
    (hold as unknown as (v: string | null) => void)("{not json");
    await staleRestore;
    expect(ctrl.getSnapshot().account?.accountId).toBe("acct_new");
    const relaunched = createMobileCloudSessionController({ store: { ...store, getItemAsync: async (k) => map.get(k) ?? null }, loadPenBridge: async () => fake.bridge });
    await relaunched.restore();
    expect(relaunched.getSnapshot().account?.accountId).toBe("acct_new");
  });
});

describe("mobileCloudSession storage failures during restore and sign-out", () => {
  const NOISE_PUB = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
  const members = Array.from({ length: 12 }, (_, i) => ({
    nodeId: "node_io_abcdefghijklmnop" + String(i).padStart(4, "0"),
    name: "Machine io " + i + " in the studio",
    noisePub: NOISE_PUB,
    relays: ["https://relay.trygoat.ai", "https://158-180-76-7.sslip.io"],
  }));

  it("keeps a large account when one part cannot be read for a moment, and restores it on the next try", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const first = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await first.applySignedInPayload({ accountId: "acct_io", email: "io@trygoat.ai", provider: "google", members });
    const stored = new Map(store.map);

    let failOnce = true;
    const get = store.getItemAsync;
    store.getItemAsync = async (k) => {
      if (failOnce && k.includes(".part1")) {
        failOnce = false;
        throw new Error("keychain locked");
      }
      return get(k);
    };
    const relaunched = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await relaunched.restore();
    expect(relaunched.getSnapshot().status).toBe("signed_out");
    expect(relaunched.getSnapshot().error).toMatch(/Could not read account data/);
    expect(store.map).toEqual(stored);

    await relaunched.restore();
    expect(relaunched.getSnapshot().status).toBe("signed_in");
    expect(relaunched.getSnapshot().account?.machines).toHaveLength(12);
  });

  it("reports a failed secret wipe even when the Account Room also failed to stop", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    fake.bridge.stopAccountRoom = async () => {
      throw new Error("native stop error");
    };
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge });
    await ctrl.applySignedInPayload({
      accountId: "acct_both",
      email: "both@trygoat.ai",
      provider: "google",
      members: [{ nodeId: "node_mac_1", name: "Mac Studio", noisePub: NOISE_PUB, relays: ["https://relay.trygoat.ai"] }],
    });
    await ctrl.ensurePhoneIdentity();
    await ctrl.provisionAccountRoomKey({ roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE", relayUrl: "https://relay.trygoat.ai" });
    const del = store.deleteItemAsync;
    store.deleteItemAsync = async (k) => {
      if (k === MOBILE_CLOUD_ROOM_KEY) throw new Error("keychain busy");
      await del(k);
    };

    await ctrl.signOut();

    const error = ctrl.getSnapshot().error ?? "";
    expect(error).toContain("native stop error");
    expect(error).toMatch(/could not be erased/);
  });
});

describe("sign-out prune of the account's Pen machines", () => {
  it("hands the direct-address forget to the queued removal and reports one that did not finish", async () => {
    const forget = vi.fn(async (_ids: readonly string[], _storedBeforeMs: number) => undefined);
    const removeAccountApprovedMachines = vi.fn(
      async (_ref: string, forgetDirectAddrs?: (ids: readonly string[], storedBeforeMs: number) => Promise<void>) => {
        await forgetDirectAddrs?.(["n1"], 42);
        return { removed: ["n1"], restored: [], hintsForgotten: true };
      },
    );
    await pruneAccountPenMachines(MOBILE_CLOUD_NOISE_KEY, {
      machines: async () => ({ removeAccountApprovedMachines }),
      forgetDirectAddrs: forget,
    });
    expect(removeAccountApprovedMachines).toHaveBeenCalledWith(MOBILE_CLOUD_NOISE_KEY, forget);
    expect(forget).toHaveBeenCalledWith(["n1"], 42);

    removeAccountApprovedMachines.mockResolvedValueOnce({ removed: ["n1"], restored: [], hintsForgotten: false });
    await expect(
      pruneAccountPenMachines(MOBILE_CLOUD_NOISE_KEY, {
        machines: async () => ({ removeAccountApprovedMachines }),
        forgetDirectAddrs: forget,
      }),
    ).rejects.toThrow(/could not be erased/);
  });

  it("signs out and shows the failure when the prune could not erase everything", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => fake.bridge,
      pruneAccountMachines: async () => {
        throw new Error("The direct addresses of this account's machines could not be erased from this phone.");
      },
    } as Parameters<typeof createMobileCloudSessionController>[0]);
    await ctrl.signOut();
    expect(ctrl.getSnapshot().status).toBe("signed_out");
    expect(ctrl.getSnapshot().error).toMatch(/could not be erased/);
  });
});

describe("phone identity across sign-out", () => {
  it("never lets an old session's late key write replace or delete a newer session's key", async () => {
    const store = makeMemoryStore();
    let releaseFirstWrite!: () => void;
    const firstWriteHeld = new Promise<void>((resolve) => { releaseFirstWrite = resolve; });
    let writes = 0;
    const set = store.setItemAsync;
    store.setItemAsync = async (k, v) => {
      if (k === MOBILE_CLOUD_NOISE_KEY && writes++ === 0) await firstWriteHeld;
      await set(k, v);
    };
    const fake = makeFakeBridge();
    let n = 0;
    fake.bridge.newIdentity = vi.fn(async () => ({ noiseKey: `key-${++n}`, noisePub: `pub-${n}` }));
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge } as Parameters<typeof createMobileCloudSessionController>[0]);

    const oldSession = ctrl.ensurePhoneIdentity();
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory microtasks run; it waits for no clock or child.
    await new Promise((resolve) => setTimeout(resolve, 0));
    const signedOut = ctrl.signOut();
    const newSession = ctrl.ensurePhoneIdentity();
    releaseFirstWrite();
    await expect(oldSession).rejects.toThrow(/Signed out/);
    await signedOut;
    const fresh = await newSession;
    expect(fresh.noiseKey).toBe("key-2");
    expect(store.map.get(MOBILE_CLOUD_NOISE_KEY)).toBe("key-2");
  });
});

describe("sign-out retires the key before anything is awaited", () => {
  it("a sign-out whose room stops late never deletes the key a newer session created meanwhile", async () => {
    const store = makeMemoryStore();
    const fake = makeFakeBridge();
    let n = 0;
    fake.bridge.newIdentity = vi.fn(async () => ({ noiseKey: `key-${++n}`, noisePub: `pub-${n}` }));
    const ctrl = createMobileCloudSessionController({ store, loadPenBridge: async () => fake.bridge } as Parameters<typeof createMobileCloudSessionController>[0]);
    await ctrl.applySignedInPayload({
      accountId: "acct_late_stop",
      email: "late@trygoat.ai",
      provider: "google",
      members: [{ nodeId: "node_mac_1", name: "Mac Studio", noisePub: "A".repeat(43), relays: ["https://relay.trygoat.ai"] }],
    });
    await ctrl.ensurePhoneIdentity();
    await ctrl.provisionAccountRoomKey({ roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE", relayUrl: "https://relay.trygoat.ai" });
    expect(fake.subscribeAccountRoom).toHaveBeenCalledTimes(1);
    let releaseStop!: () => void;
    fake.stopAccountRoom.mockImplementationOnce(() => new Promise<undefined>((resolve) => { releaseStop = () => resolve(undefined); }));

    const signedOut = ctrl.signOut();
    const next = await ctrl.ensurePhoneIdentity(); // a newer session while the old room is still stopping
    releaseStop();
    await signedOut;
    expect(next.noiseKey).not.toBe("key-1");
    expect(store.map.get(MOBILE_CLOUD_NOISE_KEY)).toBe(next.noiseKey);
  });
});

describe("sign-out retires the account key's media inside the identity queue", () => {
  async function signedInController(overrides: {
    readonly store?: ReturnType<typeof makeMemoryStore>;
    readonly retireOwnerMedia?: (phoneKeyRef: string) => Promise<unknown>;
    readonly pruneAccountMachines?: (phoneKeyRef: string) => Promise<unknown>;
  }) {
    const store = overrides.store ?? makeMemoryStore();
    const fake = makeFakeBridge();
    let n = 0;
    fake.bridge.newIdentity = vi.fn(async () => ({ noiseKey: "key-" + ++n, noisePub: "pub-" + n }));
    const ctrl = createMobileCloudSessionController({
      store,
      loadPenBridge: async () => fake.bridge,
      retireOwnerMedia: overrides.retireOwnerMedia,
      pruneAccountMachines: overrides.pruneAccountMachines,
    } as Parameters<typeof createMobileCloudSessionController>[0]);
    await ctrl.ensurePhoneIdentity();
    return { ctrl, store };
  }

  it("deletes the key, retires its media and prunes its machines before a newer session writes a key", async () => {
    const order: string[] = [];
    const store = makeMemoryStore();
    const del = store.deleteItemAsync;
    store.deleteItemAsync = async (k) => {
      if (k === MOBILE_CLOUD_NOISE_KEY) order.push("delete");
      await del(k);
    };
    const set = store.setItemAsync;
    store.setItemAsync = async (k, v) => {
      if (k === MOBILE_CLOUD_NOISE_KEY) order.push("write " + v);
      await set(k, v);
    };
    let releasePrune!: () => void;
    const retireOwnerMedia = vi.fn(async (ref: string) => {
      order.push("retire " + ref);
      return "committed";
    });
    const pruneAccountMachines = vi.fn(async () => {
      order.push("prune");
      await new Promise<void>((resolve) => { releasePrune = resolve; });
    });
    const { ctrl } = await signedInController({ store, retireOwnerMedia, pruneAccountMachines });
    order.length = 0;

    const signedOut = ctrl.signOut();
    const next = ctrl.ensurePhoneIdentity();
    for (let i = 0; i < 50 && order.length < 3; i++) {
      // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory microtasks run; it waits for no clock or child.
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
    expect(order).toEqual(["delete", "retire " + MOBILE_CLOUD_NOISE_KEY, "prune"]);
    releasePrune();
    await signedOut;
    const fresh = await next;
    expect(order).toEqual(["delete", "retire " + MOBILE_CLOUD_NOISE_KEY, "prune", "write " + fresh.noiseKey]);
    expect(ctrl.getSnapshot().error).toBeNull();
  });

  it("retires nothing when the key could not be deleted, and still prunes and reports it", async () => {
    const store = makeMemoryStore();
    store.deleteItemAsync = async (k) => {
      if (k === MOBILE_CLOUD_NOISE_KEY) throw new Error("keychain locked");
      store.map.delete(k);
    };
    const retireOwnerMedia = vi.fn(async () => "committed");
    const pruneAccountMachines = vi.fn(async () => undefined);
    const { ctrl } = await signedInController({ store, retireOwnerMedia, pruneAccountMachines });
    await ctrl.signOut();
    expect(retireOwnerMedia).not.toHaveBeenCalled();
    expect(pruneAccountMachines).toHaveBeenCalledWith(MOBILE_CLOUD_NOISE_KEY);
    expect(ctrl.getSnapshot().error).toMatch(/could not be erased/);
  });

  it("reports a retirement that native did not commit and still prunes", async () => {
    const retireOwnerMedia = vi.fn(async () => {
      throw new Error("The signed-out account's media could not be stopped on this phone.");
    });
    const pruneAccountMachines = vi.fn(async () => undefined);
    const { ctrl } = await signedInController({ retireOwnerMedia, pruneAccountMachines });
    await ctrl.signOut();
    expect(pruneAccountMachines).toHaveBeenCalledTimes(1);
    expect(ctrl.getSnapshot().status).toBe("signed_out");
    expect(ctrl.getSnapshot().error).toMatch(/media could not be stopped/);
  });

  it("runs overlapping sign-outs one after the other, each retiring after its own delete", async () => {
    const order: string[] = [];
    const store = makeMemoryStore();
    const del = store.deleteItemAsync;
    store.deleteItemAsync = async (k) => {
      if (k === MOBILE_CLOUD_NOISE_KEY) order.push("delete");
      await del(k);
    };
    const retireOwnerMedia = vi.fn(async () => {
      order.push("retire");
      return "committed";
    });
    const pruneAccountMachines = vi.fn(async () => {
      order.push("prune");
    });
    const { ctrl } = await signedInController({ store, retireOwnerMedia, pruneAccountMachines });
    order.length = 0;
    const first = ctrl.signOut();
    const second = ctrl.signOut();
    const next = ctrl.ensurePhoneIdentity();
    await Promise.all([first, second]);
    const fresh = await next;
    expect(order).toEqual(["delete", "retire", "prune", "delete", "retire", "prune"]);
    expect(store.map.get(MOBILE_CLOUD_NOISE_KEY)).toBe(fresh.noiseKey);
  });

  it("names the account key with the prefix the media retirement tags", async () => {
    const { isRetirablePenOwner } = await import("../../connection/penHttpTunnel");
    expect(isRetirablePenOwner(MOBILE_CLOUD_NOISE_KEY)).toBe(true);
  });
});
