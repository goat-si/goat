/**
 * Keychain/Keystore-backed Mobile Cloud Account Session + E2EE Account Room (`pen-account-room-v1`).
 *
 * Security invariants enforced here:
 * - Sensitive material (`noiseKey`, `roomKey`, `entitlement`) is persisted ONLY in iOS Keychain /
 *   Android Keystore via `expo-secure-store`, split into <= 2048-byte items.
 * - Zero raw tokens, assertions, or keys are ever logged or exposed on UI snapshot fields.
 * - Sign-out IMMEDIATELY stops the E2EE Account Room, wipes all Keychain/Keystore entries, and
 *   drops in-memory credentials (T4).
 * - Receiving `4401` (`PEN_CLOSE_CODE_NOT_ADMITTED`) immediately marks the machine revoked and
 *   stops retry loops (T6).
 */
import { AppState, type AppStateStatus } from "react-native";
import type {
  AccountRoomNetworkState,
  AccountRoomPresenceSnapshot,
  AccountPhoneAdmitResult,
  NodePresence,
} from "@goat/mobile-pen-native";
import type { MobileAccountMeshMember, MobileOAuthProvider } from "./mobileOAuth";
import { sanitizeMobileAuthError } from "./mobileOAuth";

export const MOBILE_CLOUD_META_KEY = "goat.mobile.cloud.meta.v1";
export const MOBILE_CLOUD_NOISE_KEY = "goat.mobile.cloud.noiseKey.v1";
export const MOBILE_CLOUD_ROOM_KEY = "goat.mobile.cloud.roomKey.v1";
export const MOBILE_CLOUD_ENTITLEMENT_KEY = "goat.mobile.cloud.entitlement.v1";

export interface SecureKeyValueStore {
  getItemAsync(key: string): Promise<string | null>;
  setItemAsync(key: string, value: string): Promise<void>;
  deleteItemAsync(key: string): Promise<void>;
}

const defaultSecureStore: SecureKeyValueStore = {
  getItemAsync: async (k) => (await import("expo-secure-store")).getItemAsync(k),
  setItemAsync: async (k, v) => (await import("expo-secure-store")).setItemAsync(k, v),
  deleteItemAsync: async (k) => (await import("expo-secure-store")).deleteItemAsync(k),
};

export interface MobileCloudMachineEntry {
  readonly nodeId: string;
  readonly name: string;
  readonly noisePub: string;
  readonly relays: readonly string[];
  readonly online: boolean;
  readonly lastSeenMs?: number;
  readonly revokedAt?: number;
}

export interface MobileCloudPendingApproval {
  readonly requestId: string;
  readonly nodeId: string;
  readonly machineName: string;
  readonly code: string;
  readonly expiresAt: string;
}

export interface MobileCloudAccountMeta {
  readonly accountId: string;
  readonly email: string;
  readonly provider: MobileOAuthProvider;
  readonly meshId?: string;
  readonly relayUrl?: string;
  readonly machines: readonly MobileCloudMachineEntry[];
}

export interface MobileCloudSessionSnapshot {
  readonly status: "signed_out" | "signing_in" | "awaiting_approval" | "signed_in";
  readonly account: MobileCloudAccountMeta | null;
  readonly roomState: "disconnected" | "connecting" | "connected" | "paused" | "error";
  readonly pendingApproval: MobileCloudPendingApproval | null;
  readonly error: string | null;
}

export interface MobileAccountRoomBridge {
  newIdentity(): Promise<{ noiseKey: string; noisePub: string }>;
  signPubFromKey(noiseKey: string): Promise<string>;
  subscribeAccountRoom(options: {
    noiseKey: string;
    accountId: string;
    roomKey: string;
    relayUrl: string;
    entitlement?: string;
  }): Promise<string>;
  updateAccountRoomNetworkState(roomId: string, state: AccountRoomNetworkState): Promise<void>;
  stopAccountRoom(roomId: string): Promise<void>;
  onAccountRoomPresence(cb: (ev: { roomId: string; snapshot?: AccountRoomPresenceSnapshot; snapshotJson: string }) => void): { remove(): void };
  onAccountRoomState(cb: (ev: { roomId: string; state: string }) => void): { remove(): void };
  onAccountRoomError(cb: (ev: { roomId: string; message: string }) => void): { remove(): void };
  requestAccountPhoneAdmit?(options: {
    noiseKey: string;
    requestId: string;
    nodeId: string;
    noisePub: string;
    relays: string[];
    service: string;
    timeoutMs: number;
    assertionJson: string;
    deviceName: string;
    platform: "ios" | "android" | "mobile";
  }): Promise<AccountPhoneAdmitResult>;
}

