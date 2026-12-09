import { describe, expect, it, vi } from "vite-plus/test";
import type {
  AccountRoomPresenceEvent,
  PhoneAdmissionAdmittedEvent,
  PhoneAdmissionQueuedEvent,
} from "@goat/mobile-pen-native";
import {
  createMobileAccountDiscoveryController,
  decodeAndFilterAccountRoomPresence,
  detectAccountMismatch,
  type DiscoveryNativeBridge,
} from "./mobileAccountDiscovery";
import { createMobileOAuthSecureStore, type MobileOAuthSession } from "./mobileOAuthSecureStore";

const NODE_A = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const NODE_PUB_A = "M".repeat(43);
const DEV_RELAY = "https://dev-relay.trygoat.ai";

function makeMemoryStore(initialSession?: MobileOAuthSession) {
  const map = new Map<string, string>();
  const invalidated: string[] = [];
  const store = createMobileOAuthSecureStore({
    keychain: {
      getItem: async (k) => map.get(k) ?? null,
      setItem: async (k, v) => {
        map.set(k, v);
      },
      deleteItem: async (k) => {
        map.delete(k);
      },
    },
    invalidation: {
      readInvalidatedIds: async () => [...invalidated],
      recordInvalidatedId: async (id) => {
        invalidated.unshift(id);
      },
    },
  });
  return { store, map, invalidated, seed: () => (initialSession ? store.saveSession(initialSession) : Promise.resolve()) };
}

function makeNativeHarness(nativeChannel: "dev" | "release" | null = "dev") {
  let presenceCb: ((ev: AccountRoomPresenceEvent) => void) | null = null;
  let queuedCb: ((ev: PhoneAdmissionQueuedEvent) => void) | null = null;
  let admittedCb: ((ev: PhoneAdmissionAdmittedEvent) => void) | null = null;

  const native: DiscoveryNativeBridge = {
    newIdentity: vi.fn(async () => ({ noiseKey: "N".repeat(43), noisePub: "P".repeat(43) })),
    signPubFromKey: vi.fn(async () => "S".repeat(43)),
    normalizePenDeviceName: vi.fn(async () => "juns-iphone"),
    signDeviceStartProof: vi.fn(async () => "start_sig"),
    signDevicePollProof: vi.fn(async () => "poll_sig"),
    verifyLoginToken: vi.fn(),
    penChannel: vi.fn(async () => nativeChannel),
    allowedRelays: vi.fn(async () => [DEV_RELAY]),
    subscribeChannelAccountRoom: vi.fn(async () => "sub_room_1"),
    stopAccountRoom: vi.fn(async () => undefined),
    onAccountRoomPresence: vi.fn((_roomId, cb) => {
      presenceCb = cb;
      return { remove: () => { presenceCb = null; } };
    }),
    onAccountRoomState: vi.fn(() => ({ remove: () => undefined })),
    onAccountRoomError: vi.fn(() => ({ remove: () => undefined })),
    requestPhoneAccountAdmission: vi.fn(async () => "adm_1"),
    cancelPhoneAccountAdmission: vi.fn(async () => undefined),
    addPhoneAdmissionListener: vi.fn((handlers) => {
      queuedCb = handlers.onQueued ?? null;
      admittedCb = handlers.onAdmitted ?? null;
      return {
        remove: () => {
          queuedCb = null;
          admittedCb = null;
        },
      };
    }),
  };

  return {
    native,
    emitPresence: (ev: AccountRoomPresenceEvent) => presenceCb?.(ev),
    emitQueued: (ev: PhoneAdmissionQueuedEvent) => queuedCb?.(ev),
    emitAdmitted: (ev: PhoneAdmissionAdmittedEvent) => admittedCb?.(ev),
  };
}

function makeSignedInSession(): MobileOAuthSession {
  return {
    sessionId: "ms_session_01",
    accountId: "acct_owner_1",
    sub: "sub_owner_1",
    email: "owner@trygoat.ai",
    displayName: "Owner",
    provider: "google",
    loginUrl: "https://auth.trygoat.ai",
    channel: "dev",
    noiseKeyBase64: "N".repeat(43),
    noisePubBase64: "P".repeat(43),
    signPubBase64: "S".repeat(43),
    assertionJson: '{"body":"b","sig":"s"}',
    meshId: "mesh_01",
    roster: [{ nodeId: NODE_A, noisePub: NODE_PUB_A, meshId: "mesh_01", name: "Mac Studio" }],
    expiresAtMs: 2_000_000_000_000,
    signedInAtMs: 1_700_000_000_000,
  };
}

