// OS Keychain / Android Keystore storage for Mobile OAuth sessions and E2EE account room keys.
//
// C4 Security Invariants:
// - NEVER stores tokens, assertions, Noise keys, or room keys in AsyncStorage, SQLite, or logs.
// - Uses expo-secure-store with AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY so secrets never leave device hardware backup.
// - Durable fail-closed startup invalidation gate: sign-out writes the sessionId to a non-secret invalidation file
//   and deletes Keychain entries. On startup, if the invalidation file is unreadable/corrupt OR lists sessionId,
//   hydration FAILS CLOSED and refuses to trust Keychain credentials. If BOTH invalidation write and SecureStore
//   deletion fail on sign-out, clearSession returns { ok: false, code: "sign_out_failed" }.
import type * as FileSystemModule from "expo-file-system";
import type * as SecureStoreModule from "expo-secure-store";

export type MobilePenChannel = "dev" | "release";
export type MobileOAuthProvider = "google" | "github";

export interface AuthenticatedRosterMachine {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly meshId: string;
  readonly name: string;
}

export interface MobileOAuthSession {
  readonly sessionId: string;
  readonly accountId: string;
  readonly sub: string;
  readonly email: string | null;
  readonly displayName: string;
  readonly provider: MobileOAuthProvider;
  readonly loginUrl: string;
  readonly channel: MobilePenChannel;
  /** 32-byte base64url Noise private seed (derives Ed25519 signing key & Noise keypair inside Go). */
  readonly noiseKeyBase64: string;
  readonly noisePubBase64: string;
  readonly signPubBase64: string;
  /** Verified login.Assertion JSON (`{"body":"...","sig":"..."}`) sent ONLY inside E2EE Noise_IK account-phone stream. */
  readonly assertionJson: string;
  /** Optional relay entitlement token from verified login.Token (used ONLY for relay WebSocket auth). */
  readonly entitlement?: string;
  readonly meshId: string | null;
  /** Bootstrap roster hints from /v1/device/token (unverified until desktop-authenticated via /api/account/room-key). */
  readonly roster: ReadonlyArray<AuthenticatedRosterMachine>;
  /** True while roster comes from unsigned /v1/device/token tok.Mesh metadata rather than an approved desktop. */
  readonly rosterUnverified?: boolean;
  readonly expiresAtMs: number;
  readonly signedInAtMs: number;
}

export interface MobileAccountRoomKeyRecord {
  readonly accountId: string;
  readonly meshId: string;
  readonly epoch: number;
  readonly roomKeyBase64: string;
  readonly relayUrls: ReadonlyArray<string>;
  readonly channel: MobilePenChannel;
  /** Cryptographically authenticated mesh members received over E2EE GET /api/account/room-key. */
  readonly verifiedMembers: ReadonlyArray<AuthenticatedRosterMachine>;
  readonly fetchedAtMs: number;
}

export interface KeychainBackend {
  getItem(key: string): Promise<string | null>;
  setItem(key: string, value: string): Promise<void>;
  deleteItem(key: string): Promise<void>;
}

export interface InvalidationStore {
  /** Reads the list of invalidated session IDs. Returns [] if marker does not exist yet; throws on I/O or corruption. */
  readInvalidatedIds(): Promise<ReadonlyArray<string>>;
  /** Durably appends sessionId to the invalidation list (bounded to MAX_INVALIDATED_IDS). */
  recordInvalidatedId(sessionId: string): Promise<void>;
}

export type HydrateSessionResult =
  | { readonly status: "ok"; readonly session: MobileOAuthSession }
  | { readonly status: "empty"; readonly session: null }
  | { readonly status: "invalidated"; readonly session: null }
  | { readonly status: "expired"; readonly session: null }
  | { readonly status: "channel_mismatch"; readonly session: null }
  | { readonly status: "storage_unreadable"; readonly session: null };

export type SignOutCleanupResult =
  | { readonly ok: true; readonly cleanupWarning?: "keychain_delete_retry" }
  | { readonly ok: false; readonly code: "sign_out_failed" };

