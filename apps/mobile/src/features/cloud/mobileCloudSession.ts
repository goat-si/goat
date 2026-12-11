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
  // Same shape as @goat/mobile-pen-native: listeners are registered per room and only see that room's events.
  onAccountRoomPresence(
    roomId: string,
    cb: (ev: { roomId: string; snapshot?: AccountRoomPresenceSnapshot; snapshotJson: string }) => void,
  ): { remove(): void };
  onAccountRoomState(roomId: string, cb: (ev: { roomId: string; state: string }) => void): { remove(): void };
  onAccountRoomError(roomId: string, cb: (ev: { roomId: string; message: string }) => void): { remove(): void };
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
/** Account metadata (the machine list) grows with the account; it is stored as <= 2048-byte parts behind a header. */
const META_PART_BYTES = 1800;
const MAX_META_PARTS = 32;
const metaPartKey = (index: number) => `${MOBILE_CLOUD_META_KEY}.part${index}`;

function utf8Bytes(value: string): number {
  return new TextEncoder().encode(value).length;
}

/** Splits on code point boundaries so every part stays valid UTF-8 within `maxBytes`. */
function splitUtf8(value: string, maxBytes: number): string[] {
  const parts: string[] = [];
  let current = "";
  let currentBytes = 0;
  for (const ch of value) {
    const chBytes = utf8Bytes(ch);
    if (currentBytes + chBytes > maxBytes) {
      parts.push(current);
      current = "";
      currentBytes = 0;
    }
    current += ch;
    currentBytes += chBytes;
  }
  if (current) parts.push(current);
  return parts;
}

function metaPartCount(raw: string | null): number {
  if (!raw) return 0;
  try {
    const header = JSON.parse(raw) as { v?: unknown; parts?: unknown };
    return header.v === 2 && typeof header.parts === "number" && Number.isInteger(header.parts)
      ? Math.min(Math.max(header.parts, 0), MAX_META_PARTS)
      : 0;
  } catch {
    return 0;
  }
}

