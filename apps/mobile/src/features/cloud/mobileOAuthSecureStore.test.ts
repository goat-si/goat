import { describe, expect, it } from "vite-plus/test";
import {
  createMobileOAuthSecureStore,
  MOBILE_OAUTH_SESSION_KEY,
  roomKeyStorageKey,
  type InvalidationStore,
  type KeychainBackend,
  type MobileAccountRoomKeyRecord,
  type MobileOAuthSession,
} from "./mobileOAuthSecureStore";

const KEY32 = "A".repeat(43);

function makeSession(overrides?: Partial<MobileOAuthSession>): MobileOAuthSession {
  return {
    sessionId: "ms_testsession0001",
    accountId: "acct_owner_1",
    sub: "google-sub-1",
    email: "owner@trygoat.ai",
    displayName: "Owner",
    provider: "google",
    loginUrl: "https://auth.trygoat.ai",
    channel: "dev",
    noiseKeyBase64: KEY32,
    noisePubBase64: "B".repeat(43),
    signPubBase64: "C".repeat(43),
    assertionJson: '{"body":"abc","sig":"def"}',
    meshId: "mesh_01",
    roster: [
      { nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", noisePub: "D".repeat(43), meshId: "mesh_01", name: "Mac Studio" },
    ],
    expiresAtMs: 2_000_000_000_000,
    signedInAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

function makeMemoryKeychain(opts?: { failDelete?: boolean; failGet?: boolean }): {
  backend: KeychainBackend;
  map: Map<string, string>;
} {
  const map = new Map<string, string>();
  return {
    map,
    backend: {
      async getItem(key) {
        if (opts?.failGet) throw new Error("keychain locked");
        return map.get(key) ?? null;
      },
      async setItem(key, value) {
        map.set(key, value);
      },
      async deleteItem(key) {
        if (opts?.failDelete) throw new Error("keychain delete failed");
        map.delete(key);
      },
    },
  };
}

function makeMemoryInvalidation(opts?: { failRead?: boolean; failWrite?: boolean }): {
  store: InvalidationStore;
  ids: string[];
} {
  const ids: string[] = [];
  return {
    ids,
    store: {
      async readInvalidatedIds() {
        if (opts?.failRead) throw new Error("corrupt invalidation file");
        return [...ids];
      },
      async recordInvalidatedId(sessionId) {
        if (opts?.failWrite) throw new Error("disk full");
        if (!ids.includes(sessionId)) ids.unshift(sessionId);
      },
    },
  };
}

describe("mobileOAuthSecureStore", () => {
  it("saves and hydrates a valid session for matching channel", async () => {
    const kc = makeMemoryKeychain();
    const inv = makeMemoryInvalidation();
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    const session = makeSession();
    await store.saveSession(session);
    const res = await store.hydrateSession("dev", 1_800_000_000_000);
    expect(res.status).toBe("ok");
    if (res.status === "ok") {
      expect(res.session.accountId).toBe("acct_owner_1");
      expect(res.session.roster).toHaveLength(1);
    }
  });

  it("refuses cross-channel hydration (dev vs release isolation)", async () => {
    const kc = makeMemoryKeychain();
    const inv = makeMemoryInvalidation();
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    await store.saveSession(makeSession({ channel: "dev" }));
    const res = await store.hydrateSession("release", 1_800_000_000_000);
    expect(res).toEqual({ status: "channel_mismatch", session: null });
  });

  it("refuses expired session on hydration", async () => {
    const kc = makeMemoryKeychain();
    const inv = makeMemoryInvalidation();
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    await store.saveSession(makeSession({ expiresAtMs: 1_750_000_000_000 }));
    const res = await store.hydrateSession("dev", 1_800_000_000_000);
    expect(res).toEqual({ status: "expired", session: null });
  });

  it("fails closed on startup when durable invalidation store is unreadable/corrupt", async () => {
    const kc = makeMemoryKeychain();
    const inv = makeMemoryInvalidation({ failRead: true });
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    await store.saveSession(makeSession());
    const res = await store.hydrateSession("dev", 1_800_000_000_000);
    expect(res).toEqual({ status: "storage_unreadable", session: null });
  });

  it("prevents resurrection after restart when Keychain deletion fails but durable invalidation succeeds", async () => {
    const kc = makeMemoryKeychain({ failDelete: true });
    const inv = makeMemoryInvalidation();
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    const session = makeSession();
    await store.saveSession(session);
    const roomRecord: MobileAccountRoomKeyRecord = {
      accountId: session.accountId,
      meshId: "mesh_01",
      epoch: 1,
      roomKeyBase64: "R".repeat(43),
      relayUrls: ["https://relay.dev.trygoat.ai"],
      channel: "dev",
      verifiedMembers: [
        { nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", noisePub: "D".repeat(43), meshId: "mesh_01", name: "Mac Studio" },
      ],
      fetchedAtMs: 1_700_000_000_000,
    };
    await store.saveRoomKey(roomRecord);

    const signOutRes = await store.clearSession(session.sessionId, session.accountId);
    expect(signOutRes).toEqual({ ok: true, cleanupWarning: "keychain_delete_retry" });
    // Even though Keychain still holds the raw item, restart MUST refuse hydration via durable gate.
    expect(kc.map.has(MOBILE_OAUTH_SESSION_KEY)).toBe(true);
    const restarted = await store.hydrateSession("dev", 1_800_000_000_000);
    expect(restarted).toEqual({ status: "invalidated", session: null });
  });

  it("returns honest sign_out_failed when BOTH durable invalidation write and Keychain delete fail", async () => {
    const kc = makeMemoryKeychain({ failDelete: true });
    const inv = makeMemoryInvalidation({ failWrite: true });
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    const session = makeSession();
    await store.saveSession(session);
    const signOutRes = await store.clearSession(session.sessionId, session.accountId);
    expect(signOutRes).toEqual({ ok: false, code: "sign_out_failed" });
  });

  it("clears both session and room key cleanly on normal sign-out", async () => {
    const kc = makeMemoryKeychain();
    const inv = makeMemoryInvalidation();
    const store = createMobileOAuthSecureStore({ keychain: kc.backend, invalidation: inv.store });

    const session = makeSession();
    await store.saveSession(session);
    await store.saveRoomKey({
      accountId: session.accountId,
      meshId: "mesh_01",
      epoch: 2,
      roomKeyBase64: "R".repeat(43),
      relayUrls: ["https://relay.dev.trygoat.ai"],
      channel: "dev",
      verifiedMembers: [
        { nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", noisePub: "D".repeat(43), meshId: "mesh_01", name: "Mac Studio" },
      ],
      fetchedAtMs: 1_700_000_000_000,
    });
    expect(kc.map.has(roomKeyStorageKey(session.accountId))).toBe(true);

    const signOutRes = await store.clearSession(session.sessionId, session.accountId);
    expect(signOutRes).toEqual({ ok: true });
    expect(kc.map.has(MOBILE_OAUTH_SESSION_KEY)).toBe(false);
    expect(kc.map.has(roomKeyStorageKey(session.accountId))).toBe(false);
  });
});