export const MOBILE_OAUTH_SESSION_KEY = "goat.mobile.oauth.session.v1";
export const MOBILE_OAUTH_ROOM_KEY_PREFIX = "goat.mobile.oauth.roomkey.v1.";
const MAX_INVALIDATED_IDS = 32;
const INVALIDATION_FILE_NAME = "goat-mobile-oauth-invalidated.v1.json";

let secureStorePromise: Promise<typeof SecureStoreModule> | null = null;
function loadSecureStore(): Promise<typeof SecureStoreModule> {
  return (secureStorePromise ??= import("expo-secure-store"));
}

let fileSystemPromise: Promise<typeof FileSystemModule> | null = null;
function loadFileSystem(): Promise<typeof FileSystemModule> {
  return (fileSystemPromise ??= import("expo-file-system"));
}

export const defaultKeychainBackend: KeychainBackend = {
  async getItem(key) {
    const SecureStore = await loadSecureStore();
    return SecureStore.getItemAsync(key, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    });
  },
  async setItem(key, value) {
    const SecureStore = await loadSecureStore();
    return SecureStore.setItemAsync(key, value, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    });
  },
  async deleteItem(key) {
    const SecureStore = await loadSecureStore();
    return SecureStore.deleteItemAsync(key, {
      keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
    });
  },
};

function invalidationFile(FileSystem: typeof FileSystemModule) {
  return new FileSystem.File(FileSystem.Paths.document, INVALIDATION_FILE_NAME);
}

export const defaultInvalidationStore: InvalidationStore = {
  async readInvalidatedIds(): Promise<ReadonlyArray<string>> {
    const FileSystem = await loadFileSystem();
    const file = invalidationFile(FileSystem);
    if (!file.exists) {
      return [];
    }
    const raw = await file.text();
    const parsed: unknown = JSON.parse(raw);
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      !Array.isArray((parsed as { invalidatedSessionIds?: unknown }).invalidatedSessionIds)
    ) {
      throw new Error("invalidated session store is corrupt");
    }
    const list = (parsed as { invalidatedSessionIds: unknown[] }).invalidatedSessionIds;
    const ids: string[] = [];
    for (const item of list) {
      if (typeof item !== "string" || item.length === 0) {
        throw new Error("invalidated session store contains malformed entry");
      }
      ids.push(item);
    }
    return ids;
  },
  async recordInvalidatedId(sessionId: string): Promise<void> {
    const FileSystem = await loadFileSystem();
    const file = invalidationFile(FileSystem);
    let existing: string[] = [];
    if (file.exists) {
      const raw = await file.text();
      const parsed: unknown = JSON.parse(raw);
      if (
        typeof parsed === "object" &&
        parsed !== null &&
        Array.isArray((parsed as { invalidatedSessionIds?: unknown }).invalidatedSessionIds)
      ) {
        existing = (parsed as { invalidatedSessionIds: unknown[] }).invalidatedSessionIds.filter(
          (v): v is string => typeof v === "string" && v.length > 0,
        );
      }
    }
    const deduped = [sessionId, ...existing.filter((id) => id !== sessionId)].slice(
      0,
      MAX_INVALIDATED_IDS,
    );
    file.write(JSON.stringify({ version: 1, invalidatedSessionIds: deduped }));
  },
};

function safeAccountKeySuffix(accountId: string): string {
  return accountId.replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 64);
}

export function roomKeyStorageKey(accountId: string): string {
  return `${MOBILE_OAUTH_ROOM_KEY_PREFIX}${safeAccountKeySuffix(accountId)}`;
}

function isValidRosterItem(raw: unknown): raw is AuthenticatedRosterMachine {
  if (typeof raw !== "object" || raw === null) return false;
  const r = raw as Record<string, unknown>;
  return (
    typeof r.nodeId === "string" &&
    r.nodeId.length > 0 &&
    typeof r.noisePub === "string" &&
    r.noisePub.length > 0 &&
    typeof r.meshId === "string" &&
    typeof r.name === "string"
  );
}

