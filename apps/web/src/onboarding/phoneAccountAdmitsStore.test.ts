// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import type { CloudAccountStoreSnapshot } from "../auth/cloudAccountCodec.ts";
import { phoneAccountAdmitsStore } from "./phoneAccountAdmitsStore.ts";

const HTTP = { baseUrl: "http://127.0.0.1:1", token: "tok" };

function signedInSnapshot(authenticated: boolean, accountId = "acct_1"): CloudAccountStoreSnapshot {
  return {
    phase: "ready",
    data: {
      authenticated,
      authGateRequired: false,
      status: authenticated ? "signed_in" : "anonymous",
      loginUrl: "https://trygoat.ai",
      account: authenticated
        ? {
            accountId,
            email: `${accountId}@trygoat.ai`,
            displayName: "Owner",
            provider: "google",
          }
        : null,
      providers: { google: "enabled", github: "enabled" },
      earlyAccess: null,
      meshJoin: null,
    },
    error: null,
    pendingLogin: null,
    loginExpired: false,
    loginError: null,
    busyAction: null,
    nowMs: Date.now(),
    fakeMode: null,
    skippedLocal: false,
  };
}

function sampleAdmit(id = "admit_1", deviceName = "Pixel 9 Pro", code = "482910") {
  return {
    id,
    deviceName,
    platform: "android",
    email: "owner@trygoat.ai",
    code,
    fingerprint: "ABCD 1234",
    at: 1_797_000_000_000,
    expiresAt: 1_797_000_600_000,
  };
}

