import { describe, expect, it, vi } from "vitest";
import {
  PersistentIdentityStore,
  base64UrlEncode,
  deriveHmacTag,
  type HmacContext,
} from "../auth.ts";
import {
  BoundedReqIdLru,
  HeartbeatMonitor,
  NativePortManager,
  computeEffectiveBudgetMs,
} from "../nativePort.ts";
import {
  HEARTBEAT_INTERVAL_MS,
  HEARTBEAT_TIMEOUT_MS,
  PROTOCOL_VERSION,
  RECONNECT_BASE_MS,
  RECONNECT_MAX_MS,
  SLEEP_WAKE_GRACE_MS,
  SLEEP_WAKE_JUMP_THRESHOLD_MS,
  isRecord,
  type AuthChallengeFrame,
  type AuthOkFrame,
} from "../protocol.ts";
import { FakeClock, MemoryStorage } from "./testHelpers.ts";

const VALID_EXT_ID = "abcdefghijklmnopabcdefghijklmnop";
const PAIR_KEY_BYTES = new Uint8Array(32).map((_, i) => (i * 11 + 5) & 0xff);
const PAIR_KEY_B64 = base64UrlEncode(PAIR_KEY_BYTES);

class MockPort implements chrome.runtime.Port {
  readonly name: string;
  readonly sent: unknown[] = [];
  disconnected = false;
  private readonly msgListeners = new Set<(msg: unknown) => void>();
  private readonly discListeners = new Set<() => void>();
  private readonly sentWaiters: Array<{ readonly count: number; readonly resolve: () => void }> = [];

  constructor(name: string) {
    this.name = name;
  }

  postMessage(message: unknown): void {
    if (this.disconnected) throw new Error("port disconnected");
    this.sent.push(message);
    for (let i = this.sentWaiters.length - 1; i >= 0; i--) {
      const waiter = this.sentWaiters[i];
      if (waiter && this.sent.length >= waiter.count) {
        this.sentWaiters.splice(i, 1);
        waiter.resolve();
      }
    }
  }

  waitForSentCount(count: number): Promise<void> {
    if (this.sent.length >= count) return Promise.resolve();
    return new Promise<void>((resolve) => {
      this.sentWaiters.push({ count, resolve });
    });
  }

  disconnect(): void {
    this.disconnected = true;
  }

  emitMessage(msg: unknown): void {
    for (const fn of this.msgListeners) fn(msg);
  }

  emitDisconnect(): void {
    this.disconnected = true;
    for (const fn of this.discListeners) fn();
  }

  readonly onMessage = {
    addListener: (cb: (msg: unknown) => void) => {
      this.msgListeners.add(cb);
    },
    removeListener: (cb: (msg: unknown) => void) => {
      this.msgListeners.delete(cb);
    },
  };

  readonly onDisconnect = {
    addListener: (cb: () => void) => {
      this.discListeners.add(cb);
    },
    removeListener: (cb: () => void) => {
      this.discListeners.delete(cb);
    },
  };
}

async function performMockHandshake(
  port: MockPort,
  clock: FakeClock,
  authenticatedPromise: Promise<void>,
  /** Frames the host sends right behind auth.ok. */
  behindOk: readonly unknown[] = [],
): Promise<void> {
  await port.waitForSentCount(1);
  const hello = port.sent[0];
  expect(isRecord(hello)).toBe(true);
  if (!isRecord(hello)) return;
  const instanceId = String(hello["instanceId"]);
  const clientNonce = String(hello["clientNonce"]);
  const epoch = "11223344556677889900aabbccddeeff";
  const serverNonce = "srv_nonce_0123456789abcdef012345";

  const challenge: AuthChallengeFrame = {
    v: PROTOCOL_VERSION,
    t: "auth.challenge",
    hostVersion: "0.2.0",
    epoch,
    serverNonce,
    issuedAtMs: clock.wallNow(),
    expiresInMs: 10_000,
    negotiatedCapabilities: ["cdp_flat_session_125", "tab_groups"],
    bootstrapPairKey: PAIR_KEY_B64,
  };
  port.emitMessage(challenge);

  await port.waitForSentCount(2);
  const authRes = port.sent[1];
  expect(isRecord(authRes)).toBe(true);
  if (!isRecord(authRes)) return;
  expect(authRes["t"]).toBe("auth.response");

  const ctx: HmacContext = {
    extensionId: VALID_EXT_ID,
    instanceId,
    clientNonce,
    serverNonce,
    epoch,
  };
  const serverProof = await deriveHmacTag(PAIR_KEY_BYTES, ctx, "server");
  const okFrame: AuthOkFrame = {
    v: PROTOCOL_VERSION,
    t: "auth.ok",
    epoch,
    sessionId: String(authRes["sessionId"]),
    profileKey: `chrome:${instanceId.slice(0, 8)}`,
    serverProof,
    maxHostFrameBytes: 900_000,
    chunkThresholdBytes: 786_432,
  };
  port.emitMessage(okFrame);
  for (const frame of behindOk) port.emitMessage(frame);
  await authenticatedPromise;
}