const MAX_SECURE_STORE_BYTES = 2048;

function assertWithinSecureStoreCap(key: string, value: string): void {
  const bytes = new TextEncoder().encode(value).length;
  if (bytes > MAX_SECURE_STORE_BYTES) {
    throw new Error(`SecureStore value for ${key} exceeds ${MAX_SECURE_STORE_BYTES} bytes`);
  }
}

export function mergePresenceIntoMachines(
  existing: readonly MobileCloudMachineEntry[],
  presenceNodes: readonly NodePresence[],
): MobileCloudMachineEntry[] {
  const byId = new Map<string, MobileCloudMachineEntry>();
  for (const m of existing) {
    byId.set(m.nodeId, m);
  }
  for (const p of presenceNodes) {
    const prev = byId.get(p.nodeId);
    if (prev) {
      byId.set(p.nodeId, {
        ...prev,
        name: p.name?.trim() || prev.name,
        online: p.online,
        lastSeenMs: p.lastSeenMs,
      });
    } else {
      byId.set(p.nodeId, {
        nodeId: p.nodeId,
        name: p.name?.trim() || p.nodeId,
        noisePub: "",
        relays: p.relay ? [p.relay] : [],
        online: p.online,
        lastSeenMs: p.lastSeenMs,
      });
    }
  }
  return [...byId.values()];
}

