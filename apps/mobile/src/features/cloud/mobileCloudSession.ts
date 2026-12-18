/**
 * Keychain/Keystore-backed Mobile Cloud Account Session + E2EE Account Room (`pen-account-room-v1`).
 *
 * Security invariants enforced here:
 * - Sensitive material (`noiseKey`, `roomKey`, `entitlement`) is persisted ONLY in iOS Keychain /
 *   Android Keystore via `nativeSecretStore` (expo-secure-store), split into <= 2048-byte items.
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
} from "../../connection/penNativeTypes";
import { penPairingServices } from "../../connection/penPairingServices";
import type { MobileAccountMeshMember, MobileAccountProvider } from "./mobileOAuth";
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

// Loaded on first use, like the GoatPen module, so importing the session loads no keychain module.
const secretStore = async () => (await import("../../persistence/namespaced-secure-store")).nativeSecretStore;
const defaultSecureStore: SecureKeyValueStore = {
  getItemAsync: async (k) => (await secretStore()).getItemAsync(k),
  setItemAsync: async (k, v) => (await secretStore()).setItemAsync(k, v),
  deleteItemAsync: async (k) => (await secretStore()).deleteItemAsync(k),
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
  readonly provider: MobileAccountProvider;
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
  // Same shape as the former GoatPen bridge: listeners are registered per room and only see that room's events.
  onAccountRoomPresence(
    roomId: string,
    cb: (ev: { roomId: string; snapshot?: AccountRoomPresenceSnapshot; snapshotJson: string }) => void,
  ): { remove(): void };
  onAccountRoomState(roomId: string, cb: (ev: { roomId: string; state: string }) => void): { remove(): void };
  onAccountRoomError(roomId: string, cb: (ev: { roomId: string; message: string }) => void): { remove(): void };
  /** The routed bridge released the room's backend (L2-A-wire): start it again. Sent once, while the app is active. */
  onAccountRoomEnded?(roomId: string, cb: (ev: { roomId: string }) => void): { remove(): void };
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
/**
 * Account metadata (the machine list) grows with the account. When it does not fit one item it is stored as
 * <= 2048-byte parts in one of two slots, and the header in MOBILE_CLOUD_META_KEY names the slot that is complete:
 * a write fills the other slot first and switches the header last, so an interrupted write leaves the previous
 * version readable. Parts are never written in place.
 */
const META_PART_BYTES = 1800;
const MAX_META_PARTS = 32;
const META_SLOTS = [0, 1] as const;
type MetaSlot = (typeof META_SLOTS)[number];
const metaPartKey = (slot: MetaSlot, index: number) => `${MOBILE_CLOUD_META_KEY}.s${slot}.part${index}`;

const utf8CpBytes = (cp: number) => (cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4);

function utf8Bytes(value: string): number {
  let bytes = 0;
  for (let i = 0; i < value.length; ) {
    const cp = value.codePointAt(i) ?? 0;
    bytes += utf8CpBytes(cp);
    i += cp > 0xffff ? 2 : 1;
  }
  return bytes;
}

/** Splits on code point boundaries so every part stays valid UTF-8 within `maxBytes`. */
function splitUtf8(value: string, maxBytes: number): string[] {
  const parts: string[] = [];
  let start = 0;
  let currentBytes = 0;
  for (let i = 0; i < value.length; ) {
    const cp = value.codePointAt(i) ?? 0;
    const step = cp > 0xffff ? 2 : 1;
    const chBytes = utf8CpBytes(cp);
    if (currentBytes + chBytes > maxBytes && i > start) {
      parts.push(value.slice(start, i));
      start = i;
      currentBytes = 0;
    }
    currentBytes += chBytes;
    i += step;
  }
  if (start < value.length) parts.push(value.slice(start));
  return parts;
}