function isValidSessionShape(raw: unknown): raw is MobileOAuthSession {
  if (typeof raw !== "object" || raw === null) return false;
  const r = raw as Record<string, unknown>;
  return (
    typeof r.sessionId === "string" &&
    r.sessionId.length >= 8 &&
    typeof r.accountId === "string" &&
    r.accountId.length > 0 &&
    typeof r.sub === "string" &&
    (r.email === null || typeof r.email === "string") &&
    typeof r.displayName === "string" &&
    (r.provider === "google" || r.provider === "github") &&
    typeof r.loginUrl === "string" &&
    r.loginUrl.length > 0 &&
    (r.channel === "dev" || r.channel === "release") &&
    typeof r.noiseKeyBase64 === "string" &&
    r.noiseKeyBase64.length === 43 &&
    typeof r.noisePubBase64 === "string" &&
    r.noisePubBase64.length === 43 &&
    typeof r.signPubBase64 === "string" &&
    r.signPubBase64.length === 43 &&
    typeof r.assertionJson === "string" &&
    r.assertionJson.length > 0 &&
    (r.entitlement === undefined || typeof r.entitlement === "string") &&
    (r.meshId === null || typeof r.meshId === "string") &&
    Array.isArray(r.roster) &&
    r.roster.every(isValidRosterItem) &&
    typeof r.expiresAtMs === "number" &&
    Number.isFinite(r.expiresAtMs) &&
    typeof r.signedInAtMs === "number" &&
    Number.isFinite(r.signedInAtMs)
  );
}

function isValidRoomKeyShape(raw: unknown): raw is MobileAccountRoomKeyRecord {
  if (typeof raw !== "object" || raw === null) return false;
  const r = raw as Record<string, unknown>;
  return (
    typeof r.accountId === "string" &&
    r.accountId.length > 0 &&
    typeof r.meshId === "string" &&
    r.meshId.length > 0 &&
    typeof r.epoch === "number" &&
    Number.isInteger(r.epoch) &&
    r.epoch > 0 &&
    typeof r.roomKeyBase64 === "string" &&
    r.roomKeyBase64.length === 43 &&
    Array.isArray(r.relayUrls) &&
    r.relayUrls.every((u) => typeof u === "string" && u.length > 0) &&
    (r.channel === "dev" || r.channel === "release") &&
    Array.isArray(r.verifiedMembers) &&
    r.verifiedMembers.every(isValidRosterItem) &&
    typeof r.fetchedAtMs === "number" &&
    Number.isFinite(r.fetchedAtMs)
  );
}

export interface MobileOAuthSecureStore {
  hydrateSession(expectedChannel: MobilePenChannel, nowMs?: number): Promise<HydrateSessionResult>;
  saveSession(session: MobileOAuthSession): Promise<void>;
  clearSession(sessionId?: string | null, accountId?: string | null): Promise<SignOutCleanupResult>;
  loadRoomKey(accountId: string, expectedChannel: MobilePenChannel): Promise<MobileAccountRoomKeyRecord | null>;
  saveRoomKey(record: MobileAccountRoomKeyRecord): Promise<void>;
  deleteRoomKey(accountId: string): Promise<void>;
}