describe("nativePort: heartbeat, sleep-wake grace, LRU dedupe, budget margin, and handshake", () => {
  it("HeartbeatMonitor enforces 90s timeout and grants 15s grace on > 60s OS sleep-wake wall clock jump", () => {
    const start = 1_000_000;
    const hb = new HeartbeatMonitor(start);

    // Normal ticks stay alive
    expect(hb.checkLiveness(start + 2 * HEARTBEAT_INTERVAL_MS)).toBe(true);
    // 89 s without pong stays alive
    expect(hb.checkLiveness(start + HEARTBEAT_TIMEOUT_MS - 1_000)).toBe(true);
    // > 90 s without pong times out
    expect(hb.checkLiveness(start + HEARTBEAT_TIMEOUT_MS + 1_000)).toBe(false);

    // Sleep-wake jump > 60 s grants 15 s grace window instead of false disconnect
    const hbWake = new HeartbeatMonitor(start);
    const wakeAt = start + SLEEP_WAKE_JUMP_THRESHOLD_MS + 60_000; // 2 min sleep
    expect(hbWake.checkLiveness(wakeAt)).toBe(true);
    expect(hbWake.getGraceUntilWallMs()).toBe(wakeAt + SLEEP_WAKE_GRACE_MS);
    // Still alive inside 15 s grace window
    expect(hbWake.checkLiveness(wakeAt + SLEEP_WAKE_GRACE_MS - 1_000)).toBe(true);
    // Once grace window expires without pong, times out
    expect(hbWake.checkLiveness(wakeAt + SLEEP_WAKE_GRACE_MS + 1_000)).toBe(false);

    // Pong during grace resets liveness
    const hbRecover = new HeartbeatMonitor(start);
    expect(hbRecover.checkLiveness(wakeAt)).toBe(true);
    hbRecover.recordActivity(wakeAt + 5_000);
    expect(hbRecover.checkLiveness(wakeAt + 35_000)).toBe(true);
  });

  it("BoundedReqIdLru caps at 4,096 entries and evicts least-recently-used keys", () => {
    const lru = new BoundedReqIdLru(4_096);
    for (let i = 0; i < 4_096; i++) {
      expect(lru.markInFlight(`req_${i}`)).toBe(true);
    }
    expect(lru.size()).toBe(4_096);
    expect(lru.markInFlight("req_0")).toBe(false); // touched -> now MRU

    // Adding 4097th evicts req_1 (oldest), keeping req_0
    expect(lru.markInFlight("req_4096")).toBe(true);
    expect(lru.size()).toBe(4_096);
    expect(lru.get("req_1")).toBeUndefined();
    expect(lru.get("req_0")).toBeDefined();
  });

  it("computeEffectiveBudgetMs subtracts 1,000 ms safety margin", () => {
    expect(computeEffectiveBudgetMs(5_000)).toBe(4_000);
    expect(computeEffectiveBudgetMs(1_000)).toBe(0);
    expect(computeEffectiveBudgetMs(400)).toBe(0);
  });

  it("completes 4-step mutual HMAC handshake, dedupes reqId, enforces 1000ms budget margin, and handles backoff", async () => {
    const clock = new FakeClock();
    const storage = new MemoryStorage();
    const identityStore = new PersistentIdentityStore(storage);
    const ports: MockPort[] = [];

    const lifecycleSpy = vi.fn(async (_req, effectiveBudgetMs: number) => ({
      okBudget: effectiveBudgetMs,
    }));

    let resolveAuthenticated: () => void = () => {};
    const authenticatedPromise = new Promise<void>((resolve) => {
      resolveAuthenticated = resolve;
    });

    const mgr = new NativePortManager(
      {
        connectNative: (hostName) => {
          const p = new MockPort(hostName);
          ports.push(p);
          return p;
        },
        getExtensionId: () => VALID_EXT_ID,
        getExtensionVersion: () => "0.1.0",
        getUserAgent: () => "Mozilla/5.0 Chrome/125.0.0.0 Safari/537.36",
        identityStore,
        clock,
      },
      {
        onLifecycleReq: lifecycleSpy,
        onCdpCall: async () => ({}),
        getAttachedTabIds: () => [10],
        onAuthenticated: () => {
          resolveAuthenticated();
        },
      },
    );

    await mgr.connect();
    const port = ports[0];
    expect(port).toBeDefined();
    if (!port) return;

    await performMockHandshake(port, clock, authenticatedPromise);
    expect(mgr.isAuthenticated()).toBe(true);
    expect(mgr.getStatus()).toBe("on");
    expect((await identityStore.loadOrCreate()).pairKey).toBe(PAIR_KEY_B64);

    // 1. Budget <= 1000 ms fails immediately with timeout + nothingSent: true without calling handler
    port.emitMessage({
      v: 1,
      t: "lifecycle.req",
      reqId: "req_tight",
      deadlineMs: clock.wallNow() + 800,
      budgetMs: 800,
      op: "list_tabs",
    });
    await clock.advanceAsync(0);
    expect(lifecycleSpy).not.toHaveBeenCalled();
    const tightRes = port.sent[port.sent.length - 1];
    expect(tightRes).toMatchObject({
      t: "lifecycle.res",
      reqId: "req_tight",
      ok: false,
      error: { code: "timeout", nothingSent: true },
    });

    // 2. Valid request passes budgetMs - 1000 and duplicate reqId does not re-execute handler
    port.emitMessage({
      v: 1,
      t: "lifecycle.req",
      reqId: "req_dup_1",
      deadlineMs: clock.wallNow() + 5_000,
      budgetMs: 5_000,
      op: "list_tabs",
    });
    await clock.advanceAsync(0);
    expect(lifecycleSpy).toHaveBeenCalledTimes(1);
    expect(lifecycleSpy.mock.calls[0]?.[1]).toBe(4_000);

    // Replay same reqId -> handler still called once
    port.emitMessage({
      v: 1,
      t: "lifecycle.req",
      reqId: "req_dup_1",
      deadlineMs: clock.wallNow() + 5_000,
      budgetMs: 5_000,
      op: "list_tabs",
    });
    await clock.advanceAsync(0);
    expect(lifecycleSpy).toHaveBeenCalledTimes(1);

    // 3. Capped exponential backoff (1s -> 2s -> 4s -> 8s -> 16s -> 30s -> 30s)
    expect(mgr.getReconnectDelayMs()).toBe(RECONNECT_BASE_MS);
    port.emitDisconnect();
    expect(mgr.getReconnectDelayMs()).toBe(2_000);
    await clock.advanceAsync(1_000);
    expect(ports.length).toBe(2);
    ports[1]?.emitDisconnect();
    expect(mgr.getReconnectDelayMs()).toBe(4_000);
    await clock.advanceAsync(2_000);
    ports[2]?.emitDisconnect();
    expect(mgr.getReconnectDelayMs()).toBe(8_000);
    await clock.advanceAsync(4_000);
    ports[3]?.emitDisconnect();
    expect(mgr.getReconnectDelayMs()).toBe(16_000);
    await clock.advanceAsync(8_000);
    ports[4]?.emitDisconnect();
    expect(mgr.getReconnectDelayMs()).toBe(RECONNECT_MAX_MS);
    await clock.advanceAsync(16_000);
    ports[5]?.emitDisconnect();
    expect(mgr.getReconnectDelayMs()).toBe(RECONNECT_MAX_MS);
  });

  it("pairs with a host that reports itself running, answers its first request, and leaves an instance whose key was lost", async () => {
    const clock = new FakeClock();
    const identityStore = new PersistentIdentityStore(new MemoryStorage());
    const ports: MockPort[] = [];
    let authenticated: () => void = () => {};
    const whenAuthenticated = new Promise<void>((resolve) => (authenticated = resolve));
    const mgr = new NativePortManager(
      {
        connectNative: (name) => ports[ports.push(new MockPort(name)) - 1]!,
        getExtensionId: () => VALID_EXT_ID,
        getExtensionVersion: () => "0.1.0",
        getUserAgent: () => "Chrome/125.0.0.0",
        identityStore,
        clock,
      },
      { onLifecycleReq: async () => ({ tabs: [] }), onCdpCall: async () => ({}), getAttachedTabIds: () => [], onAuthenticated: () => authenticated() },
    );
    const connectedPort = async (index: number) => {
      const port = ports[index]!;
      await port.waitForSentCount(1);
      return port;
    };

    // An id the host paired, but whose key never arrived: the challenge offers no key, so another id is used.
    await mgr.connect();
    const lost = await connectedPort(0);
    const lostId = (await identityStore.loadOrCreate()).instanceId;
    lost.emitMessage({ v: PROTOCOL_VERSION, t: "auth.challenge", hostVersion: "0.2.0", epoch: "e1", serverNonce: "n".repeat(32), issuedAtMs: clock.wallNow(), expiresInMs: 10_000, negotiatedCapabilities: [] });
    await vi.waitFor(() => expect(lost.disconnected).toBe(true));
    expect(mgr.getLastError().code).toBe("invalid_proof");
    await clock.advanceAsync(RECONNECT_BASE_MS);

    const port = await connectedPort(1);
    port.emitMessage({ v: PROTOCOL_VERSION, t: "host_status", running: true });
    const request = { v: PROTOCOL_VERSION, t: "lifecycle.req", reqId: "first", deadlineMs: clock.wallNow() + 5_000, budgetMs: 5_000, op: "list_tabs" };
    await performMockHandshake(port, clock, whenAuthenticated, [request]);
    await port.waitForSentCount(3);
    expect(port.sent.map((frame) => (frame as { t: string }).t)).toEqual(["hello", "auth.response", "lifecycle.res"]);
    const paired = await identityStore.loadOrCreate();
    expect(paired.instanceId).not.toBe(lostId);
    expect(paired.pairKey).toBe(PAIR_KEY_B64);

    // A stored key is never given up.
    await identityStore.replaceUnpairedInstance();
    expect(await identityStore.loadOrCreate()).toEqual(paired);
  });

  it("handles replaced_by_newer_connection and extension_update_required without reconnect thrashing", async () => {
    const clock = new FakeClock();
    const storage = new MemoryStorage();
    const identityStore = new PersistentIdentityStore(storage);
    const ports: MockPort[] = [];

    const mgr = new NativePortManager(
      {
        connectNative: (hostName) => {
          const p = new MockPort(hostName);
          ports.push(p);
          return p;
        },
        getExtensionId: () => VALID_EXT_ID,
        getExtensionVersion: () => "0.1.0",
        getUserAgent: () => "Chrome/125.0.0.0",
        identityStore,
        clock,
      },
      {
        onLifecycleReq: async () => ({}),
        onCdpCall: async () => ({}),
        getAttachedTabIds: () => [],
      },
    );

    await mgr.connect();
    ports[0]?.emitMessage({
      v: 1,
      t: "auth.error",
      code: "extension_update_required",
      message: "extension too old",
    });
    await clock.advanceAsync(60_000);
    expect(mgr.getStatus()).toBe("error");
    expect(mgr.getLastError().code).toBe("extension_update_required");
    // Did not thrash reconnects
    expect(ports.length).toBe(1);
  });

  it("P0-1: does NOT persist bootstrapPairKey until auth.ok verifies serverProof (failed handshake leaves storage clean)", async () => {
    const clock = new FakeClock();
    const storage = new MemoryStorage();
    const identityStore = new PersistentIdentityStore(storage);
    const ports: MockPort[] = [];

    let resolveDisconnected: (reason: string) => void = () => {};
    const disconnectedPromise = new Promise<string>((resolve) => {
      resolveDisconnected = resolve;
    });

    const mgr = new NativePortManager(
      {
        connectNative: (hostName) => {
          const p = new MockPort(hostName);
          ports.push(p);
          return p;
        },
        getExtensionId: () => VALID_EXT_ID,
        getExtensionVersion: () => "0.1.0",
        getUserAgent: () => "Chrome/125.0.0.0",
        identityStore,
        clock,
      },
      {
        onLifecycleReq: async () => ({}),
        onCdpCall: async () => ({}),
        getAttachedTabIds: () => [],
        onDisconnected: (reason) => resolveDisconnected(reason),
      },
    );

    await mgr.connect();
    const port = ports[0];
    expect(port).toBeDefined();
    if (!port) return;
    await port.waitForSentCount(1);

    // Send challenge with bootstrapPairKey
    const badEpoch = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    port.emitMessage({
      v: PROTOCOL_VERSION,
      t: "auth.challenge",
      hostVersion: "0.2.0",
      epoch: badEpoch,
      serverNonce: "srv_nonce_0123456789abcdef012345",
      issuedAtMs: clock.wallNow(),
      expiresInMs: 10_000,
      negotiatedCapabilities: ["cdp_flat_session_125"],
      bootstrapPairKey: PAIR_KEY_B64,
    });
    await port.waitForSentCount(2);

    // BEFORE auth.ok: pairKey MUST NOT be persisted yet!
    const beforeOk = await identityStore.loadOrCreate();
    expect(beforeOk.pairKey).toBeNull();

    // Send auth.ok with invalid serverProof -> must fail and still NOT persist pairKey!
    const authRes = port.sent[1];
    const sessionId = isRecord(authRes) ? String(authRes["sessionId"]) : "";
    port.emitMessage({
      v: PROTOCOL_VERSION,
      t: "auth.ok",
      epoch: badEpoch,
      sessionId,
      profileKey: "chrome:00000000",
      serverProof: base64UrlEncode(new Uint8Array(32).fill(0)),
      maxHostFrameBytes: 900_000,
      chunkThresholdBytes: 786_432,
    });
    const discReason = await disconnectedPromise;

    expect(discReason).toBe("invalid_server_proof");
    expect(mgr.isAuthenticated()).toBe(false);
    expect(mgr.getLastError().code).toBe("invalid_proof");
    const afterFailedOk = await identityStore.loadOrCreate();
    expect(afterFailedOk.pairKey).toBeNull();
  });

  it("P1-1 & P2-2/P2-3: guards disconnect across handshake await, rejects pre-auth chunks & expired challenges, recovers on host_status, and times out hanging CDP calls", async () => {
    const clock = new FakeClock();
    const storage = new MemoryStorage();
    const identityStore = new PersistentIdentityStore(storage);
    const ports: MockPort[] = [];

    let resolveAuthenticated: () => void = () => {};
    let authenticatedPromise = new Promise<void>((resolve) => {
      resolveAuthenticated = resolve;
    });

    const mgr = new NativePortManager(
      {
        connectNative: (hostName) => {
          const p = new MockPort(hostName);
          ports.push(p);
          return p;
        },
        getExtensionId: () => VALID_EXT_ID,
        getExtensionVersion: () => "0.1.0",
        getUserAgent: () => "Chrome/125.0.0.0",
        identityStore,
        clock,
      },
      {
        onLifecycleReq: async () => ({}),
        onCdpCall: async () =>
          new Promise<unknown>(() => {
            // Never resolves -> tests budget timeout enforcement
          }),
        getAttachedTabIds: () => [],
        onAuthenticated: () => resolveAuthenticated(),
      },
    );

    // 0. Only a port that ends for want of a native host counts as an error; a host that quit is waited for
    for (const [message, code] of [
      ["Specified native messaging host not found.", "not_installed"],
      ["Access to the specified native messaging host is forbidden.", "host_forbidden"],
      ["Native host has exited.", null],
    ] as const) {
      await mgr.reconnectNow();
      vi.stubGlobal("chrome", { runtime: { lastError: { message } } });
      ports.at(-1)?.emitDisconnect();
      vi.unstubAllGlobals();
      expect([mgr.getStatus(), mgr.getLastError().code]).toEqual([code === null ? "connecting" : "error", code]);
    }

    // 1. Pre-auth chunk rejected fail-closed
    await mgr.reconnectNow();
    ports.at(-1)?.emitMessage({ v: 1, t: "chunk", id: "chk_preauth", seq: 0, total: 2, data: "{}" });
    await clock.advanceAsync(0);
    expect(mgr.getLastError().code).toBe("invalid_frame");

    // 2. Expired challenge rejected fail-closed
    await mgr.reconnectNow();
    const p2 = ports.at(-1)!;
    await p2.waitForSentCount(1);
    p2.emitMessage({
      v: PROTOCOL_VERSION,
      t: "auth.challenge",
      hostVersion: "0.2.0",
      epoch: "11223344556677889900aabbccddeeff",
      serverNonce: "srv_nonce_0123456789abcdef012345",
      issuedAtMs: clock.wallNow() - 15_000,
      expiresInMs: 10_000,
      negotiatedCapabilities: [],
      bootstrapPairKey: PAIR_KEY_B64,
    });
    await clock.advanceAsync(0);
    expect(mgr.getLastError().code).toBe("challenge_expired");

    // 3. Disconnect mid-auth.ok does NOT leave authenticated=true
    await mgr.reconnectNow();
    const p3 = ports.at(-1)!;
    await p3.waitForSentCount(1);
    const hello3 = p3.sent[0];
    if (!isRecord(hello3)) return;
    const epoch3 = "33333333333333333333333333333333";
    const srvNonce3 = "srv_nonce_3333333333333333333333";
    p3.emitMessage({
      v: PROTOCOL_VERSION,
      t: "auth.challenge",
      hostVersion: "0.2.0",
      epoch: epoch3,
      serverNonce: srvNonce3,
      issuedAtMs: clock.wallNow(),
      expiresInMs: 10_000,
      negotiatedCapabilities: [],
      bootstrapPairKey: PAIR_KEY_B64,
    });
    await p3.waitForSentCount(2);
    const res3 = p3.sent[1];
    const sid3 = isRecord(res3) ? String(res3["sessionId"]) : "";
    const srvProof3 = await deriveHmacTag(
      PAIR_KEY_BYTES,
      {
        extensionId: VALID_EXT_ID,
        instanceId: String(hello3["instanceId"]),
        clientNonce: String(hello3["clientNonce"]),
        serverNonce: srvNonce3,
        epoch: epoch3,
      },
      "server",
    );
    p3.emitMessage({
      v: PROTOCOL_VERSION,
      t: "auth.ok",
      epoch: epoch3,
      sessionId: sid3,
      profileKey: "chrome:33333333",
      serverProof: srvProof3,
      maxHostFrameBytes: 900_000,
      chunkThresholdBytes: 786_432,
    });
    // Disconnect immediately while verifyAuthOk() is awaiting crypto.subtle
    mgr.disconnect("abort_mid_handshake");
    await clock.advanceAsync(50);
    expect(mgr.isAuthenticated()).toBe(false);
    expect(mgr.getStatus()).toBe("off");

    // 4. Full auth + hanging non-screenshot cdp.call times out at effectiveBudgetMs + host_status recovery
    authenticatedPromise = new Promise<void>((resolve) => {
      resolveAuthenticated = resolve;
    });
    await mgr.reconnectNow();
    const p4 = ports.at(-1)!;
    await performMockHandshake(p4, clock, authenticatedPromise);
    expect(mgr.isAuthenticated()).toBe(true);

    const beforeCdpSent = p4.sent.length;
    p4.emitMessage({
      v: 1,
      t: "cdp.call",
      reqId: "req_hang_cdp",
      deadlineMs: clock.wallNow() + 3_000,
      budgetMs: 3_000,
      tabId: 10,
      method: "DOM.getDocument",
    });
    await clock.advanceAsync(2_050);
    expect(p4.sent.length).toBeGreaterThan(beforeCdpSent);
    expect(p4.sent[p4.sent.length - 1]).toMatchObject({
      t: "cdp.res",
      reqId: "req_hang_cdp",
      ok: false,
      error: { code: "timeout" },
    });

    // host_status running: false resets auth & stops heartbeat; running: true re-sends hello
    const sentBeforeHostDrop = p4.sent.length;
    p4.emitMessage({ v: 1, t: "host_status", running: false });
    await clock.advanceAsync(0);
    expect(mgr.isAuthenticated()).toBe(false);
    expect(mgr.getStatus()).toBe("connecting");
    p4.emitMessage({ v: 1, t: "host_status", running: true });
    await p4.waitForSentCount(sentBeforeHostDrop + 1);
    expect(p4.sent[sentBeforeHostDrop]).toMatchObject({ t: "hello" });
  });
});