describe("phoneAccountAdmitsStore", () => {
  let visibility: DocumentVisibilityState = "visible";
  let cleanups: Array<() => void> = [];
  let responseRequests: ReturnType<typeof sampleAdmit>[] = [];
  let fetchMock: ReturnType<typeof vi.fn>;

  const setVisibility = (next: DocumentVisibilityState) => {
    visibility = next;
    document.dispatchEvent(new Event("visibilitychange"));
  };

  beforeEach(() => {
    visibility = "visible";
    responseRequests = [];

    vi.useFakeTimers();
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);

    fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/api/account/phone-admits")) {
        return new Response(JSON.stringify({ requests: responseRequests }), { status: 200 });
      }
      return new Response(JSON.stringify({ state: "approved" }), { status: 200 });
    });

    vi.stubGlobal("fetch", fetchMock);
    window.history.replaceState(null, "", "/?host=" + encodeURIComponent("ws://127.0.0.1:1/ws"));
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(false), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
  });

  afterEach(() => {
    for (const cleanup of cleanups.splice(0).reverse()) cleanup();
    __resetCloudAccountStoreForTests();
    window.history.replaceState(null, "", "/");
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("keeps gentle 15s background polling while hidden when signed into a cloud account and surfaces pending phone approvals", async () => {
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    const snapshots: number[] = [];
    cleanups.push(phoneAccountAdmitsStore.subscribe(() => snapshots.push(phoneAccountAdmitsStore.getSnapshot().length)));

    await vi.advanceTimersByTimeAsync(0);
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // Hide/minimize Desktop window.
    setVisibility("hidden");
    fetchMock.mockClear();

    // Still quiet for short durations (does not burn 3s foreground rate).
    await vi.advanceTimersByTimeAsync(5_000);
    expect(fetchMock).not.toHaveBeenCalled();

    // Phone initiates pairing while Desktop is hidden; gentle 15s background poll catches it.
    responseRequests = [sampleAdmit("admit_bg_1", "Pixel 9 Pro", "482910")];
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(1);
    expect(phoneAccountAdmitsStore.getSnapshot()[0]?.deviceName).toBe("Pixel 9 Pro");
    expect(snapshots.at(-1)).toBe(1);

    // Subsequent background poll runs again after another 15s without overlapping timers.
    await vi.advanceTimersByTimeAsync(15_000);
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("holds zero timers while hidden when NOT signed into a cloud account, arms on sign-in, and cancels + clears on sign-out", async () => {
    cleanups.push(phoneAccountAdmitsStore.subscribe(() => {}));
    await vi.advanceTimersByTimeAsync(0);

    setVisibility("hidden");
    fetchMock.mockClear();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetchMock).not.toHaveBeenCalled();

    // Signing in while hidden arms background polling and surfaces pending approvals.
    responseRequests = [sampleAdmit("admit_acct_1", "Galaxy S25")];
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    await vi.advanceTimersByTimeAsync(15_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(1);

    // Signing out while hidden immediately cancels background polling and clears stale requests.
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(false), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    fetchMock.mockClear();
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("refreshes immediately on window focus and visibilitychange without double-fetching when both fire together", async () => {
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    cleanups.push(phoneAccountAdmitsStore.subscribe(() => {}));
    await vi.advanceTimersByTimeAsync(0);
    fetchMock.mockClear();

    // Window already visible behind another app: focus triggers an immediate refresh.
    responseRequests = [sampleAdmit("admit_focus_1", "iPhone 16")];
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(phoneAccountAdmitsStore.getSnapshot()[0]?.id).toBe("admit_focus_1");

    // Returning from hidden with back-to-back visibilitychange + focus coalesces via inFlight.
    setVisibility("hidden");
    fetchMock.mockClear();
    setVisibility("visible");
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("answers a pending request and removes it from the snapshot, and cleans up all timers on unsubscribe", async () => {
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    responseRequests = [sampleAdmit("admit_ans_1", "iPhone 16 Pro")];
    const stop = phoneAccountAdmitsStore.subscribe(() => {});
    cleanups.push(stop);
    await vi.advanceTimersByTimeAsync(0);
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(1);

    const res = await phoneAccountAdmitsStore.answer("admit_ans_1", true);
    expect(res).toEqual({ ok: true, state: "approved" });
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(0);

    setVisibility("hidden");
    expect(vi.getTimerCount()).toBe(1);
    stop();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("drops a late in-flight response after sign-out and clears requests on direct account A -> B switch (P2-1, P2-2)", async () => {
    let resolveDeferred!: (res: Response) => void;
    const deferredFetch = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveDeferred = resolve;
        }),
    );
    vi.stubGlobal("fetch", deferredFetch);
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true, "acct_A"), config: HTTP, fetchImpl: deferredFetch as unknown as typeof fetch });
    cleanups.push(phoneAccountAdmitsStore.subscribe(() => {}));

    // Poll is in flight for account A; hide and sign out before response arrives.
    setVisibility("hidden");
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(false), config: HTTP, fetchImpl: deferredFetch as unknown as typeof fetch });
    expect(vi.getTimerCount()).toBe(0);

    // Late response from account A must be dropped, not repopulated.
    resolveDeferred(new Response(JSON.stringify({ requests: [sampleAdmit("old_A", "Account A Phone")] }), { status: 200 }));
    await vi.advanceTimersByTimeAsync(0);
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);

    // Now test direct switch from account A -> account B (same-account token refresh keeps requests).
    vi.stubGlobal("fetch", fetchMock);
    responseRequests = [sampleAdmit("req_A", "Phone A")];
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true, "acct_A"), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    await vi.advanceTimersByTimeAsync(15_000);
    expect(phoneAccountAdmitsStore.getSnapshot()[0]?.id).toBe("req_A");

    // Same account on a rotated token must not clear/flicker the request.
    __resetCloudAccountStoreForTests({
      snapshot: signedInSnapshot(true, "acct_A"),
      config: { baseUrl: HTTP.baseUrl, token: "tok_rotated" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });
    expect(phoneAccountAdmitsStore.getSnapshot()[0]?.id).toBe("req_A");

    // Switching directly to account B clears account A's pending requests immediately.
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true, "acct_B"), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    expect(phoneAccountAdmitsStore.getSnapshot()).toHaveLength(0);
  });

  it("keeps background polling armed across a transient missing host endpoint and recovers when it returns (P3-2)", async () => {
    __resetCloudAccountStoreForTests({ snapshot: signedInSnapshot(true), config: HTTP, fetchImpl: fetchMock as unknown as typeof fetch });
    cleanups.push(phoneAccountAdmitsStore.subscribe(() => {}));
    await vi.advanceTimersByTimeAsync(0);

    setVisibility("hidden");
    fetchMock.mockClear();

    // Endpoint briefly disappears while hidden.
    window.history.replaceState(null, "", "/");
    await vi.advanceTimersByTimeAsync(15_000);
    expect(fetchMock).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(1);

    // Endpoint returns; next 15s tick resumes polling automatically.
    window.history.replaceState(null, "", "/?host=" + encodeURIComponent("ws://127.0.0.1:1/ws"));
    responseRequests = [sampleAdmit("admit_recovered", "Pixel 9")];
    await vi.advanceTimersByTimeAsync(15_000);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(phoneAccountAdmitsStore.getSnapshot()[0]?.id).toBe("admit_recovered");
  });
});