/** The chunked-metadata header, or null for a single-item (legacy) value or anything else. */
function parseMetaHeader(raw: string | null): { readonly slot: MetaSlot; readonly parts: number } | null {
  if (!raw) return null;
  try {
    const header = JSON.parse(raw) as { v?: unknown; slot?: unknown; parts?: unknown };
    if (header.v !== 2 || (header.slot !== 0 && header.slot !== 1)) return null;
    if (typeof header.parts !== "number" || !Number.isInteger(header.parts)) return null;
    if (header.parts < 1 || header.parts > MAX_META_PARTS) return null;
    return { slot: header.slot, parts: header.parts };
  } catch {
    return null;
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

function sameVisiblePresenceMachines(prev: readonly MobileCloudMachineEntry[], next: readonly MobileCloudMachineEntry[]): boolean {
  if (prev.length !== next.length) return false;
  return prev.every((a, i) => {
    const b = next[i];
    const sameSeen = (a.lastSeenMs === undefined && b?.lastSeenMs === undefined) ||
      (a.lastSeenMs !== undefined && b?.lastSeenMs !== undefined && Math.abs(b.lastSeenMs - a.lastSeenMs) < 60_000);
    return b !== undefined && a.nodeId === b.nodeId && a.name === b.name && a.online === b.online &&
      a.noisePub === b.noisePub && a.relays.length === b.relays.length &&
      a.relays.every((r, j) => r === b.relays[j]) && sameSeen;
  });
}

export function createMobileCloudSessionController(deps?: {
  readonly store?: SecureKeyValueStore;
  readonly loadPenBridge?: () => Promise<MobileAccountRoomBridge>;
  /** Forgets the Pen machines stored with the account's phone key; the app singleton wires PenMachines. */
  readonly pruneAccountMachines?: (phoneKeyRef: string) => Promise<unknown>;
  /**
   * Retires the media work made with the account's phone key once that key is deleted (penHttpTunnel
   * retirePenOwnerMedia: commits the native retirement and starts its sweep without waiting for the sweep); the app
   * singleton wires it.
   */
  readonly retireOwnerMedia?: (phoneKeyRef: string) => Promise<unknown>;
}) {
  const store = deps?.store ?? defaultSecureStore;
  const pruneAccountMachines = deps?.pruneAccountMachines;
  const retireOwnerMedia = deps?.retireOwnerMedia;
  const loadBridge =
    deps?.loadPenBridge ??
    (async () => penPairingServices().accountBridge as unknown as MobileAccountRoomBridge);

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
        // The stopping room is no longer the live one; its retry skips only the live room.
        if (activeRoomId === roomId) activeRoomId = null;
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

  // The phone identity key's writes and sign-out's delete of it run one at a time, in the order they were asked for.
  let identityQueue: Promise<unknown> = Promise.resolve();
  const withIdentityLock = <T>(operation: () => Promise<T>): Promise<T> => {
    const run = identityQueue.then(operation, operation);
    identityQueue = run.catch(() => undefined);
    return run;
  };

  const ensurePhoneIdentity = async (): Promise<{ noiseKey: string; noisePub: string; signPub: string }> => {
    const myGen = sessionGen;
    const bridge = await loadBridge();
    if (myGen !== sessionGen) {
      throw new Error("Signed out while initializing phone identity.");
    }
    // Read-or-create runs in the identity queue with sign-out's delete of the key: a write that was under way when the
    // session ended is followed by that delete, and a later session's write by neither, so a late write can never
    // replace or remove a newer session's key.
    const noiseKey = await withIdentityLock(async () => {
      if (myGen !== sessionGen) {
        throw new Error("Signed out while initializing phone identity.");
      }
      const stored = await store.getItemAsync(MOBILE_CLOUD_NOISE_KEY);
      if (myGen !== sessionGen) {
        throw new Error("Signed out while initializing phone identity.");
      }
      if (stored) return stored;
      const fresh = await bridge.newIdentity();
      if (myGen !== sessionGen) {
        throw new Error("Signed out while initializing phone identity.");
      }
      assertWithinSecureStoreCap(MOBILE_CLOUD_NOISE_KEY, fresh.noiseKey);
      await store.setItemAsync(MOBILE_CLOUD_NOISE_KEY, fresh.noiseKey);
      if (myGen !== sessionGen) {
        // Sign-out's delete of the key is queued behind this step and removes what it wrote.
        throw new Error("Signed out while initializing phone identity.");
      }
      return fresh.noiseKey;
    });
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

  // Every metadata write, read of parts and delete runs one at a time, so writers, restore and sign-out never
  // interleave. `metaOwnerGen` is the session that wrote the stored metadata last: a rollback after sign-out deletes
  // only metadata its own session wrote, never a newer session's.
  let metaQueue: Promise<unknown> = Promise.resolve();
  let metaOwnerGen: number | null = null;
  const withMetaLock = <T>(operation: () => Promise<T>): Promise<T> => {
    const run = metaQueue.then(operation, operation);
    metaQueue = run.catch(() => undefined);
    return run;
  };

  /** Writes metadata for session `gen`; false when that session already ended (nothing is written). */
  const persistAccountMeta = (meta: MobileCloudAccountMeta, gen: number): Promise<boolean> =>
    withMetaLock(async () => {
      if (gen !== sessionGen) return false;
      const encoded = JSON.stringify(meta);
      const previous = parseMetaHeader(await store.getItemAsync(MOBILE_CLOUD_META_KEY));
      let slot: MetaSlot | null = null;
      if (utf8Bytes(encoded) <= MAX_SECURE_STORE_BYTES) {
        await store.setItemAsync(MOBILE_CLOUD_META_KEY, encoded);
      } else {
        const parts = splitUtf8(encoded, META_PART_BYTES);
        if (parts.length > MAX_META_PARTS) {
          throw new Error("Account machine list is too large to store on this phone.");
        }
        slot = previous?.slot === 0 ? 1 : 0;
        for (const [index, part] of parts.entries()) {
          assertWithinSecureStoreCap(metaPartKey(slot, index), part);
          await store.setItemAsync(metaPartKey(slot, index), part);
        }
        await store.setItemAsync(MOBILE_CLOUD_META_KEY, JSON.stringify({ v: 2, slot, parts: parts.length }));
      }
      metaOwnerGen = gen;
      // Retire the slot the old header named. A failure leaves unreferenced parts that sign-out wipes.
      if (previous && previous.slot !== slot) {
        for (let index = 0; index < previous.parts; index++) {
          await store.deleteItemAsync(metaPartKey(previous.slot, index)).catch(() => undefined);
        }
      }
      return true;
    });

  /** A Keychain/Keystore read failed: the stored metadata may be intact and must not be treated as damaged. */
  class MetaReadError extends Error {}
  const readMetaItem = async (key: string): Promise<string | null> => {
    try {
      return await store.getItemAsync(key);
    } catch {
      throw new MetaReadError("Could not read account data on this phone. Try again.");
    }
  };

  /** Joins the parts of a chunked value; re-reads the header under the lock so a concurrent write cannot swap slots. */
  const readChunkedAccountMeta = (): Promise<string | null> =>
    withMetaLock(async () => {
      const raw = await readMetaItem(MOBILE_CLOUD_META_KEY);
      const header = parseMetaHeader(raw);
      if (!header) return raw;
      const parts: string[] = [];
      for (let index = 0; index < header.parts; index++) {
        const part = await readMetaItem(metaPartKey(header.slot, index));
        if (part === null) throw new Error("Account metadata is incomplete.");
        parts.push(part);
      }
      return parts.join("");
    });

  /** Deletes the header and every part of both slots; attempts all of them and throws the first failure. */
  const wipeAccountMetaUnlocked = async (): Promise<void> => {
    const keys = [MOBILE_CLOUD_META_KEY];
    for (const slot of META_SLOTS) for (let index = 0; index < MAX_META_PARTS; index++) keys.push(metaPartKey(slot, index));
    const results = await Promise.allSettled(keys.map((key) => store.deleteItemAsync(key)));
    metaOwnerGen = null;
    const failed = results.find((result) => result.status === "rejected");
    if (failed) throw failed.reason;
  };

  /** Sign-out: wipes all metadata whoever wrote it. */
  const wipeAccountMeta = (): Promise<void> => withMetaLock(wipeAccountMetaUnlocked);

  /** Rollback for session `gen` after it ended mid-write: wipes only metadata that session wrote last. */
  const rollbackAccountMeta = (gen: number): Promise<void> =>
    withMetaLock(async () => {
      if (metaOwnerGen === gen) await wipeAccountMetaUnlocked();
    });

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
        if (sameVisiblePresenceMachines(snapshot.account.machines, merged)) return;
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
    // The fenced start rereads the keychain, stops this handle and subscribes under a fresh pairing ticket.
    const ended = bridge.onAccountRoomEnded?.(roomId, (ev) => {
      if (myGen === sessionGen && ev.roomId === activeRoomId) void startAccountRoomIfProvisioned().catch(() => undefined);
    });
    if (ended) roomSubs.push(ended);

    if (typeof AppState?.addEventListener === "function") {
      appStateSub = AppState.addEventListener("change", (nextState: AppStateStatus) => {
        if (myGen !== sessionGen || !activeRoomId) return;
        // Ignore transient "inactive" (Control Center / Face ID / app switcher) so the
        // native Account Room WebSocket is not torn down and re-replayed on brief peeks.
        if (nextState !== "active" && nextState !== "background") return;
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
      // A single-item value is complete as read; a header is followed under the lock.
      const metaJson = parseMetaHeader(rawMeta) ? await readChunkedAccountMeta() : rawMeta;
      if (myGen !== sessionGen) return snapshot;
      if (metaJson === null) throw new Error("Account metadata is missing.");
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
    } catch (err: unknown) {
      if (err instanceof MetaReadError) {
        // Storage was unavailable: keep everything and let the next restore try again.
        if (myGen === sessionGen) emit({ ...snapshot, error: err.message });
        return snapshot;
      }
      // Damaged metadata is removed only while this session is current and before anyone else wrote it.
      await withMetaLock(async () => {
        if (myGen === sessionGen && metaOwnerGen === null) await wipeAccountMetaUnlocked();
      }).catch(() => undefined);
      return snapshot;
    }
  };

  const applySignedInPayload = async (input: {
    readonly accountId: string;
    readonly email: string;
    readonly provider: MobileAccountProvider;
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
    if (!(await persistAccountMeta(meta, myGen))) return;
    if (myGen !== sessionGen) {
      await rollbackAccountMeta(myGen).catch(() => undefined);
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
      if (!(await persistAccountMeta(updated, myGen))) return;
      if (myGen !== sessionGen) {
        await rollbackAccountMeta(myGen).catch(() => undefined);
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
    if (!(await persistAccountMeta(nextMeta, myGen))) return;
    if (myGen !== sessionGen) {
      await rollbackAccountMeta(myGen).catch(() => undefined);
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
    // The key's delete, the retirement of the media work made with it and the prune of the machines stored with it run
    // as one step of the identity queue, joined before anything is awaited and independent of the room stop: an
    // identity a later session creates (its write queued after this), and the machines it stores under the same key
    // reference, come after all three, so this sign-out never deletes, retires or prunes them however long it takes.
    const keyStep = withIdentityLock(async () => {
      let deleted = true;
      try {
        await store.deleteItemAsync(MOBILE_CLOUD_NOISE_KEY);
      } catch {
        // The key may still be used: nothing made with it is retired.
        deleted = false;
      }
      let retireErr: string | null = null;
      if (deleted && retireOwnerMedia) {
        try {
          // Resolves once native committed the retirement (an atomic increment); the sweep runs on its own.
          await retireOwnerMedia(MOBILE_CLOUD_NOISE_KEY);
        } catch (err: unknown) {
          retireErr = sanitizeMobileAuthError(err, "The signed-out account's media could not be stopped on this phone.");
        }
      }
      // Machines stored with the account key could never connect again; forget them.
      let pruneErr: string | null = null;
      if (pruneAccountMachines) {
        try {
          await pruneAccountMachines(MOBILE_CLOUD_NOISE_KEY);
        } catch (err: unknown) {
          pruneErr = sanitizeMobileAuthError(err, "Could not remove this account's machines from the phone.");
        }
      }
      return { deleted, retireErr, pruneErr };
    });
    const stopErr = await stopAccountRoom();
    // Every item is attempted; a failure is reported instead of leaving the rest behind.
    const wiped = await Promise.allSettled([
      wipeAccountMeta(),
      keyStep.then(({ deleted }) => {
        if (!deleted) throw new Error("The account key could not be deleted.");
      }),
      store.deleteItemAsync(MOBILE_CLOUD_ROOM_KEY),
      store.deleteItemAsync(MOBILE_CLOUD_ENTITLEMENT_KEY),
      ...(store === defaultSecureStore ? [import("../../persistence/namespaced-secure-store").then((m) => m.invalidateSecureStoreReadCache()).catch(() => undefined)] : []),
    ]);
    const wipeErr = wiped.some((result) => result.status === "rejected")
      ? "Some account data could not be erased from this phone. Sign in and sign out again to retry."
      : null;
    const { retireErr, pruneErr } = await keyStep;
    emit({
      status: "signed_out",
      account: null,
      roomState: "disconnected",
      pendingApproval: null,
      // Every failure is shown: a room that did not stop must not hide account data left on the phone.
      error:
        [stopErr, wipeErr, retireErr, pruneErr].filter((message): message is string => message !== null).join(" ") ||
        null,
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

interface AccountPenMachines {
  removeAccountApprovedMachines(
    phoneKeyRef: string,
    forgetDirectAddrs?: (nodeIds: readonly string[], storedBeforeMs: number) => Promise<void>,
  ): Promise<{ readonly removed: readonly string[]; readonly restored: readonly string[]; readonly hintsForgotten?: boolean }>;
}

/**
 * Sign-out's prune: removes (or gives back their own key to) the machines stored with the account's key, and forgets
 * the direct addresses their nodes told this phone inside the same queued step (penMachines), so a pairing made after
 * it keeps what it learns. A forget that failed or ran past its bound still lets the records go and is reported.
 */
export async function pruneAccountPenMachines(
  phoneKeyRef: string,
  deps: {
    readonly machines?: () => Promise<AccountPenMachines>;
    readonly forgetDirectAddrs?: (nodeIds: readonly string[], storedBeforeMs: number) => Promise<void>;
  } = {},
): Promise<void> {
  const machines = await (deps.machines ?? (async () => (await import("../../connection/penPairingPlatform")).getMobilePenMachines()))();
  const forget = deps.forgetDirectAddrs ??
    (async (nodeIds: readonly string[], storedBeforeMs: number) =>
      (await import("../../connection/penDirectAddrs")).forgetPenDirectAddrsForNodes(nodeIds, storedBeforeMs));
  const outcome = await machines.removeAccountApprovedMachines(phoneKeyRef, forget);
  if (outcome.hintsForgotten === false) {
    throw new Error("The direct addresses of this account's machines could not be erased from this phone.");
  }
}

export const mobileCloudSession = createMobileCloudSessionController({
  pruneAccountMachines: (phoneKeyRef) => pruneAccountPenMachines(phoneKeyRef),
  retireOwnerMedia: async (phoneKeyRef) =>
    (await import("../../connection/penHttpTunnel")).retirePenOwnerMedia(phoneKeyRef),
});