function assertWithinSecureStoreCap(key: string, value: string): void {
  const bytes = utf8Bytes(value);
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
  /** Forgets the Pen machines stored with the account's phone key; the app singleton wires PenMachines. */
  readonly pruneAccountMachines?: (phoneKeyRef: string) => Promise<unknown>;
}) {
  const store = deps?.store ?? defaultSecureStore;
  const pruneAccountMachines = deps?.pruneAccountMachines;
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
  // Any stale or failed-stop room IDs remain tracked here so a stale stop failure NEVER
  // overwrites a newer live `activeRoomId` and every unstopped room is retried on next stop/signOut.
  const pendingStopRoomIds = new Set<string>();
  let pendingStopRetryTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingStopRetryCount = 0;
  let roomSubs: Array<{ remove(): void }> = [];
  let appStateSub: { remove(): void } | null = null;
  // Monotonic generations:
  // - `sessionGen` is bumped synchronously by signOut() so NO in-flight async SecureStore write,
  //   restore, approval, or subscribeAccountRoom can resurrect signed-in state after sign-out (P1 #4).
  // - `roomOpGen` serializes concurrent account-room subscriptions so an older start never leaks.
  let sessionGen = 0;
  let roomOpGen = 0;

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

  const clearPendingStopRetry = () => {
    if (pendingStopRetryTimer !== null) {
      clearTimeout(pendingStopRetryTimer);
      pendingStopRetryTimer = null;
    }
    pendingStopRetryCount = 0;
  };

  const stopPendingRoomsOnly = async (): Promise<string | null> => {
    if (pendingStopRoomIds.size === 0) {
      clearPendingStopRetry();
      return null;
    }
    const ids = [...pendingStopRoomIds];
    let firstError: string | null = null;
    let bridge: MobileAccountRoomBridge;
    try {
      bridge = await loadBridge();
    } catch (err: unknown) {
      schedulePendingRoomStopRetry();
      return sanitizeMobileAuthError(err, "Failed to stop stale account room.");
    }
    for (const roomId of ids) {
      // Never touch a live activeRoomId from stale-room retry cleanup!
      if (roomId === activeRoomId) {
        pendingStopRoomIds.delete(roomId);
        continue;
      }
      try {
        await bridge.stopAccountRoom(roomId);
        pendingStopRoomIds.delete(roomId);
      } catch (err: unknown) {
        if (!firstError) {
          firstError = sanitizeMobileAuthError(err, "Failed to stop stale account room.");
        }
      }
    }
    if (pendingStopRoomIds.size === 0) {
      clearPendingStopRetry();
    } else {
      schedulePendingRoomStopRetry();
    }
    return firstError;
  };

  const schedulePendingRoomStopRetry = () => {
    if (pendingStopRoomIds.size === 0 || pendingStopRetryTimer !== null || pendingStopRetryCount >= 5) {
      return;
    }
    const delayMs = Math.min(8000, 500 * 2 ** pendingStopRetryCount);
    pendingStopRetryCount += 1;
    pendingStopRetryTimer = setTimeout(() => {
      pendingStopRetryTimer = null;
      void stopPendingRoomsOnly();
    }, delayMs);
  };

  const stopAccountRoom = async (): Promise<string | null> => {
    const toStop = new Set<string>(pendingStopRoomIds);
    if (activeRoomId) {
      toStop.add(activeRoomId);
    }
    cleanupRoomListeners();
    if (toStop.size === 0) {
      clearPendingStopRetry();
      return null;
    }
    let firstError: string | null = null;
    let bridge: MobileAccountRoomBridge;
    try {
      bridge = await loadBridge();
    } catch (err: unknown) {
      for (const id of toStop) pendingStopRoomIds.add(id);
      schedulePendingRoomStopRetry();
      return sanitizeMobileAuthError(err, "Failed to stop account room cleanly.");
    }
    for (const roomId of toStop) {
      try {
        await bridge.stopAccountRoom(roomId);
        pendingStopRoomIds.delete(roomId);
        if (activeRoomId === roomId) {
          activeRoomId = null;
        }
      } catch (err: unknown) {
        pendingStopRoomIds.add(roomId);
        if (!firstError) {
          firstError = sanitizeMobileAuthError(err, "Failed to stop account room cleanly.");
        }
      }
    }
    if (pendingStopRoomIds.size === 0) {
      clearPendingStopRetry();
    } else {
      schedulePendingRoomStopRetry();
    }
    return firstError;
  };

  const ensurePhoneIdentity = async (): Promise<{ noiseKey: string; noisePub: string; signPub: string }> => {
    const myGen = sessionGen;
    const bridge = await loadBridge();
    if (myGen !== sessionGen) {
      throw new Error("Signed out while initializing phone identity.");
    }
    let noiseKey = await store.getItemAsync(MOBILE_CLOUD_NOISE_KEY);
    if (myGen !== sessionGen) {
      throw new Error("Signed out while initializing phone identity.");
    }
    if (!noiseKey) {
      const fresh = await bridge.newIdentity();
      if (myGen !== sessionGen) {
        throw new Error("Signed out while initializing phone identity.");
      }
      assertWithinSecureStoreCap(MOBILE_CLOUD_NOISE_KEY, fresh.noiseKey);
      await store.setItemAsync(MOBILE_CLOUD_NOISE_KEY, fresh.noiseKey);
      if (myGen !== sessionGen) {
        await store.deleteItemAsync(MOBILE_CLOUD_NOISE_KEY).catch(() => undefined);
        throw new Error("Signed out while initializing phone identity.");
      }
      noiseKey = fresh.noiseKey;
    }
    const signPub = await bridge.signPubFromKey(noiseKey);
    const native = (await loadBridge()) as unknown as {
      noisePubFromKey?: (key: string) => Promise<string>;
      newIdentity: () => Promise<{ noiseKey: string; noisePub: string }>;
    };
    const noisePub = native.noisePubFromKey ? await native.noisePubFromKey(noiseKey) : "";
    if (myGen !== sessionGen) {
      throw new Error("Signed out while initializing phone identity.");
    }
    return { noiseKey, noisePub, signPub };
  };

  const persistAccountMeta = async (meta: MobileCloudAccountMeta): Promise<void> => {
    const encoded = JSON.stringify(meta);
    const previousParts = metaPartCount(await store.getItemAsync(MOBILE_CLOUD_META_KEY));
    let parts: string[] = [];
    if (utf8Bytes(encoded) <= MAX_SECURE_STORE_BYTES) {
      await store.setItemAsync(MOBILE_CLOUD_META_KEY, encoded);
    } else {
      parts = splitUtf8(encoded, META_PART_BYTES);
      if (parts.length > MAX_META_PARTS) {
        throw new Error("Account machine list is too large to store on this phone.");
      }
      // Parts first, header last: a reader never follows a header to parts that are not written yet.
      for (const [index, part] of parts.entries()) {
        assertWithinSecureStoreCap(metaPartKey(index), part);
        await store.setItemAsync(metaPartKey(index), part);
      }
      await store.setItemAsync(MOBILE_CLOUD_META_KEY, JSON.stringify({ v: 2, parts: parts.length }));
    }
    for (let index = parts.length; index < previousParts; index++) {
      await store.deleteItemAsync(metaPartKey(index)).catch(() => undefined);
    }
  };

  /** The stored metadata JSON, joined from its parts when the header points at them. */
  const readAccountMetaJson = async (raw: string): Promise<string> => {
    const count = metaPartCount(raw);
    if (count === 0) return raw;
    let joined = "";
    for (let index = 0; index < count; index++) {
      const part = await store.getItemAsync(metaPartKey(index));
      if (part === null) throw new Error("Account metadata is incomplete.");
      joined += part;
    }
    return joined;
  };

  const deleteAccountMeta = async (): Promise<void> => {
    const raw = await store.getItemAsync(MOBILE_CLOUD_META_KEY).catch(() => null);
    // When the header cannot be read every possible part is removed.
    const count = raw === null ? MAX_META_PARTS : metaPartCount(raw);
    await store.deleteItemAsync(MOBILE_CLOUD_META_KEY);
    for (let index = 0; index < count; index++) {
      await store.deleteItemAsync(metaPartKey(index)).catch(() => undefined);
    }
  };

  const startAccountRoomIfProvisioned = async (): Promise<void> => {
    const myGen = sessionGen;
    const myRoomOp = ++roomOpGen;
    const meta = snapshot.account;
    if (!meta?.accountId || !meta.relayUrl) return;
    const [noiseKey, roomKey, entitlement] = await Promise.all([
      store.getItemAsync(MOBILE_CLOUD_NOISE_KEY),
      store.getItemAsync(MOBILE_CLOUD_ROOM_KEY),
      store.getItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY),
    ]);
    if (myGen !== sessionGen || myRoomOp !== roomOpGen || !noiseKey || !roomKey) return;

    const stopErr = await stopAccountRoom();
    if (myGen !== sessionGen || myRoomOp !== roomOpGen) return;
    if (stopErr) {
      emit({ ...snapshot, roomState: "error", error: stopErr });
      return;
    }
    emit({ ...snapshot, roomState: "connecting" });
    const bridge = await loadBridge();
    if (myGen !== sessionGen || myRoomOp !== roomOpGen) return;
    const roomId = await bridge.subscribeAccountRoom({
      noiseKey,
      accountId: meta.accountId,
      roomKey,
      relayUrl: meta.relayUrl,
      ...(entitlement ? { entitlement } : {}),
    });
    // If signOut() or a newer room start ran while subscribeAccountRoom() was in flight, stop immediately!
    if (myGen !== sessionGen || myRoomOp !== roomOpGen) {
      try {
        await bridge.stopAccountRoom(roomId);
      } catch (err: unknown) {
        // Track unstopped room in pendingStopRoomIds and schedule bounded retry without overwriting activeRoomId!
        pendingStopRoomIds.add(roomId);
        schedulePendingRoomStopRetry();
        emit({
          ...snapshot,
          error: sanitizeMobileAuthError(err, "Failed to close superseded account room."),
        });
      }
      return;
    }
    activeRoomId = roomId;

    roomSubs.push(
      bridge.onAccountRoomPresence(roomId, (ev) => {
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
      bridge.onAccountRoomState(roomId, (ev) => {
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
      bridge.onAccountRoomError(roomId, (ev) => {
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
    const myGen = sessionGen;
    const rawMeta = await store.getItemAsync(MOBILE_CLOUD_META_KEY);
    if (myGen !== sessionGen) return snapshot;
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
      const metaJson = await readAccountMetaJson(rawMeta);
      if (myGen !== sessionGen) return snapshot;
      const meta = JSON.parse(metaJson) as MobileCloudAccountMeta;
      if (myGen !== sessionGen) return snapshot;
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
      if (myGen === sessionGen) {
        await deleteAccountMeta();
      }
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
    const myGen = sessionGen;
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
    if (myGen !== sessionGen) return;
    await persistAccountMeta(meta);
    if (myGen !== sessionGen) {
      await deleteAccountMeta().catch(() => undefined);
      return;
    }
    if (input.entitlement) {
      assertWithinSecureStoreCap(MOBILE_CLOUD_ENTITLEMENT_KEY, input.entitlement);
      await store.setItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY, input.entitlement);
      if (myGen !== sessionGen) {
        await store.deleteItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY).catch(() => undefined);
        return;
      }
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
    const myGen = sessionGen;
    assertWithinSecureStoreCap(MOBILE_CLOUD_ROOM_KEY, params.roomKey);
    if (myGen !== sessionGen) return;
    await store.setItemAsync(MOBILE_CLOUD_ROOM_KEY, params.roomKey);
    if (myGen !== sessionGen) {
      await store.deleteItemAsync(MOBILE_CLOUD_ROOM_KEY).catch(() => undefined);
      return;
    }
    if (params.relayUrl && snapshot.account) {
      const updated: MobileCloudAccountMeta = { ...snapshot.account, relayUrl: params.relayUrl };
      await persistAccountMeta(updated);
      if (myGen !== sessionGen) {
        await deleteAccountMeta().catch(() => undefined);
        return;
      }
      emit({ ...snapshot, account: updated });
    }
    if (myGen !== sessionGen) return;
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
    const myGen = sessionGen;
    const bridge = await loadBridge();
    if (myGen !== sessionGen) throw new Error("Signed out while requesting approval.");
    if (!bridge.requestAccountPhoneAdmit) {
      throw new Error("This build does not yet include native account phone admission.");
    }
    const { noiseKey } = await ensurePhoneIdentity();
    if (myGen !== sessionGen) throw new Error("Signed out while requesting approval.");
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
    if (myGen !== sessionGen) throw new Error("Signed out while requesting approval.");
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
    const myGen = sessionGen;
    if (!snapshot.account) return;
    const machines = snapshot.account.machines.map((m) =>
      m.nodeId === nodeId ? { ...m, online: false, revokedAt: nowMs } : m,
    );
    const nextMeta: MobileCloudAccountMeta = { ...snapshot.account, machines };
    await persistAccountMeta(nextMeta);
    if (myGen !== sessionGen) {
      await store.deleteItemAsync(MOBILE_CLOUD_META_KEY).catch(() => undefined);
      return;
    }
    emit({
      ...snapshot,
      account: nextMeta,
      error: "This phone was removed from the machine. Request approval again or scan a QR code.",
    });
  };

  /**
   * Completes connection after Desktop approves a pending mobile OAuth request:
   * 1. Fetches the 32-byte E2EE `pen-account-room-v1` key purely in memory over the newly-listed
   *    Noise_IK session (`GET /api/account/room-key`).
   * 2. Registers the approved Pen machine into SecureStore + `EnvironmentRegistry` BEFORE marking
   *    the session connected (never silently swallowing registration failures).
   * 3. Provisions the E2EE room key into Keychain/Keystore and subscribes to the Account Room.
   * Returns `false` if Desktop has not approved yet (`4401`/unlisted); `true` once registered & connected.
   */
  const completeApprovedMachineConnection = async (params: {
    readonly machine: MobileCloudMachineEntry;
    readonly fetchRoomKeyOverPen: (opts: {
      readonly noiseKey: string;
      readonly nodeId: string;
      readonly noisePub: string;
      readonly relays: readonly string[];
    }) => Promise<{ readonly roomKey: string; readonly relayUrl?: string } | null>;
    readonly onConnected?: (
      machine: MobileCloudMachineEntry,
      isSessionCurrent: () => boolean,
    ) => Promise<void>;
  }): Promise<boolean> => {
    const myGen = sessionGen;
    const isSessionCurrent = () => myGen === sessionGen;
    const noiseKey = await store.getItemAsync(MOBILE_CLOUD_NOISE_KEY);
    if (!noiseKey || !isSessionCurrent()) return false;
    const result = await params.fetchRoomKeyOverPen({
      noiseKey,
      nodeId: params.machine.nodeId,
      noisePub: params.machine.noisePub,
      relays: params.machine.relays,
    });
    if (!result || !isSessionCurrent()) return false;
    // Register the approved machine into PenMachines + EnvironmentRegistry FIRST; pass session fence!
    if (params.onConnected) {
      await params.onConnected(params.machine, isSessionCurrent);
    }
    if (!isSessionCurrent()) return false;
    await provisionAccountRoomKey({
      roomKey: result.roomKey,
      ...(result.relayUrl ? { relayUrl: result.relayUrl } : {}),
    });
    if (!isSessionCurrent()) return false;
    emit({
      ...snapshot,
      status: "signed_in",
      pendingApproval: null,
      error: null,
    });
    return true;
  };

  /** Immediately stops the E2EE Account Room and wipes all Keychain/Keystore secrets (T4 & P1 #6). */
  const signOut = async (): Promise<void> => {
    // Synchronously fence any in-flight subscribeAccountRoom() BEFORE any await!
    sessionGen += 1;
    const stopErr = await stopAccountRoom();
    await Promise.all([
      deleteAccountMeta(),
      store.deleteItemAsync(MOBILE_CLOUD_NOISE_KEY),
      store.deleteItemAsync(MOBILE_CLOUD_ROOM_KEY),
      store.deleteItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY),
    ]);
    // The account key is gone, so machines stored with it could never connect again; forget them.
    let pruneErr: string | null = null;
    if (pruneAccountMachines) {
      try {
        await pruneAccountMachines(MOBILE_CLOUD_NOISE_KEY);
      } catch (err: unknown) {
        pruneErr = sanitizeMobileAuthError(err, "Could not remove this account's machines from the phone.");
      }
    }
    emit({
      status: "signed_out",
      account: null,
      roomState: "disconnected",
      pendingApproval: null,
      error: stopErr ?? pruneErr,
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
        // Preserve awaiting_approval so transient machine-registration errors do not tear down retries.
        status:
          snapshot.status === "awaiting_approval" && snapshot.pendingApproval
            ? "awaiting_approval"
            : snapshot.account
              ? "signed_in"
              : "signed_out",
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

export const mobileCloudSession = createMobileCloudSessionController({
  pruneAccountMachines: async (phoneKeyRef) => {
    const { getMobilePenMachines } = await import("../../connection/penPairingPlatform");
    const machines = await getMobilePenMachines();
    return machines.removeAccountApprovedMachines(phoneKeyRef);
  },
});