export function createMobileOAuthSecureStore(deps?: {
  readonly keychain?: KeychainBackend;
  readonly invalidation?: InvalidationStore;
}): MobileOAuthSecureStore {
  const keychain = deps?.keychain ?? defaultKeychainBackend;
  const invalidation = deps?.invalidation ?? defaultInvalidationStore;

  return {
    async hydrateSession(expectedChannel: MobilePenChannel, nowMs = Date.now()): Promise<HydrateSessionResult> {
      // Step 1 (FAIL CLOSED): Verify durable invalidation gate BEFORE trusting Keychain data.
      let invalidatedIds: ReadonlyArray<string>;
      try {
        invalidatedIds = await invalidation.readInvalidatedIds();
      } catch {
        return { status: "storage_unreadable", session: null };
      }

      // Step 2: Read session from OS Keychain / Android Keystore.
      let raw: string | null;
      try {
        raw = await keychain.getItem(MOBILE_OAUTH_SESSION_KEY);
      } catch {
        return { status: "storage_unreadable", session: null };
      }
      if (!raw) {
        return { status: "empty", session: null };
      }
      let parsed: unknown;
      try {
        parsed = JSON.parse(raw);
      } catch {
        return { status: "storage_unreadable", session: null };
      }
      if (!isValidSessionShape(parsed)) {
        return { status: "storage_unreadable", session: null };
      }

      // Step 3: Enforce durable invalidation marker (prevents resurrection after partial sign-out).
      if (invalidatedIds.includes(parsed.sessionId)) {
        await keychain.deleteItem(MOBILE_OAUTH_SESSION_KEY).catch(() => undefined);
        await keychain.deleteItem(roomKeyStorageKey(parsed.accountId)).catch(() => undefined);
        return { status: "invalidated", session: null };
      }

      // Step 4: Enforce channel isolation (dev vs release NEVER cross-hydrate).
      if (parsed.channel !== expectedChannel) {
        return { status: "channel_mismatch", session: null };
      }

      // Step 5: Enforce assertion expiry.
      if (parsed.expiresAtMs <= nowMs) {
        return { status: "expired", session: null };
      }

      return { status: "ok", session: parsed };
    },

    async saveSession(session: MobileOAuthSession): Promise<void> {
      await keychain.setItem(MOBILE_OAUTH_SESSION_KEY, JSON.stringify(session));
    },

    async clearSession(
      sessionId?: string | null,
      accountId?: string | null,
    ): Promise<SignOutCleanupResult> {
      let effectiveSessionId = sessionId ?? null;
      let effectiveAccountId = accountId ?? null;

      if (!effectiveSessionId || !effectiveAccountId) {
        try {
          const raw = await keychain.getItem(MOBILE_OAUTH_SESSION_KEY);
          if (raw) {
            const parsed: unknown = JSON.parse(raw);
            if (isValidSessionShape(parsed)) {
              effectiveSessionId ??= parsed.sessionId;
              effectiveAccountId ??= parsed.accountId;
            }
          }
        } catch {
          // Best-effort metadata read before deletion; failure handled by durable gate below.
        }
      }

      // Step 1: Durably record sessionId in the startup invalidation gate first.
      let invalidationPersisted = false;
      if (effectiveSessionId) {
        try {
          await invalidation.recordInvalidatedId(effectiveSessionId);
          invalidationPersisted = true;
        } catch {
          invalidationPersisted = false;
        }
      }

      // Step 2: Delete Keychain session and room key.
      let keychainDeleted = false;
      try {
        await keychain.deleteItem(MOBILE_OAUTH_SESSION_KEY);
        if (effectiveAccountId) {
          await keychain.deleteItem(roomKeyStorageKey(effectiveAccountId));
        }
        keychainDeleted = true;
      } catch {
        keychainDeleted = false;
      }

      if (keychainDeleted) {
        return { ok: true };
      }
      if (invalidationPersisted) {
        // Durable gate guarantees restart refuses the session even though Keychain deletion errored.
        return { ok: true, cleanupWarning: "keychain_delete_retry" };
      }
      // BOTH durable invalidation and Keychain deletion failed: fail closed and report honestly.
      return { ok: false, code: "sign_out_failed" };
    },

    async loadRoomKey(
      accountId: string,
      expectedChannel: MobilePenChannel,
    ): Promise<MobileAccountRoomKeyRecord | null> {
      try {
        const raw = await keychain.getItem(roomKeyStorageKey(accountId));
        if (!raw) return null;
        const parsed: unknown = JSON.parse(raw);
        if (!isValidRoomKeyShape(parsed)) return null;
        if (parsed.accountId !== accountId || parsed.channel !== expectedChannel) return null;
        return parsed;
      } catch {
        return null;
      }
    },

    async saveRoomKey(record: MobileAccountRoomKeyRecord): Promise<void> {
      await keychain.setItem(roomKeyStorageKey(record.accountId), JSON.stringify(record));
    },

    async deleteRoomKey(accountId: string): Promise<void> {
      await keychain.deleteItem(roomKeyStorageKey(accountId));
    },
  };
}
