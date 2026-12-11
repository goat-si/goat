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