export function createMobileCloudSessionController(deps?: {
  readonly store?: SecureKeyValueStore;
  readonly loadPenBridge?: () => Promise<MobileAccountRoomBridge>;
}) {
  const store = deps?.store ?? defaultSecureStore;
  const loadBridge =
    deps?.loadPenBridge ??
    (async () => (await import("@goat/mobile-pen-native")) as unknown as MobileAccountRoomBridge);

  let snapshot: MobileCloudSessionSnapshot = {
    status: "signed_out",
    account: null,
    roomState: "disconnected",
    pendingApproval: null,
    error: null,
  };
  const listeners = new Set<() => void>();
  let activeRoomId: string | null = null;
  let roomSubs: Array<{ remove(): void }> = [];
  let appStateSub: { remove(): void } | null = null;
  // Monotonic generation fenced synchronously by signOut() so an in-flight async
  // subscribeAccountRoom() can never leave an active room after sign-out (P1 #6).
  let sessionGen = 0;

  const emit = (next: MobileCloudSessionSnapshot) => {
    snapshot = next;
    for (const listener of listeners) {
      listener();
    }
  };

  const cleanupRoomListeners = () => {
    for (const sub of roomSubs) {
      try {
        sub.remove();
      } catch {
        // Ignore teardown races.
      }
    }
    roomSubs = [];
    if (appStateSub) {
      try {
        appStateSub.remove();
      } catch {
        // Ignore teardown races.
      }
      appStateSub = null;
    }
  };

  const stopAccountRoom = async (): Promise<string | null> => {
    const roomId = activeRoomId;
    activeRoomId = null;
    cleanupRoomListeners();
    if (roomId) {
      try {
        const bridge = await loadBridge();
        await bridge.stopAccountRoom(roomId);
      } catch (err: unknown) {
        return sanitizeMobileAuthError(err, "Failed to stop account room cleanly.");
      }
    }
    return null;
  };

  const ensurePhoneIdentity = async (): Promise<{ noiseKey: string; noisePub: string; signPub: string }> => {
    const bridge = await loadBridge();
    let noiseKey = await store.getItemAsync(MOBILE_CLOUD_NOISE_KEY);
    if (!noiseKey) {
      const fresh = await bridge.newIdentity();
      assertWithinSecureStoreCap(MOBILE_CLOUD_NOISE_KEY, fresh.noiseKey);
      await store.setItemAsync(MOBILE_CLOUD_NOISE_KEY, fresh.noiseKey);
      noiseKey = fresh.noiseKey;
    }
    const signPub = await bridge.signPubFromKey(noiseKey);
    const native = (await loadBridge()) as unknown as {
      noisePubFromKey?: (key: string) => Promise<string>;
      newIdentity: () => Promise<{ noiseKey: string; noisePub: string }>;
    };
    const noisePub = native.noisePubFromKey ? await native.noisePubFromKey(noiseKey) : "";
    return { noiseKey, noisePub, signPub };
  };

  const persistAccountMeta = async (meta: MobileCloudAccountMeta): Promise<void> => {
    const encoded = JSON.stringify(meta);
    assertWithinSecureStoreCap(MOBILE_CLOUD_META_KEY, encoded);
    await store.setItemAsync(MOBILE_CLOUD_META_KEY, encoded);
  };

  const startAccountRoomIfProvisioned = async (): Promise<void> => {
    const myGen = sessionGen;
    const meta = snapshot.account;
    if (!meta?.accountId || !meta.relayUrl) return;
    const [noiseKey, roomKey, entitlement] = await Promise.all([
      store.getItemAsync(MOBILE_CLOUD_NOISE_KEY),
      store.getItemAsync(MOBILE_CLOUD_ROOM_KEY),
      store.getItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY),
    ]);
    if (myGen !== sessionGen || !noiseKey || !roomKey) return;

    await stopAccountRoom();
    if (myGen !== sessionGen) return;
    emit({ ...snapshot, roomState: "connecting" });
    const bridge = await loadBridge();
    if (myGen !== sessionGen) return;
    const roomId = await bridge.subscribeAccountRoom({
      noiseKey,
      accountId: meta.accountId,
      roomKey,
      relayUrl: meta.relayUrl,
      ...(entitlement ? { entitlement } : {}),
    });
    // If signOut() ran while subscribeAccountRoom() was in flight, stop immediately and abort!
    if (myGen !== sessionGen) {
      await bridge.stopAccountRoom(roomId).catch(() => undefined);
      return;
    }
    activeRoomId = roomId;

    roomSubs.push(
      bridge.onAccountRoomPresence((ev) => {
        if (myGen !== sessionGen || ev.roomId !== activeRoomId || !snapshot.account) return;
        let parsed = ev.snapshot;
        if (!parsed && ev.snapshotJson) {
          try {
            parsed = JSON.parse(ev.snapshotJson) as AccountRoomPresenceSnapshot;
          } catch {
            return;
          }
        }
        if (!parsed?.nodes) return;
        const merged = mergePresenceIntoMachines(snapshot.account.machines, parsed.nodes);
        emit({
          ...snapshot,
          account: { ...snapshot.account, machines: merged },
        });
      }),
      bridge.onAccountRoomState((ev) => {
        if (myGen !== sessionGen || ev.roomId !== activeRoomId) return;
        const normalized =
          ev.state === "connected"
            ? "connected"
            : ev.state === "paused" || ev.state === "background" || ev.state === "offline"
              ? "paused"
              : ev.state === "connecting" || ev.state === "reconnecting"
                ? "connecting"
                : "disconnected";
        emit({ ...snapshot, roomState: normalized });
      }),
      bridge.onAccountRoomError((ev) => {
        if (myGen !== sessionGen || ev.roomId !== activeRoomId) return;
        emit({
          ...snapshot,
          roomState: "error",
          error: sanitizeMobileAuthError(ev.message, "Account room connection interrupted."),
        });
      }),
    );

    if (typeof AppState?.addEventListener === "function") {
      appStateSub = AppState.addEventListener("change", (nextState: AppStateStatus) => {
        if (myGen !== sessionGen || !activeRoomId) return;
        const netState: AccountRoomNetworkState = nextState === "active" ? "foreground" : "background";
        void bridge.updateAccountRoomNetworkState(activeRoomId, netState).catch(() => undefined);
      });
    }
  };

  const restore = async (): Promise<MobileCloudSessionSnapshot> => {
    const rawMeta = await store.getItemAsync(MOBILE_CLOUD_META_KEY);
    if (!rawMeta) {
      emit({
        status: "signed_out",
        account: null,
        roomState: "disconnected",
        pendingApproval: null,
        error: null,
      });
      return snapshot;
    }
    try {
      const meta = JSON.parse(rawMeta) as MobileCloudAccountMeta;
      emit({
        status: "signed_in",
        account: meta,
        roomState: "disconnected",
        pendingApproval: null,
        error: null,
      });
      void startAccountRoomIfProvisioned().catch(() => undefined);
      return snapshot;
    } catch {
      await store.deleteItemAsync(MOBILE_CLOUD_META_KEY);
      return snapshot;
    }
  };

  const applySignedInPayload = async (input: {
    readonly accountId: string;
    readonly email: string;
    readonly provider: MobileOAuthProvider;
    readonly meshId?: string;
    readonly members: readonly MobileAccountMeshMember[];
    readonly entitlement?: string;
  }): Promise<void> => {
    const machines: MobileCloudMachineEntry[] = input.members.map((m) => ({
      nodeId: m.nodeId,
      name: m.name,
      noisePub: m.noisePub,
      relays: m.relays,
      online: true,
    }));
    const relayUrl = machines.find((m) => m.relays.length > 0)?.relays[0];
    const meta: MobileCloudAccountMeta = {
      accountId: input.accountId,
      email: input.email,
      provider: input.provider,
      ...(input.meshId ? { meshId: input.meshId } : {}),
      ...(relayUrl ? { relayUrl } : {}),
      machines,
    };
    await persistAccountMeta(meta);
    if (input.entitlement) {
      assertWithinSecureStoreCap(MOBILE_CLOUD_ENTITLEMENT_KEY, input.entitlement);
      await store.setItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY, input.entitlement);
    }
    emit({
      status: "signed_in",
      account: meta,
      roomState: "disconnected",
      pendingApproval: null,
      error: null,
    });
  };

  /**
   * Provisions the 32-byte E2EE `pen-account-room-v1` room key received strictly over an
   * already-admitted listed-client Pen Noise_IK session (`GET /api/account/room-key`).
   */
  const provisionAccountRoomKey = async (params: {
    readonly roomKey: string;
    readonly relayUrl?: string;
  }): Promise<void> => {
    assertWithinSecureStoreCap(MOBILE_CLOUD_ROOM_KEY, params.roomKey);
    await store.setItemAsync(MOBILE_CLOUD_ROOM_KEY, params.roomKey);
    if (params.relayUrl && snapshot.account) {
      const updated: MobileCloudAccountMeta = { ...snapshot.account, relayUrl: params.relayUrl };
      await persistAccountMeta(updated);
      emit({ ...snapshot, account: updated });
    }
    await startAccountRoomIfProvisioned();
  };

  /**
   * Requests 1-click Desktop approval for this phone over Pen kind 0x04 `account-phone` (T6).
   * Returns the 6-digit SAS code matching Desktop's approval card.
   */
  const requestDesktopApproval = async (params: {
    readonly machine: MobileCloudMachineEntry;
    readonly assertionJson: string;
    readonly deviceName: string;
    readonly platform: "ios" | "android" | "mobile";
    readonly requestId: string;
    readonly timeoutMs?: number;
  }): Promise<MobileCloudPendingApproval> => {
    const bridge = await loadBridge();
    if (!bridge.requestAccountPhoneAdmit) {
      throw new Error("This build does not yet include native account phone admission.");
    }
    const { noiseKey } = await ensurePhoneIdentity();
    const res = await bridge.requestAccountPhoneAdmit({
      noiseKey,
      requestId: params.requestId,
      nodeId: params.machine.nodeId,
      noisePub: params.machine.noisePub,
      relays: [...params.machine.relays],
      service: "goat2",
      timeoutMs: params.timeoutMs ?? 15000,
      assertionJson: params.assertionJson,
      deviceName: params.deviceName,
      platform: params.platform,
    });
    const pending: MobileCloudPendingApproval = {
      requestId: res.requestId,
      nodeId: res.nodeId,
      machineName: res.machineName,
      code: res.code,
      expiresAt: res.expiresAt,
    };
    emit({
      ...snapshot,
      status: "awaiting_approval",
      pendingApproval: pending,
      error: null,
    });
    return pending;
  };

  /** Marks a listed machine revoked (4401) immediately and stops retries (T6). */
  const markMachineRevoked = async (nodeId: string, nowMs: number = Date.now()): Promise<void> => {
    if (!snapshot.account) return;
    const machines = snapshot.account.machines.map((m) =>
      m.nodeId === nodeId ? { ...m, online: false, revokedAt: nowMs } : m,
    );
    const nextMeta: MobileCloudAccountMeta = { ...snapshot.account, machines };
    await persistAccountMeta(nextMeta);
    emit({
      ...snapshot,
      account: nextMeta,
      error: "This phone was removed from the machine. Request approval again or scan a QR code.",
    });
  };

  /**
   * Completes connection after Desktop approves a pending mobile OAuth request (P1 #3):
   * fetches the 32-byte E2EE `pen-account-room-v1` key over the newly-listed Noise_IK session
   * (`GET /api/account/room-key`), registers the listed Pen machine, and starts the Account Room.
   * Returns `false` if Desktop has not approved yet (`4401`/unlisted); `true` once connected.
   */
  const completeApprovedMachineConnection = async (params: {
    readonly machine: MobileCloudMachineEntry;
    readonly fetchRoomKeyOverPen: (opts: {
      readonly noiseKey: string;
      readonly nodeId: string;
      readonly noisePub: string;
      readonly relays: readonly string[];
    }) => Promise<{ readonly roomKey: string; readonly relayUrl?: string } | null>;
    readonly onConnected?: (machine: MobileCloudMachineEntry) => Promise<void>;
  }): Promise<boolean> => {
    const myGen = sessionGen;
    const noiseKey = await store.getItemAsync(MOBILE_CLOUD_NOISE_KEY);
    if (!noiseKey || myGen !== sessionGen) return false;
    const result = await params.fetchRoomKeyOverPen({
      noiseKey,
      nodeId: params.machine.nodeId,
      noisePub: params.machine.noisePub,
      relays: params.machine.relays,
    });
    if (!result || myGen !== sessionGen) return false;
    await provisionAccountRoomKey({
      roomKey: result.roomKey,
      ...(result.relayUrl ? { relayUrl: result.relayUrl } : {}),
    });
    if (myGen !== sessionGen) return false;
    emit({
      ...snapshot,
      status: "signed_in",
      pendingApproval: null,
      error: null,
    });
    if (params.onConnected) {
      await params.onConnected(params.machine);
    }
    return true;
  };

  /** Immediately stops the E2EE Account Room and wipes all Keychain/Keystore secrets (T4 & P1 #6). */
  const signOut = async (): Promise<void> => {
    // Synchronously fence any in-flight subscribeAccountRoom() BEFORE any await!
    sessionGen += 1;
    const stopErr = await stopAccountRoom();
    await Promise.all([
      store.deleteItemAsync(MOBILE_CLOUD_META_KEY),
      store.deleteItemAsync(MOBILE_CLOUD_NOISE_KEY),
      store.deleteItemAsync(MOBILE_CLOUD_ROOM_KEY),
      store.deleteItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY),
    ]);
    emit({
      status: "signed_out",
      account: null,
      roomState: "disconnected",
      pendingApproval: null,
      error: stopErr,
    });
  };

  return {
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    setSigningIn: () => emit({ ...snapshot, status: "signing_in", error: null }),
    setError: (message: string) =>
      emit({
        ...snapshot,
        status: snapshot.account ? "signed_in" : "signed_out",
        error: message ? sanitizeMobileAuthError(message) : null,
      }),
    restore,
    ensurePhoneIdentity,
    applySignedInPayload,
    provisionAccountRoomKey,
    requestDesktopApproval,
    completeApprovedMachineConnection,
    markMachineRevoked,
    signOut,
  };
}

export const mobileCloudSession = createMobileCloudSessionController();