describe("mobileAccountDiscovery", () => {
  it("enforces exact (meshId, nodeId, noisePub) roster match, channel isolation, and relay allowlist on presence", () => {
    const roster = [{ nodeId: NODE_A, noisePub: NODE_PUB_A, meshId: "mesh_01", name: "Mac Studio" }];

    // Valid presence
    const ok = decodeAndFilterAccountRoomPresence(
      {
        nodeId: NODE_A,
        online: true,
        metaJson: JSON.stringify({
          channel: "dev",
          meshId: "mesh_01",
          noisePub: NODE_PUB_A,
          relays: [DEV_RELAY, "https://evil.attacker.invalid"],
        }),
      },
      "dev",
      roster,
      [DEV_RELAY],
    );
    expect(ok).toEqual({
      nodeId: NODE_A,
      meshId: "mesh_01",
      noisePub: NODE_PUB_A,
      channel: "dev",
      relays: [DEV_RELAY],
      online: true,
      name: "Mac Studio",
    });

    // Cross-channel presence rejected
    expect(
      decodeAndFilterAccountRoomPresence(
        {
          nodeId: NODE_A,
          online: true,
          metaJson: JSON.stringify({ channel: "release", meshId: "mesh_01", noisePub: NODE_PUB_A }),
        },
        "dev",
        roster,
        [DEV_RELAY],
      ),
    ).toBeNull();

    // Spoofed noisePub rejected even with valid nodeId & meshId
    expect(
      decodeAndFilterAccountRoomPresence(
        {
          nodeId: NODE_A,
          online: true,
          metaJson: JSON.stringify({ channel: "dev", meshId: "mesh_01", noisePub: "X".repeat(43) }),
        },
        "dev",
        roster,
        [DEV_RELAY],
      ),
    ).toBeNull();

    // Mismatched meshId rejected
    expect(
      decodeAndFilterAccountRoomPresence(
        {
          nodeId: NODE_A,
          online: true,
          metaJson: JSON.stringify({ channel: "dev", meshId: "mesh_other", noisePub: NODE_PUB_A }),
        },
        "dev",
        roster,
        [DEV_RELAY],
      ),
    ).toBeNull();
  });

  it("detects different-account machines and unlinked QR machines without mutating them", () => {
    const summary = detectAccountMismatch("acct_a", [
      { nodeId: "n1", accountId: "acct_a" },
      { nodeId: "n2", accountId: "acct_b" },
      { nodeId: "n3" }, // QR-paired (unlinked)
    ]);
    expect(summary).toEqual({
      hasDifferentAccount: true,
      differentAccountCount: 1,
      unlinkedQrCount: 1,
      sameAccountCount: 1,
    });
  });

  it("fails closed when app variant channel disagrees with native Pen channel", async () => {
    const { store } = makeMemoryStore();
    const { native } = makeNativeHarness("release");
    const ctrl = createMobileAccountDiscoveryController({
      appVariant: "development",
      expectedChannel: "dev",
      deviceName: "iPhone",
      platform: "ios",
      secureStore: store,
      native,
    });

    await ctrl.hydrate();
    expect(ctrl.getSnapshot().phase).toBe("channel_mismatch");
    expect(ctrl.getSnapshot().machines).toEqual([]);
  });

  it("bootstraps roster -> 1-tap connect -> SAS waiting -> admitted -> room-key E2EE presence -> clean sign-out", async () => {
    const { store, seed } = makeMemoryStore(makeSignedInSession());
    await seed();
    const { native, emitQueued, emitAdmitted, emitPresence } = makeNativeHarness("dev");
    const registered: string[] = [];

    const ctrl = createMobileAccountDiscoveryController({
      appVariant: "development",
      expectedChannel: "dev",
      deviceName: "Jun's iPhone",
      platform: "ios",
      secureStore: store,
      native,
      now: () => 1_800_000_000_000,
      listPairedMachines: async () =>
        registered.map((nodeId) => ({
          nodeId,
          noisePub: NODE_PUB_A,
          relays: [DEV_RELAY],
          phoneKeyRef: `goat.pen.key.${nodeId}`,
          pairedAt: 1_800_000_000_000,
          accountId: "acct_owner_1",
          meshId: "mesh_01",
        })),
      registerAdmittedMachine: async (input) => {
        registered.push(input.nodeId);
      },
      fetchRoomKeyFromHost: async () => ({
        accountId: "acct_owner_1",
        meshId: "mesh_01",
        epoch: 1,
        roomKey: "R".repeat(43),
        relayUrls: [DEV_RELAY],
        channel: "dev",
        nodeId: NODE_A,
        members: [{ nodeId: NODE_A, noisePub: NODE_PUB_A, name: "Mac Studio" }],
      }),
    });

    // Phase 1: Hydrate shows bootstrap roster even with zero room keys.
    await ctrl.hydrate();
    expect(ctrl.getSnapshot().phase).toBe("signed_in");
    expect(ctrl.getSnapshot().machines).toHaveLength(1);
    expect(ctrl.getSnapshot().machines[0]!.source).toBe("roster");

    // 1-tap Connect initiates dedicated account-phone admission.
    await ctrl.connectMachine(NODE_A);
    expect(ctrl.getSnapshot().pendingAdmission?.stage).toBe("dialing");

    // Queued event displays 6-digit SAS code for 1-click Desktop confirmation.
    emitQueued({
      admissionId: "adm_1",
      queuedJson: JSON.stringify({
        requestId: "pa_0123456789abcdef0123456789abcdef",
        sasCode: "482910",
        fingerprint: "8D65 E213",
        expiresAt: 1_800_000_120_000,
      }),
    });
    expect(ctrl.getSnapshot().pendingAdmission?.stage).toBe("waiting_approval");
    expect(ctrl.getSnapshot().pendingAdmission?.sasCode).toBe("482910");

    // Desktop approves -> registers machine -> fetches room key -> subscribes E2EE room!
    emitAdmitted({
      admissionId: "adm_1",
      admittedJson: JSON.stringify({
        deviceId: "dev_phone_1",
        environmentId: "env_mac_studio",
        label: "Mac Studio",
      }),
    });
    await vi.waitFor(() => {
      expect(native.subscribeChannelAccountRoom).toHaveBeenCalledTimes(1);
    });
    expect(registered).toEqual([NODE_A]);

    // Phase 2: Valid E2EE presence snapshot flips machine online.
    const snapshot = {
      accountId: "acct_owner_1",
      nodes: [
        {
          nodeId: NODE_A,
          online: true,
          lastSeenMs: 1_800_000_001_000,
          metaJson: JSON.stringify({
            channel: "dev",
            meshId: "mesh_01",
            noisePub: NODE_PUB_A,
            relays: [DEV_RELAY],
          }),
        },
      ],
    };
    emitPresence({
      roomId: "sub_room_1",
      snapshotJson: JSON.stringify(snapshot),
      snapshot,
    });
    expect(ctrl.getSnapshot().machines[0]!.online).toBe(true);
    expect(ctrl.getSnapshot().machines[0]!.alreadyPaired).toBe(true);

    // Sign out tears down room subscription and clears credentials cleanly.
    await ctrl.signOut();
    expect(native.stopAccountRoom).toHaveBeenCalledWith("sub_room_1");
    expect(ctrl.getSnapshot().phase).toBe("signed_out");
    expect(ctrl.getSnapshot().machines).toEqual([]);
  });

  it("fails closed when native penChannel returns null or throws (C-Gate P1 #6)", async () => {
    const { store } = makeMemoryStore();
    const { native } = makeNativeHarness(null);
    const ctrl = createMobileAccountDiscoveryController({
      appVariant: "development",
      expectedChannel: "dev",
      deviceName: "iPhone",
      platform: "ios",
      secureStore: store,
      native,
    });
    await ctrl.hydrate();
    expect(ctrl.getSnapshot().phase).toBe("channel_mismatch");
  });

  it("buffers early admission events firing before requestPhoneAccountAdmission resolves and rolls back on sign-out race (C-Gate P1 #5, #8)", async () => {
    const { store, seed } = makeMemoryStore(makeSignedInSession());
    await seed();
    const { native, emitQueued, emitAdmitted } = makeNativeHarness("dev");
    const rolledBack: string[] = [];
    const cleanedAccounts: string[] = [];
    const registerGate = { resolve: () => {} };

    native.requestPhoneAccountAdmission = vi.fn(async () => {
      // Simulate native firing onQueued BEFORE the promise returns admissionId!
      emitQueued({
        admissionId: "adm_early",
        queuedJson: JSON.stringify({ requestId: "pa_0123456789abcdef0123456789abcdef", sasCode: "112233" }),
      });
      return "adm_early";
    });

    const ctrl = createMobileAccountDiscoveryController({
      appVariant: "development",
      expectedChannel: "dev",
      deviceName: "iPhone",
      platform: "ios",
      secureStore: store,
      native,
      now: () => 1_800_000_000_000,
      registerAdmittedMachine: async () => {
        await new Promise<void>((resolve) => {
          registerGate.resolve = resolve;
        });
      },
      rollbackAdmittedMachine: async (nodeId) => {
        rolledBack.push(nodeId);
      },
      cleanupSignedOutAccountKeys: async (acctId) => {
        cleanedAccounts.push(acctId);
        return true;
      },
    });

    await ctrl.hydrate();
    await ctrl.connectMachine(NODE_A);
    // Early buffered queued event MUST have transitioned UI to waiting_approval with SAS!
    expect(ctrl.getSnapshot().pendingAdmission?.stage).toBe("waiting_approval");
    expect(ctrl.getSnapshot().pendingAdmission?.sasCode).toBe("112233");

    // Start admission commit, then sign out mid-commit!
    emitAdmitted({
      admissionId: "adm_early",
      admittedJson: JSON.stringify({ deviceId: "dev_1", environmentId: "env_1", label: "Mac Studio" }),
    });
    const signOutPromise = ctrl.signOut();
    registerGate.resolve();
    await signOutPromise;

    expect(rolledBack).toEqual([NODE_A]);
    expect(cleanedAccounts).toEqual(["acct_owner_1"]);
    expect(ctrl.getSnapshot().phase).toBe("signed_out");
  });

  it("fetches room key from an already-paired machine on hydrate to enable Phase 2 live discovery (C-Gate P1 #9)", async () => {
    const { store, seed } = makeMemoryStore(makeSignedInSession());
    await seed();
    const { native } = makeNativeHarness("dev");
    const opened: string[] = [];

    const ctrl = createMobileAccountDiscoveryController({
      appVariant: "development",
      expectedChannel: "dev",
      deviceName: "iPhone",
      platform: "ios",
      secureStore: store,
      native,
      now: () => 1_800_000_000_000,
      listPairedMachines: async () => [
        {
          nodeId: NODE_A,
          noisePub: NODE_PUB_A,
          relays: [DEV_RELAY],
          phoneKeyRef: `goat.pen.key.${NODE_A}`,
          pairedAt: 1_700_000_000_000,
          environmentId: "env_mac_studio",
          accountId: "acct_owner_1",
          meshId: "mesh_01",
        },
      ],
      fetchRoomKeyFromPairedMachine: async () => ({
        accountId: "acct_owner_1",
        meshId: "mesh_01",
        epoch: 3,
        roomKey: "R".repeat(43),
        relayUrls: [DEV_RELAY],
        channel: "dev",
        nodeId: NODE_A,
        members: [{ nodeId: NODE_A, noisePub: NODE_PUB_A, name: "Mac Studio" }],
      }),
      openPairedMachine: async (m) => {
        opened.push(m.nodeId);
      },
    });

    await ctrl.hydrate();
    expect(native.subscribeChannelAccountRoom).toHaveBeenCalledTimes(1);
    await ctrl.openPairedMachine(NODE_A);
    expect(opened).toEqual([NODE_A]);
  });
});
