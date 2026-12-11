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
