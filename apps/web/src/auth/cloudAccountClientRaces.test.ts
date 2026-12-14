// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetCloudAccountStoreForTests,
  beginCloudSignIn,
  buildFakeAccountSnapshot,
  cancelCloudSignIn,
  getCloudAccountHttpBridge,
  parseCloudAccountStatus,
  refreshCloudAccountStatus,
  signOutCloudAccount,
  skipCloudAuthGateLocally,
  reconcileAccountReturn,
  submitCloudLoginHandoff,
  type CloudAccountStoreSnapshot,
} from "./cloudAccountClient.ts";

beforeEach(() => {
  __resetCloudAccountStoreForTests();
});

afterEach(() => {
  __resetCloudAccountStoreForTests();
  vi.restoreAllMocks();
});

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("cloudAccountClient sign-out and account-switch races", () => {
  const CONFIG = { baseUrl: "http://127.0.0.1:4193", token: "tok" } as const;

  function statusBody(accountId: string | null): Record<string, unknown> {
    return accountId === null
      ? {
          authenticated: false,
          authGateRequired: true,
          status: "anonymous",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: null,
          earlyAccess: null,
        }
      : {
          authenticated: true,
          authGateRequired: false,
          status: "signed_in",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: { accountId, email: accountId + "@example.com", displayName: accountId, provider: "google" },
          earlyAccess: {
            status: "earlyAccess",
            relayAllowed: true,
            tier: "ultra",
            hostsUsed: 1,
            maxHosts: 100,
            phonesUsed: 0,
            maxPhones: null,
            allowProxy: false,
            monthlyCapBytes: null,
          },
        };
  }

  function signedInSnapshot(accountId: string): CloudAccountStoreSnapshot {
    return {
      ...buildFakeAccountSnapshot("auth-gate"),
      fakeMode: null,
      phase: "ready",
      data: parseCloudAccountStatus(statusBody(accountId)),
    };
  }

  function loginBody(deviceCode: string): Record<string, unknown> {
    return {
      provider: "google",
      deviceCode,
      userCode: "SWCH-0001",
      verificationUri: "https://auth.trygoat.ai/device?code=SWCH-0001",
      expiresAtMs: Date.now() + 600_000,
      intervalSec: 5,
    };
  }

  function deferred<T>(): { readonly promise: Promise<T>; readonly resolve: (value: T) => void } {
    let resolve: (value: T) => void = () => undefined;
    const promise = new Promise<T>((r) => {
      resolve = r;
    });
    return { promise, resolve };
  }

  it("never restores a previous user from a manual handoff answered after logout", async () => {
    const manual = deferred<Response>();
    const fetchImpl = vi.fn(async (input: RequestInfo | URL) => String(input).endsWith("/handoff")
      ? manual.promise : jsonResponse(statusBody(null)));
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("first"), config: CONFIG, fetchImpl });
    const result = submitCloudLoginHandoff("test-handoff");
    await signOutCloudAccount();
    manual.resolve(jsonResponse(statusBody("first")));
    await result;
    expect(getCloudAccountHttpBridge().snapshot.data?.authenticated).toBe(false);
  });

  it("wakes the desktop on mesh wait and supersedes a stale focus read", async () => {
    const stale = deferred<Response>();
    const revealWindow = vi.fn(async () => {});
    vi.stubGlobal("goat2Desktop", { revealWindow });
    const waiting = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    let reads = 0;
    const fetchImpl = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/login")) return jsonResponse(loginBody("pending"));
      if (String(input).endsWith("/complete")) return new Promise<Response>(() => undefined);
      return ++reads === 1 ? stale.promise : jsonResponse(waiting.data);
    });
    try {
      __resetCloudAccountStoreForTests({ config: CONFIG, fetchImpl });
      await beginCloudSignIn("google");
      const old = refreshCloudAccountStatus({ silent: true });
      window.dispatchEvent(new Event("focus"));
      await vi.waitFor(() => expect(revealWindow).toHaveBeenCalledOnce());
      stale.resolve(jsonResponse(statusBody(null)));
      await old;
      expect(getCloudAccountHttpBridge().snapshot.data?.meshJoin?.state).toBe("waiting_for_online_member");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("handles the account WS signal immediately after re-login, even after local dismissal", async () => {
    const waiting = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    const fetchImpl = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/logout")) return jsonResponse(statusBody(null));
      if (String(input).endsWith("/login")) return jsonResponse(loginBody("another"));
      if (String(input).endsWith("/complete")) return new Promise<Response>(() => undefined);
      return jsonResponse(waiting.data);
    });
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("first"), config: CONFIG, fetchImpl });
    await signOutCloudAccount();
    skipCloudAuthGateLocally();
    await beginCloudSignIn("google");
    expect(getCloudAccountHttpBridge().snapshot.skippedLocal).toBe(false);
    await reconcileAccountReturn();
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin).toBeNull();
    expect(getCloudAccountHttpBridge().snapshot.data?.meshJoin?.state).toBe("waiting_for_online_member");
    skipCloudAuthGateLocally();
    await reconcileAccountReturn();
    expect(getCloudAccountHttpBridge().snapshot.skippedLocal).toBe(true);
    await signOutCloudAccount();
  });

  it("keeps a fresh browser attempt open across focus and visibility while Pen echoes the old wait", async () => {
    const waiting = buildFakeAccountSnapshot("auth-gate-mesh-waiting");
    const fetchImpl = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/login")) return jsonResponse(loginBody("new-login"));
      if (String(input).endsWith("/complete")) return new Promise<Response>(() => undefined);
      return jsonResponse(waiting.data);
    });
    __resetCloudAccountStoreForTests({ snapshot: { ...waiting, fakeMode: null }, config: CONFIG, fetchImpl });
    await beginCloudSignIn("google");
    document.dispatchEvent(new Event("visibilitychange"));
    await reconcileAccountReturn();
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin?.deviceCode).toBe("new-login");
    cancelCloudSignIn();
  });

  it("invalidates a late manual reply when another window signs out while this one is anonymous", async () => {
    const manual = deferred<Response>();
    const fetchImpl = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/login")) return jsonResponse(loginBody("another-window"));
      if (String(input).endsWith("/complete")) return new Promise<Response>(() => undefined);
      if (String(input).endsWith("/handoff")) return manual.promise;
      return jsonResponse(statusBody(null));
    });
    __resetCloudAccountStoreForTests({ config: CONFIG, fetchImpl });
    await refreshCloudAccountStatus();
    await beginCloudSignIn("google");
    const pending = submitCloudLoginHandoff("synthetic");
    await reconcileAccountReturn("accountSignedOut");
    manual.resolve(jsonResponse(statusBody("old")));
    await pending;
    expect(getCloudAccountHttpBridge().snapshot.data?.authenticated).toBe(false);
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin).toBeNull();
  });

  it("drops a status read that started before sign-out instead of restoring the signed-out account", async () => {
    const staleStatus = deferred<Response>();
    let statusCalls = 0;
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/status") {
        statusCalls += 1;
        return statusCalls === 1 ? staleStatus.promise : jsonResponse(statusBody(null));
      }
      if (pathname === "/api/account/logout") return jsonResponse(statusBody(null));
      return jsonResponse({}, 404);
    });
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("acct_a"), config: CONFIG, fetchImpl: fetchMock });

    // A background poll leaves while account A is signed in and is answered late, after sign-out.
    const staleRead = refreshCloudAccountStatus({ silent: true });
    await signOutCloudAccount();
    expect(getCloudAccountHttpBridge().snapshot.data?.authenticated).toBe(false);

    staleStatus.resolve(jsonResponse(statusBody("acct_a")));
    await staleRead;
    expect(getCloudAccountHttpBridge().snapshot.data?.authenticated).toBe(false);
    expect(getCloudAccountHttpBridge().snapshot.data?.account ?? null).toBeNull();
  });

  it("keeps Account B's pending sign-in while the host still reports Account A, then finishes on B", async () => {
    let hostAccount = "acct_a";
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/status") return jsonResponse(statusBody(hostAccount));
      if (pathname === "/api/account/login") return jsonResponse(loginBody("dev_switch_b"));
      // login/complete long-polls while the browser is open, so only the status polls below answer.
      if (pathname === "/api/account/login/complete") return new Promise<Response>(() => undefined);
      return jsonResponse({}, 404);
    });
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("acct_a"), config: CONFIG, fetchImpl: fetchMock });

    await beginCloudSignIn("google");
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin?.deviceCode).toBe("dev_switch_b");

    // The 2 s status poll answers with the account that is still signed in.
    await refreshCloudAccountStatus({ silent: true });
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin?.deviceCode).toBe("dev_switch_b");
    expect(getCloudAccountHttpBridge().snapshot.data?.account?.accountId).toBe("acct_a");

    // The browser finishes as Account B: the switch completes.
    hostAccount = "acct_b";
    await refreshCloudAccountStatus({ silent: true });
    expect(getCloudAccountHttpBridge().snapshot.pendingLogin).toBeNull();
    expect(getCloudAccountHttpBridge().snapshot.data?.account?.accountId).toBe("acct_b");
  });

  it("does not install a sign-in that was cancelled or signed out while it was starting", async () => {
    for (const interrupt of ["cancel", "signOut"] as const) {
      const login = deferred<Response>();
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
        if (pathname === "/api/account/login") return login.promise;
        if (pathname === "/api/account/logout") return jsonResponse(statusBody(null));
        if (pathname === "/api/account/status") return jsonResponse(statusBody(null));
        return jsonResponse({ error: "authorization_pending" }, 428);
      });
      __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot("acct_a"), config: CONFIG, fetchImpl: fetchMock });

      const starting = beginCloudSignIn("google");
      if (interrupt === "cancel") cancelCloudSignIn();
      else await signOutCloudAccount();
      login.resolve(jsonResponse(loginBody("dev_late_" + interrupt)));
      await starting;

      const snap = getCloudAccountHttpBridge().snapshot;
      expect(snap.pendingLogin).toBeNull();
      expect(snap.busyAction).toBeNull();
      expect(fetchMock.mock.calls.some(([input]) => String(input).endsWith("/api/account/login/complete"))).toBe(false);
    }
  });
});
