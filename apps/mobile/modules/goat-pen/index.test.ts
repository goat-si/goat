import { describe, expect, it, vi } from "vite-plus/test";

const mock = vi.hoisted(() => ({
  newIdentity: vi.fn().mockResolvedValue({ noiseKey: "A".repeat(43), noisePub: "A".repeat(43) }),
  openSocket: vi.fn().mockResolvedValue("socket"),
  pair: vi.fn().mockResolvedValue({}),
  noisePubFromKey: vi.fn(),
  signPubFromKey: vi.fn().mockResolvedValue("S".repeat(43)),
  sendText: vi.fn().mockResolvedValue(undefined),
  closeSocket: vi.fn().mockResolvedValue(undefined),
  cancelOpen: vi.fn().mockResolvedValue(undefined),
  fetchToSink: vi.fn().mockResolvedValue({ status: 200, headers: { "content-type": "application/octet-stream" }, contentType: "application/octet-stream", bytesWritten: 42 }),
  upload: vi.fn().mockResolvedValue({ status: 200, headers: { "content-type": "application/json" }, contentType: "application/json", body: "{\"ok\":true}" }),
  registerMediaProxyRoute: vi.fn().mockResolvedValue("http://127.0.0.1:43210/m/tok/rid/clip.mp4") as unknown as ((opts: unknown) => Promise<string>) | undefined,
  unregisterMediaProxyRoute: vi.fn().mockResolvedValue(undefined) as unknown as ((url: string) => Promise<void>) | undefined,
  evictPenTunnelSessions: vi.fn().mockResolvedValue(1) as unknown as (() => Promise<number>) | undefined,
  allowedRelays: vi.fn().mockResolvedValue(["wss://relay.example"]),
  peekAllowedRelays: undefined as (() => unknown) | undefined,
  forgetDirectAddrs: vi.fn().mockResolvedValue(undefined),
  clearDirectAddrs: vi.fn().mockResolvedValue(undefined),
  forgetDirectAddrsStoredBefore: vi.fn().mockResolvedValue(undefined) as unknown as ((nodeId: string, atMs: number) => Promise<void>) | undefined,
  subscribeAccountRoom: vi.fn().mockResolvedValue("room-1"),
  publishAccountRoomPresence: vi.fn().mockResolvedValue(undefined),
  updateAccountRoomNetworkState: vi.fn().mockResolvedValue(undefined),
  accountRoomSnapshot: vi.fn().mockResolvedValue(JSON.stringify({ accountId: "acct_1", nodes: [{ nodeId: "n1", online: true, lastSeenMs: 123 }] })),
  stopAccountRoom: vi.fn().mockResolvedValue(undefined),
  registerPushDevice: vi.fn().mockResolvedValue({ deviceId: "dev-1", statusCode: 201, registered: true, registeredAtMs: 1700000000000 }),
  unregisterPushDevice: vi.fn().mockResolvedValue(undefined),
  encodeSilentBadgeSync: vi.fn().mockResolvedValue('{"accountId":"acct_1","unreadCount":2,"needsYouCount":1,"seq":5,"sentAtMs":1700000000000,"silent":true}'),
  decodeSilentBadgeSync: vi.fn().mockResolvedValue({ accountId: "acct_1", unreadCount: 2, needsYouCount: 1, totalCount: 3, seq: 5, sentAtMs: 1700000000000, silent: true }),
  createSleepIngress: vi.fn().mockResolvedValue({ handleId: "sleep-1", publicKey: "A".repeat(87), privateKey: "A".repeat(43) }),
  restoreSleepIngress: vi.fn().mockResolvedValue({ handleId: "sleep-2", publicKey: "A".repeat(87) }),
  addSleepIngressTrustedSender: vi.fn().mockResolvedValue(undefined),
  setSleepIngressRequireAuth: vi.fn().mockResolvedValue(undefined),
  enqueueSleepIngressEnvelope: vi.fn().mockResolvedValue(undefined),
  openSleepIngressEnvelope: vi.fn().mockResolvedValue("aGVsbG8"),
  drainSleepIngress: vi.fn().mockResolvedValue(JSON.stringify({ items: ["aGVsbG8"], rejectedCount: 1, lastError: "bad tag" })),
  pullSleepIngressFromRelay: vi.fn().mockResolvedValue(JSON.stringify({
    items: [{ id: "env_1", payload: "aGVsbG8", senderPub: "S".repeat(43), envelopeDigest: "D".repeat(43) }],
    rejectedIds: ["env_bad"],
    rejectedCount: 1,
    lastError: "untrusted sender",
    nextCursor: "cur_2",
    hasMore: true,
    ackedCount: 0,
    ackError: "",
  })),
  ackSleepIngressRelay: vi.fn().mockRejectedValue(new Error("unbound sleep ingress ACK is unsupported; use queue-bound ACK v2")),
  ackSleepIngressRelayV2: vi.fn().mockResolvedValue(undefined),
  sleepIngressAckVersion: vi.fn().mockResolvedValue(2),
  exportSleepIngressState: vi.fn().mockResolvedValue("c3RhdGU"),
  setSleepIngressLeaseDuration: vi.fn().mockResolvedValue(undefined),
  releaseSleepIngressLease: vi.fn().mockResolvedValue(undefined),
  postSealedSleepEnvelope: vi.fn().mockResolvedValue(JSON.stringify({ envelopeId: "env_1", statusCode: 201, queuedAtMs: 1700000000000 })),
  sealSleepEnvelope: vi.fn().mockResolvedValue("c2VhbGVk"),
  sealSleepEnvelopeSigned: vi.fn().mockResolvedValue("c2lnbmVk"),
  stopSleepIngress: vi.fn().mockResolvedValue(undefined),
  getApprovalSigningKeyStatus: vi.fn().mockResolvedValue({
    provisioned: true,
    signPub: "S".repeat(43),
    biometricAvailable: true,
    biometricProtection: "ios_keychain_biometry",
  }),
  provisionApprovalSigningKey: vi.fn().mockResolvedValue({
    signPub: "S".repeat(43),
    biometricProtection: "ios_keychain_biometry",
  }),
  signApprovalTranscript: vi.fn().mockResolvedValue({
    signature: "G".repeat(86),
    signPub: "S".repeat(43),
    biometricProtection: "ios_keychain_biometry",
  }),
  resetApprovalSigningKey: vi.fn().mockResolvedValue(undefined),
  penOwnerGeneration: vi.fn().mockResolvedValue(4) as unknown as ((owner: string) => Promise<number>) | undefined,
  commitPenOwnerRetirement: vi.fn().mockResolvedValue(5) as unknown as ((owner: string) => Promise<number>) | undefined,
  sweepPenOwner: vi.fn().mockResolvedValue(2) as unknown as ((owner: string, belowGen: number) => Promise<number>) | undefined,
  listeners: new Map<string, (event: unknown) => void>(),
  // GoatPenRs (the Rust client core): its heartbeat listeners.
  rsListeners: new Map<string, (event: unknown) => void>(),
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: (name: string) => name === "GoatPenRs" ? {
  addListener: (event: string, listener: (value: unknown) => void) => { mock.rsListeners.set(event, listener); return { remove() { mock.rsListeners.delete(event); } }; },
} : null, requireNativeModule: () => {
  const proxy = {
    addListener: (name: string, listener: (event: unknown) => void) => { mock.listeners.set(name, listener); return { remove() { mock.listeners.delete(name); } }; },
  };
  return new Proxy(proxy, {
    get(target, prop) {
      if (prop in target) return (target as Record<PropertyKey, unknown>)[prop];
      return (mock as Record<PropertyKey, unknown>)[prop];
    },
  });
} }));
import {
  BACKPRESSURE_CHUNK_BYTES,
  ERR_PEN_OVER_CAP,
  ERR_PEN_REFUSED,
  MAX_ACTIVE_SOCKETS,
  MAX_PAIRING_SOCKETS,
  MAX_QUEUED_CHARS,
  PEN_CLOSE_CODE_NOT_ADMITTED,
  PEN_CLOSE_CODE_OFFLINE,
  PEN_CLOSE_CODE_OVER_CAP,
  accountRoomSnapshot,
  ackSleepIngressRelay,
  activePairingSocketCount,
  activeSocketCount,
  addSleepIngressTrustedSender,
  allowedRelays,
  cancelOpen,
  clearDirectAddrs,
  closeSocket,
  closedSocketHistorySize,
  createSleepIngress,
  decodeSilentBadgeSync,
  drainSleepIngress,
  encodeSilentBadgeSync,
  enqueueSleepIngressEnvelope,
  evictPenTunnelSessions,
  exportSleepIngressState,
  fetchToSink,
  forgetDirectAddrs,
  forgetDirectAddrsStoredBefore,
  getApprovalSigningKeyStatus,
  getPenErrorCloseCode,
  getSocketBackpressure,
  lanDiscoveryStatus,
  addLanCandidateListener,
  addBackgroundQuiesceListener,
  isMachineSocketCapEnforced,
  isMediaProxyAvailable,
  isPenOverCapError,
  isPenRefusedError,
  newIdentity,
  noisePubFromKey,
  onAccountRoomError,
  onAccountRoomPresence,
  onAccountRoomState,
  onSocketClose,
  onSocketMessage,
  onTransportActivity,
  openSleepIngressEnvelope,
  openSocket,
  pair,
  commitPenOwnerRetirement,
  penOwnerApisAvailable,
  penOwnerGeneration,
  sweepPenOwner,
  postSealedSleepEnvelope,
  provisionApprovalSigningKey,
  publishAccountRoomPresence,
  pullSleepIngressFromRelay,
  registerMediaProxyRoute,
  registerPushDevice,
  releaseSleepIngressLease,
  resetApprovalSigningKey,
  restoreSleepIngress,
  restoreSleepIngressState,
  sealSleepEnvelope,
  sealSleepEnvelopeSigned,
  sendText,
  setEnforceMachineSocketCap,
  setSleepIngressRequireAuth,
  setSleepIngressLeaseDuration,
  signApprovalTranscript,
  signPubFromKey,
  stopAccountRoom,
  stopSleepIngress,
  sleepIngressAckVersion,
  subscribeAccountRoom,
  unregisterMediaProxyRoute,
  unregisterPushDevice,
  updateAccountRoomNetworkState,
  updateActiveAccountRoomsNetworkState,
  upload,
} from "./index";
const KEY32 = "A".repeat(43);
// 65 bytes -> ceil(65 * 8 / 6) = 87 base64url chars; 65 % 3 === 2 so last char low 2 bits must be 0 ('A' === 0).
const KEY65 = "A".repeat(87);
const options = { noiseKey: KEY32, nodeId: "node", noisePub: KEY32, relays: ["wss://relay"], service: "goat2", path: "/ws", timeoutMs: 1000, requestId: "r1" };
describe("Pen native wrapper", () => {
  it("hands each socket only its own Rust client core heartbeat and drops one that names no socket (P12-9)", () => {
    const a: unknown[] = [];
    const b: unknown[] = [];
    const subA = onTransportActivity("sock-a", (event) => a.push(event));
    const subB = onTransportActivity("sock-b", (event) => b.push(event));
    const emit = mock.rsListeners.get("onTransportActivity");
    expect(emit).toBeTypeOf("function");
    emit!({ socketId: "sock-a", sequence: 1, frames: 40, bytes: 4000 });
    emit!({ sequence: 2, frames: 1, bytes: 1 });
    emit!({ socketId: "", sequence: 3, frames: 1, bytes: 1 });
    emit!({ socketId: 7, sequence: 4, frames: 1, bytes: 1 });
    emit!(null);
    emit!({ socketId: "sock-c", sequence: 5, frames: 1, bytes: 1 });
    emit!({ socketId: "sock-a", sequence: 6, frames: "x", bytes: -1 });
    expect(a).toEqual([
      { socketId: "sock-a", sequence: 1, frames: 40, bytes: 4000 },
      { socketId: "sock-a", sequence: 6, frames: 0, bytes: 0 },
    ]);
    expect(b).toEqual([]);
    subA.remove();
    emit!({ socketId: "sock-a", sequence: 7, frames: 1, bytes: 1 });
    expect(a).toHaveLength(2);
    subB.remove();
  });
  it("returns the compiled native relay allowlist", async () => {
    await expect(allowedRelays()).resolves.toEqual(["wss://relay.example"]);
    expect(mock.allowedRelays).toHaveBeenCalled();
  });
  it("copies a warm list in native channel order without submitting to the Expo queue", async () => {
    const list = ["https://b.example", "https://a.example"];
    mock.peekAllowedRelays = () => list;
    mock.allowedRelays.mockClear();
    try {
      const ready = await allowedRelays();
      expect(ready).toEqual(list);
      expect(ready).not.toBe(list);
      expect(mock.allowedRelays).not.toHaveBeenCalled();
    } finally {
      mock.peekAllowedRelays = undefined;
    }
  });
  it("retains authoritative empty and failure results when the peek cannot be used", async () => {
    try {
      for (const value of [null, [], "bad", [" "], ["a\nb"], ["https://a.example", null]]) {
        mock.peekAllowedRelays = () => value;
        mock.allowedRelays.mockResolvedValueOnce([]);
        await expect(allowedRelays()).resolves.toEqual([]);
      }
      mock.peekAllowedRelays = () => { throw new Error("peek"); };
      mock.allowedRelays.mockRejectedValueOnce(new Error("authoritative"));
      await expect(allowedRelays()).rejects.toThrow("authoritative");
    } finally {
      mock.peekAllowedRelays = undefined;
    }
  });
  it("forgets a node's direct addresses on unpair and clears them all", async () => {
    await expect(forgetDirectAddrs("node-1")).resolves.toBeUndefined();
    expect(mock.forgetDirectAddrs).toHaveBeenCalledWith("node-1");
    expect(() => forgetDirectAddrs("")).toThrow(TypeError);
    await expect(clearDirectAddrs()).resolves.toBeUndefined();
    expect(mock.clearDirectAddrs).toHaveBeenCalled();
  });
  it("forgets what a node told this phone up to a time, and nothing on an older native build", async () => {
    await expect(forgetDirectAddrsStoredBefore("node-1", 1_700_000_000_000)).resolves.toBeUndefined();
    expect(mock.forgetDirectAddrsStoredBefore).toHaveBeenCalledWith("node-1", 1_700_000_000_000);
    expect(() => forgetDirectAddrsStoredBefore("node-1", Number.NaN)).toThrow(TypeError);
    expect(() => forgetDirectAddrsStoredBefore("", 1)).toThrow(TypeError);
    const fenced = mock.forgetDirectAddrsStoredBefore;
    mock.forgetDirectAddrsStoredBefore = undefined;
    mock.forgetDirectAddrs.mockClear();
    try {
      await expect(forgetDirectAddrsStoredBefore("node-2", 5)).rejects.toThrow(/no fenced/);
      expect(mock.forgetDirectAddrs).not.toHaveBeenCalled();
    } finally {
      mock.forgetDirectAddrsStoredBefore = fenced;
    }
  });
  it("tags a request with a whole owner only on a native build with all three owner calls", async () => {
    const fetchOptions = { ...options, path: "/api/x", sinkPath: "/tmp/sink" };
    expect(penOwnerApisAvailable()).toBe(true);
    await expect(penOwnerGeneration("goat.mobile.cloud.noiseKey.v1")).resolves.toBe(4);
    await expect(commitPenOwnerRetirement("goat.mobile.cloud.noiseKey.v1")).resolves.toBe(5);
    await expect(sweepPenOwner("goat.mobile.cloud.noiseKey.v1", 5)).resolves.toBe(2);
    await expect(penOwnerGeneration("bad name")).rejects.toThrow(TypeError);
    await expect(sweepPenOwner("goat.mobile.cloud.noiseKey.v1", 0)).rejects.toThrow(TypeError);
    expect(() => fetchToSink({ ...fetchOptions, requestId: "o1", owner: "goat.mobile.cloud.noiseKey.v1" })).toThrow(/go together/);
    expect(() => upload({ ...options, path: "/api/x", requestId: "o2", ownerGen: 4 })).toThrow(/go together/);
    expect(() => registerMediaProxyRoute({ ...options, path: "/api/x.mp4", owner: "x", ownerGen: 0 })).toThrow(/go together/);
    await fetchToSink({ ...fetchOptions, requestId: "o3", owner: "goat.mobile.cloud.noiseKey.v1", ownerGen: 4 });
    expect(mock.fetchToSink).toHaveBeenLastCalledWith(expect.objectContaining({ owner: "goat.mobile.cloud.noiseKey.v1", ownerGen: 4 }));

    const sweep = mock.sweepPenOwner;
    mock.sweepPenOwner = undefined;
    try {
      expect(penOwnerApisAvailable()).toBe(false);
      await expect(commitPenOwnerRetirement("goat.mobile.cloud.noiseKey.v1")).rejects.toThrow(/no owner generations/);
      expect(() => fetchToSink({ ...fetchOptions, requestId: "o4", owner: "goat.mobile.cloud.noiseKey.v1", ownerGen: 4 })).toThrow(/cannot tag/);
    } finally {
      mock.sweepPenOwner = sweep;
    }
  });
  it("returns the native Noise identity and derives public keys", async () => {
    mock.noisePubFromKey.mockResolvedValueOnce("pub");
    await expect(newIdentity()).resolves.toEqual({ noiseKey: KEY32, noisePub: KEY32 });
    await expect(noisePubFromKey(KEY32)).resolves.toBe("pub");
    await expect(signPubFromKey(KEY32)).resolves.toBe("S".repeat(43));
    expect(mock.noisePubFromKey).toHaveBeenCalledWith(KEY32);
    expect(mock.signPubFromKey).toHaveBeenCalledWith(KEY32);
  });
  it("checks canonical base64url keys and invite length", () => {
    expect(() => noisePubFromKey("bad=" )).toThrow();
    expect(() => noisePubFromKey("A".repeat(42) + "B")).toThrow();
    expect(() => pair({ ...options, inviteSecret: "x" })).toThrow();
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).not.toThrow();
  });
  it("checks relays and timeout bounds", async () => {
    expect(() => openSocket({ ...options, relays: [] })).toThrow();
    expect(() => openSocket({ ...options, relays: ["a\nb"] })).toThrow();
    for (const timeoutMs of [0, 120001, 1.5]) expect(() => openSocket({ ...options, timeoutMs })).toThrow();
    const id = await openSocket(options);
    await closeSocket(id, 1000, "");
  });
  it("lets direct addresses stand in for relays (pairing QR v2 without a relay) and checks them like relays", async () => {
    const direct = ["100.101.1.2:47021", "[fd7a:115c:a1e0::9]:47021"];
    const id = await openSocket({ ...options, relays: [], direct });
    await closeSocket(id, 1000, "");
    expect(mock.openSocket).toHaveBeenLastCalledWith(expect.objectContaining({ relays: [], direct }));
    expect(() => openSocket({ ...options, relays: [], direct: [] })).toThrow("at least one relay or direct address is required");
    expect(() => openSocket({ ...options, direct: ["a\nb"] })).toThrow();
    expect(() => openSocket({ ...options, direct: [""] })).toThrow();
    expect(() => openSocket({ ...options, direct: new Array<string>(17).fill("10.0.0.1:1") })).toThrow();
    expect(() => pair({ ...options, relays: [], direct, inviteSecret: "A".repeat(43) })).not.toThrow();
  });
  it("rejects duplicate in-flight request ids across opens and permits reuse after settlement", async () => {
    let resolve!: (value: string) => void;
    mock.openSocket.mockReturnValueOnce(new Promise<string>((done) => { resolve = done; }));
    const pending = openSocket(options);
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).toThrow(/requestId/);
    await cancelOpen(options.requestId);
    expect(mock.cancelOpen).toHaveBeenCalledWith(options.requestId);
    resolve("socket"); const first = await pending;
    await closeSocket(first, 1000, "");
    mock.openSocket.mockResolvedValueOnce("again");
    const second = await openSocket(options);
    expect(second).toBe("again");
    await closeSocket(second, 1000, "");
    expect(() => openSocket({ ...options, requestId: "" })).toThrow(/requestId/);
  });
  it("enforces MAX_ACTIVE_SOCKETS = 2 when hybrid socket cap is enabled while granting pairing an independent slot", async () => {
    expect(MAX_ACTIVE_SOCKETS).toBe(2);
    expect(MAX_PAIRING_SOCKETS).toBe(1);
    expect(isMachineSocketCapEnforced()).toBe(false);
    setEnforceMachineSocketCap(true);
    try {
      mock.openSocket
        .mockResolvedValueOnce("sock-1")
        .mockResolvedValueOnce("sock-2")
        .mockResolvedValueOnce("pair-1")
        .mockResolvedValueOnce("sock-3");
      const s1 = await openSocket({ ...options, requestId: "cap-1" });
      const s2 = await openSocket({ ...options, requestId: "cap-2" });
      expect(activeSocketCount()).toBe(2);
      expect(() => openSocket({ ...options, requestId: "cap-3" })).toThrow(RangeError);

      // Pairing uses its own independent slot and succeeds even with 2 active machine sockets.
      const p1 = await openSocket({ ...options, requestId: "pair-req-1", purpose: "pairing" });
      expect(p1).toBe("pair-1");
      expect(activeSocketCount()).toBe(2);
      expect(activePairingSocketCount()).toBe(1);
      expect(() => openSocket({ ...options, requestId: "pair-req-2", purpose: "pairing" })).toThrow(RangeError);
      await closeSocket(p1, 1000, "");
      expect(activePairingSocketCount()).toBe(0);

      await closeSocket(s2, 1000, "");
      expect(activeSocketCount()).toBe(1);
      const s3 = await openSocket({ ...options, requestId: "cap-3" });
      expect(s3).toBe("sock-3");
      expect(activeSocketCount()).toBe(2);
      await closeSocket(s1, 1000, "");
      await closeSocket(s3, 1000, "");
      expect(activeSocketCount()).toBe(0);
    } finally {
      setEnforceMachineSocketCap(false);
    }
  });
  it("lets one racer socket stand beside a full machine pool (cap + 1) and refuses a fourth", async () => {
    setEnforceMachineSocketCap(true);
    try {
      mock.openSocket
        .mockResolvedValueOnce("home-1")
        .mockResolvedValueOnce("direct-1")
        .mockResolvedValueOnce("racer-1")
        .mockResolvedValueOnce("racer-2");
      const home = await openSocket({ ...options, requestId: "race-1" });
      const direct = await openSocket({ ...options, requestId: "race-2" });
      expect(() => openSocket({ ...options, requestId: "race-plain" })).toThrow(RangeError);
      const racer = await openSocket({ ...options, requestId: "race-3", racer: true });
      expect(racer).toBe("racer-1");
      expect(activeSocketCount()).toBe(MAX_ACTIVE_SOCKETS + 1);
      expect(mock.openSocket).toHaveBeenLastCalledWith(expect.not.objectContaining({ racer: true }));
      // A fourth socket, racer or not, is refused: cap + 1 is the hard bound.
      expect(() => openSocket({ ...options, requestId: "race-4", racer: true })).toThrow(RangeError);
      expect(() => openSocket({ ...options, requestId: "race-5" })).toThrow(RangeError);
      // The old socket closes: the racer keeps its place and the extra slot is free for the next race.
      await closeSocket(home, 1000, "");
      expect(activeSocketCount()).toBe(MAX_ACTIVE_SOCKETS);
      expect(() => openSocket({ ...options, requestId: "race-6" })).toThrow(RangeError);
      const next = await openSocket({ ...options, requestId: "race-7", racer: true });
      expect(next).toBe("racer-2");
      for (const id of [direct, racer, next]) await closeSocket(id, 1000, "");
      expect(activeSocketCount()).toBe(0);
    } finally {
      setEnforceMachineSocketCap(false);
    }
  });
  it("allows 3+ machine sockets when hybrid socket cap switch is off by default", async () => {
    expect(isMachineSocketCapEnforced()).toBe(false);
    mock.openSocket
      .mockResolvedValueOnce("multi-1")
      .mockResolvedValueOnce("multi-2")
      .mockResolvedValueOnce("multi-3");
    const s1 = await openSocket({ ...options, requestId: "multi-req-1" });
    const s2 = await openSocket({ ...options, requestId: "multi-req-2" });
    const s3 = await openSocket({ ...options, requestId: "multi-req-3" });
    expect(activeSocketCount()).toBe(3);
    await closeSocket(s1, 1000, "");
    await closeSocket(s2, 1000, "");
    await closeSocket(s3, 1000, "");
    expect(activeSocketCount()).toBe(0);
  });
  it("counts UTF-8 bytes (not UTF-16 code units) for the 8 MiB sendText and receive queue caps", async () => {
    // 3-byte UTF-8 character '한' x (MAX_QUEUED_CHARS / 2) is 12 MiB UTF-8 despite 4M chars < 8M.
    const multibyte = "한".repeat(Math.floor(MAX_QUEUED_CHARS / 2));
    await expect(sendText("utf8-out", multibyte)).rejects.toThrow(RangeError);

    const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({ socketId: "utf8-in", text: multibyte });
    const sub = onSocketClose("utf8-in", close);
    await Promise.resolve();
    await Promise.resolve();
    expect(mock.closeSocket).toHaveBeenCalledWith("utf8-in", 1009, "receive queue exceeded");
    expect(close).toHaveBeenCalledTimes(1);
    sub.remove();
  });
  it("closes and reports overflow once at 8 MiB maxQueuedChars, even when the native close follows", async () => {
    expect(MAX_QUEUED_CHARS).toBe(8 * 1024 * 1024);
    expect(BACKPRESSURE_CHUNK_BYTES).toBe(64 * 1024);
    const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "overflow", text: "x".repeat(MAX_QUEUED_CHARS + 1)});
    const subscription = onSocketClose("overflow", close);
    await Promise.resolve(); await Promise.resolve();
    expect(mock.closeSocket).toHaveBeenCalledWith("overflow", 1009, "receive queue exceeded");
    mock.listeners.get("onSocketClose")!({socketId: "overflow", code: 1009, reason: "receive queue exceeded", clean: true});
    expect(close).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledWith(expect.objectContaining({clean: false, error: "socket message queue exceeded limit"}));
    subscription.remove();
  });
  it("applies 64 KiB outbound chunk backpressure and rejects writes exceeding 8 MiB", async () => {
    let releaseFirst!: () => void;
    mock.sendText.mockImplementationOnce(() => new Promise<void>((done) => { releaseFirst = done; }));
    const chunk = "a".repeat(BACKPRESSURE_CHUNK_BYTES);
    const first = sendText("bp-sock", chunk);
    expect(getSocketBackpressure("bp-sock")).toMatchObject({
      queuedChars: BACKPRESSURE_CHUNK_BYTES,
      highWaterChars: BACKPRESSURE_CHUNK_BYTES,
      maxQueuedChars: MAX_QUEUED_CHARS,
      pressured: true,
    });
    await expect(sendText("bp-sock", "b".repeat(MAX_QUEUED_CHARS))).rejects.toThrow(RangeError);
    releaseFirst();
    await first;
    expect(getSocketBackpressure("bp-sock").pressured).toBe(false);
  });
  it("routes messages by socket id and delivers one close per socket", () => {
    const message = vi.fn(); const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "early"});
    const a = onSocketMessage("one", message); const b = onSocketClose("one", close);
    mock.listeners.get("onSocketMessage")!({socketId: "two", text: "ignore"});
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "hello"});
    mock.listeners.get("onSocketClose")!({socketId: "two", code: 1000, reason: "", clean: true});
    mock.listeners.get("onSocketClose")!({socketId: "one", code: 1000, reason: "", clean: true});
    mock.listeners.get("onSocketClose")!({socketId: "one", code: 1006, reason: "", clean: false});
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "after close"});
    expect(message.mock.calls.map(([event]) => event.text)).toEqual(["early", "hello"]);
    expect(close).toHaveBeenCalledTimes(1); expect(close).toHaveBeenCalledWith(expect.objectContaining({code: 1000}));
    a.remove(); b.remove();
  });
  it("reads LAN discovery's status for a node and reports resolved candidates, and is inert without them", async () => {
    const nativeMock = mock as unknown as Record<string, unknown>;
    expect(await lanDiscoveryStatus("node-a")).toBeNull();
    const inert = vi.fn();
    addLanCandidateListener(inert).remove();
    expect(mock.listeners.has("onLanCandidateResolved")).toBe(false);
    nativeMock.lanDiscoveryStatus = vi.fn(async () => ({ permission: "denied", browsing: true, advertised: false, resolved: false, lastResult: "bogus" }));
    try {
      expect(await lanDiscoveryStatus("node-a")).toEqual({ permission: "denied", browsing: true, advertised: false, resolved: false, lastResult: "" });
      const seen = vi.fn();
      const subscription = addLanCandidateListener(seen);
      mock.listeners.get("onLanCandidateResolved")!({ nodeId: "node-a" });
      mock.listeners.get("onLanCandidateResolved")!({ nodeId: "" });
      expect(seen.mock.calls).toEqual([[{ nodeId: "node-a" }]]);
      subscription.remove();
      await expect(lanDiscoveryStatus("")).rejects.toThrow(TypeError);
    } finally {
      delete nativeMock.lanDiscoveryStatus;
    }
  });
  it("reports native background marks with a valid elapsed time", () => {
    const seen = vi.fn();
    const subscription = addBackgroundQuiesceListener(seen);
    const deliver = mock.listeners.get("onBackgroundQuiesce")!;
    deliver({ elapsedMs: 10_000 });
    deliver({ elapsedMs: -1 });
    deliver({ elapsedMs: "30000" });
    deliver(null);
    deliver({ elapsedMs: 30_000 });
    expect(seen.mock.calls).toEqual([[{ elapsedMs: 10_000 }], [{ elapsedMs: 30_000 }]]);
    subscription.remove();
    expect(mock.listeners.has("onBackgroundQuiesce")).toBe(false);
  });
  it("drops what it queued for a socket the app closed before listening (a race loser, a pairing probe)", () => {
    const deliver = mock.listeners.get("onSocketMessage")!;
    deliver({ socketId: "app-closed", text: "early" });
    expect(getSocketBackpressure("app-closed").queuedChars).toBeGreaterThan(0);
    void closeSocket("app-closed", 1000, "");
    // As a browser WebSocket after close(): the queued messages are gone, and later ones are not queued.
    expect(getSocketBackpressure("app-closed").queuedChars).toBe(0);
    deliver({ socketId: "app-closed", text: "late" });
    expect(getSocketBackpressure("app-closed").queuedChars).toBe(0);
    // The native close is not held for a listener that will never attach.
    mock.listeners.get("onSocketClose")!({ socketId: "app-closed", code: 1000, reason: "", clean: true });
    const late = vi.fn();
    const subscription = onSocketClose("app-closed", late);
    expect(late).not.toHaveBeenCalled();
    subscription.remove();
  });
  it("still reports the close to a socket that listens when the app closes it", () => {
    const message = vi.fn();
    const close = vi.fn();
    const a = onSocketMessage("listening-close", message);
    const b = onSocketClose("listening-close", close);
    void closeSocket("listening-close", 1000, "");
    mock.listeners.get("onSocketMessage")!({ socketId: "listening-close", text: "after close()" });
    mock.listeners.get("onSocketClose")!({ socketId: "listening-close", code: 1000, reason: "", clean: true });
    expect(message).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledWith(expect.objectContaining({ code: 1000 }));
    a.remove(); b.remove();
  });
  it("holds a close until the messages queued before it reach a listener", () => {
    const order: string[] = [];
    const b = onSocketClose("three", () => order.push("close"));
    mock.listeners.get("onSocketMessage")!({socketId: "three", text: "m1"});
    mock.listeners.get("onSocketMessage")!({socketId: "three", text: "m2"});
    mock.listeners.get("onSocketClose")!({socketId: "three", code: 1000, reason: "", clean: true});
    expect(order).toEqual([]);
    const a = onSocketMessage("three", (event) => order.push(event.text));
    expect(order).toEqual(["m1", "m2", "close"]);
    a.remove(); b.remove();
  });
  it("validates close codes and reasons like WebSocket.close", () => {
    for (const code of [999, 1001, 1005, 1006, 1015, 2999, 5000, 1000.5]) expect(() => closeSocket("s", code, "")).toThrow(RangeError);
    expect(() => closeSocket("s", 1000, "é".repeat(62))).toThrow(RangeError);
    expect(() => closeSocket("s", 4000, "é".repeat(61) + "a")).not.toThrow();
    expect(() => closeSocket("s", 3000, "")).not.toThrow();
  });
  it("validates fetchToSink options and forwards sanitized requests to native", async () => {
    const fetchResult = await fetchToSink({
      ...options,
      requestId: "fetch-1",
      path: "/api/assets/tok/photo.png?v=1",
      sinkPath: "/cache/photo.png",
      headers: { Accept: "image/png" },
      maxBytes: 1024 * 1024,
    });
    expect(fetchResult).toEqual({
      status: 200,
      headers: { "content-type": "application/octet-stream" },
      contentType: "application/octet-stream",
      bytesWritten: 42,
    });
    expect(mock.fetchToSink).toHaveBeenCalledWith(
      expect.objectContaining({
        method: "GET",
        path: "/api/assets/tok/photo.png?v=1",
        sinkPath: "/cache/photo.png",
        headers: { Accept: "image/png" },
        maxBytes: 1024 * 1024,
      }),
    );

    expect(() => fetchToSink({ ...options, requestId: "f-bad-1", path: "//evil/x", sinkPath: "/tmp/a" })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-2", path: "/ok\r\nX: 1", sinkPath: "/tmp/a" })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-3", path: "/ok", sinkPath: "" })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-4", path: "/ok", sinkPath: "/tmp/a", maxBytes: 0 })).toThrow(RangeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-5", path: "/ok", sinkPath: "/tmp/a", headers: { Host: "spoof" } })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-5b", path: "/ok", sinkPath: "/tmp/a", headers: { Origin: "https://evil.example" } })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-5c", path: "/ok", sinkPath: "/tmp/a", headers: { Cookie: "sid=1" } })).toThrow(TypeError);
    expect(() => fetchToSink({ ...options, requestId: "f-bad-6", path: "/ok", sinkPath: "/tmp/a", headers: { "X-Ok": "a\nb" } })).toThrow(TypeError);
  });
  it("validates upload options, rejects conflicting payload sources, and tracks in-flight requestId", async () => {
    const uploadResult = await upload({
      ...options,
      requestId: "upload-1",
      method: "POST",
      path: "/api/attachments/upload",
      sourcePath: "/cache/file.pdf",
      headers: { "Content-Type": "application/pdf" },
    });
    expect(uploadResult.status).toBe(200);
    expect(mock.upload).toHaveBeenCalledWith(
      expect.objectContaining({
        method: "POST",
        path: "/api/attachments/upload",
        sourcePath: "/cache/file.pdf",
        headers: { "Content-Type": "application/pdf" },
      }),
    );

    expect(() => upload({ ...options, requestId: "u-bad-1", path: "relative", bodyText: "hi" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-2", path: "/ok", sourcePath: "/a", bodyText: "hi" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-3", path: "/ok", sourcePath: "/a\0b" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-4", path: "/ok", headers: { "Transfer-Encoding": "chunked" }, bodyText: "hi" })).toThrow(TypeError);
    expect(() => upload({ ...options, requestId: "u-bad-5", path: "/ok", headers: { "Bad Name": "v" }, bodyText: "hi" })).toThrow(TypeError);

    let resolveUpload!: (value: { status: number; headers: Record<string, string>; contentType: string; body: string }) => void;
    mock.upload.mockReturnValueOnce(new Promise((done) => { resolveUpload = done; }));
    const inFlightUpload = upload({ ...options, requestId: "dup-http", path: "/api/voice/transcribe", bodyText: "{}" });
    expect(() => fetchToSink({ ...options, requestId: "dup-http", path: "/api/assets/1", sinkPath: "/tmp/a" })).toThrow(/requestId/);
    resolveUpload({ status: 200, headers: {}, contentType: "application/json", body: "{}" });
    await inFlightUpload;
  });

  it("preserves strict FIFO sendText ordering when frames arrive while an initial small fast-path send is still in flight", async () => {
    const started: string[] = [];
    const completed: string[] = [];
    const releases = new Map<string, () => void>();
    mock.sendText.mockImplementation((_id: string, text: string) => {
      started.push(text);
      return new Promise<void>((resolve) => {
        releases.set(text, () => {
          completed.push(text);
          resolve();
        });
      });
    });
    try {
      const p1 = sendText("fifo-sock", "frame-1");
      const p2 = sendText("fifo-sock", "frame-2");
      const p3 = sendText("fifo-sock", "frame-3");

      // Flush microtasks: frame-2 and frame-3 must NOT overtake frame-1 while frame-1 is still in flight.
      await Promise.resolve();
      await Promise.resolve();
      expect(started).toEqual(["frame-1"]);

      releases.get("frame-1")!();
      await p1;
      await Promise.resolve();
      expect(started).toEqual(["frame-1", "frame-2"]);

      releases.get("frame-2")!();
      await p2;
      await Promise.resolve();
      expect(started).toEqual(["frame-1", "frame-2", "frame-3"]);

      releases.get("frame-3")!();
      await p3;
      expect(completed).toEqual(["frame-1", "frame-2", "frame-3"]);
      expect(getSocketBackpressure("fifo-sock").queuedChars).toBe(0);
    } finally {
      mock.sendText.mockReset().mockResolvedValue(undefined);
    }
  });

  it("delivers batched onSocketMessages frames in order and stops mid-batch if socket closes", () => {
    const received: string[] = [];
    const sub = onSocketMessage("batch-sock", (event) => {
      received.push(event.text);
      if (event.text === "stop") {
        mock.listeners.get("onSocketClose")!({
          socketId: "batch-sock",
          code: 1000,
          reason: "done",
          clean: true,
        });
      }
    });
    mock.listeners.get("onSocketMessages")!({
      socketId: "batch-sock",
      texts: ["f1", "stop", "after-close"],
    });
    expect(received).toEqual(["f1", "stop"]);
    sub.remove();
  });

  it("bounds closed socket history size so long-lived sessions never leak memory", () => {
    for (let i = 0; i < 320; i++) {
      mock.listeners.get("onSocketClose")!({
        socketId: `bounded-close-${i}`,
        code: 1000,
        reason: "",
        clean: true,
      });
    }
    expect(closedSocketHistorySize()).toBeLessThanOrEqual(256);
  });

  it("propagates ERR_PEN_OVER_CAP (4430) and ERR_PEN_REFUSED (4401) cleanly and releases in-flight socket slot", async () => {
    const overCapErr = Object.assign(
      new Error("ERR_PEN_OVER_CAP: relay metered allowance reached (4430): reconnect after backoff or use a control session"),
      { code: ERR_PEN_OVER_CAP },
    );
    mock.openSocket.mockRejectedValueOnce(overCapErr);
    await expect(openSocket({ ...options, requestId: "overcap-1" })).rejects.toBe(overCapErr);
    expect(activeSocketCount()).toBe(0);
    expect(isPenOverCapError(overCapErr)).toBe(true);
    expect(isPenRefusedError(overCapErr)).toBe(false);
    expect(getPenErrorCloseCode(overCapErr)).toBe(PEN_CLOSE_CODE_OVER_CAP);
    expect(PEN_CLOSE_CODE_OVER_CAP).toBe(4430);

    const refusedErr = Object.assign(new Error("ERR_PEN_REFUSED: refused"), { code: ERR_PEN_REFUSED });
    expect(isPenRefusedError(refusedErr)).toBe(true);
    expect(getPenErrorCloseCode(refusedErr)).toBe(PEN_CLOSE_CODE_NOT_ADMITTED);
    expect(getPenErrorCloseCode(new Error("the node is offline (4404)"))).toBe(PEN_CLOSE_CODE_OFFLINE);
    expect(getPenErrorCloseCode(new Error("unrelated error"))).toBeNull();

    // Mid-stream 4430 close event and raw closed:4430 / closed 4430 errors are recognized cleanly.
    const midStreamClose = { socketId: "s-live", code: 4430, reason: "ERR_PEN_OVER_CAP", clean: true };
    expect(isPenOverCapError(midStreamClose)).toBe(true);
    expect(getPenErrorCloseCode(midStreamClose)).toBe(4430);
    expect(isPenOverCapError(new Error("closed:4430:ERR_PEN_OVER_CAP"))).toBe(true);
    expect(getPenErrorCloseCode(new Error("broken: closed 4430"))).toBe(4430);
  });

  it("bridges account room subscription, buffered events, presence publish, network state, snapshot, and stop", async () => {
    expect(() => subscribeAccountRoom({ noiseKey: "bad", accountId: "acct_1", roomKey: KEY32, relayUrl: "wss://relay.example" })).toThrow(TypeError);
    expect(() => subscribeAccountRoom({ noiseKey: KEY32, accountId: "../bad", roomKey: KEY32, relayUrl: "wss://relay.example" })).toThrow(TypeError);
    expect(() => updateAccountRoomNetworkState("room-1", "satellite" as never)).toThrow(TypeError);

    const roomId = await subscribeAccountRoom({
      noiseKey: KEY32,
      accountId: "acct_1",
      roomKey: KEY32,
      relayUrl: "wss://relay.example",
      entitlement: "jwt-token",
    });
    expect(roomId).toBe("room-1");
    expect(mock.subscribeAccountRoom).toHaveBeenCalledWith({
      noiseKey: KEY32,
      accountId: "acct_1",
      roomKey: KEY32,
      relayUrl: "wss://relay.example",
      entitlement: "jwt-token",
    });

    // Early native events arriving before JS listener registration are buffered and replayed.
    mock.listeners.get("onAccountRoomState")?.({ roomId, state: "connected" });
    mock.listeners.get("onAccountRoomPresence")?.({ roomId, snapshotJson: JSON.stringify({ accountId: "acct_1", nodes: [{ nodeId: "n1", online: true, lastSeenMs: 42 }] }) });
    mock.listeners.get("onAccountRoomError")?.({ roomId, message: "transient" });

    const onState = vi.fn();
    const onPresence = vi.fn();
    const onError = vi.fn();
    const s1 = onAccountRoomState(roomId, onState);
    const s2 = onAccountRoomPresence(roomId, onPresence);
    const s3 = onAccountRoomError(roomId, onError);

    expect(onState).toHaveBeenCalledWith({ roomId, state: "connected" });
    expect(onPresence).toHaveBeenCalledWith(expect.objectContaining({
      roomId,
      snapshot: { accountId: "acct_1", nodes: [{ nodeId: "n1", online: true, lastSeenMs: 42 }] },
    }));
    expect(onError).toHaveBeenCalledWith({ roomId, message: "transient" });

    await publishAccountRoomPresence(roomId, "n1", "mac", true, "wss://relay.example");
    expect(mock.publishAccountRoomPresence).toHaveBeenCalledWith(roomId, "n1", "mac", true, "wss://relay.example");

    await updateAccountRoomNetworkState(roomId, "cellular");
    expect(mock.updateAccountRoomNetworkState).toHaveBeenCalledWith(roomId, "cellular");

    mock.updateAccountRoomNetworkState.mockClear();
    await updateActiveAccountRoomsNetworkState("wifi");
    expect(mock.updateAccountRoomNetworkState).toHaveBeenCalledWith(roomId, "wifi");
    await expect(updateActiveAccountRoomsNetworkState("satellite" as never)).rejects.toThrow(TypeError);

    await expect(accountRoomSnapshot(roomId)).resolves.toEqual({
      accountId: "acct_1",
      nodes: [{ nodeId: "n1", online: true, lastSeenMs: 123 }],
    });

    await stopAccountRoom(roomId);
    expect(mock.stopAccountRoom).toHaveBeenCalledWith(roomId);
    mock.updateAccountRoomNetworkState.mockClear();
    await updateActiveAccountRoomsNetworkState("foreground");
    expect(mock.updateAccountRoomNetworkState).not.toHaveBeenCalled();
    s1.remove(); s2.remove(); s3.remove();

    // Late native events after stopAccountRoom must be dropped and never leak into pending buffers.
    mock.listeners.get("onAccountRoomState")?.({ roomId, state: "stopped" });
    mock.listeners.get("onAccountRoomPresence")?.({ roomId, snapshotJson: JSON.stringify({ accountId: "acct_1", nodes: [] }) });
    mock.listeners.get("onAccountRoomError")?.({ roomId, message: "late error" });
    const lateState = vi.fn();
    const latePresence = vi.fn();
    const lateError = vi.fn();
    const ls1 = onAccountRoomState(roomId, lateState);
    const ls2 = onAccountRoomPresence(roomId, latePresence);
    const ls3 = onAccountRoomError(roomId, lateError);
    expect(lateState).not.toHaveBeenCalled();
    expect(latePresence).not.toHaveBeenCalled();
    expect(lateError).not.toHaveBeenCalled();
    ls1.remove(); ls2.remove(); ls3.remove();
  });

  it("bridges push device registration, unregistration, and silent badge sync with URL and input validation", async () => {
    expect(() => registerPushDevice({
      noiseKey: KEY32,
      baseUrl: "http://push.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      platform: "ios",
      pushToken: "tok",
    })).toThrow(TypeError);
    expect(() => unregisterPushDevice({
      noiseKey: KEY32,
      baseUrl: "http://push.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
    })).toThrow(TypeError);

    const reg = await registerPushDevice({
      noiseKey: KEY32,
      baseUrl: "https://push.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      platform: "ios",
      pushToken: "apns-tok-123",
    });
    expect(reg).toEqual({ deviceId: "dev-1", statusCode: 201, registered: true, registeredAtMs: 1700000000000 });
    expect(mock.registerPushDevice).toHaveBeenCalledWith({
      noiseKey: KEY32,
      baseUrl: "https://push.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      platform: "ios",
      pushToken: "apns-tok-123",
      environment: "production",
      entitlement: "",
      timeoutMs: 15000,
    });

    await unregisterPushDevice({
      noiseKey: KEY32,
      baseUrl: "http://127.0.0.1:8080",
      accountId: "acct_1",
      deviceId: "dev-1",
      timeoutMs: 5000,
    });
    expect(mock.unregisterPushDevice).toHaveBeenCalledWith({
      noiseKey: KEY32,
      baseUrl: "http://127.0.0.1:8080",
      accountId: "acct_1",
      deviceId: "dev-1",
      entitlement: "",
      timeoutMs: 5000,
    });

    const encoded = await encodeSilentBadgeSync({ accountId: "acct_1", unreadCount: 2, needsYouCount: 1, seq: 5, sentAtMs: 1700000000000 });
    expect(encoded).toContain('"silent":true');
    const decoded = await decodeSilentBadgeSync(encoded);
    expect(decoded).toMatchObject({ accountId: "acct_1", unreadCount: 2, needsYouCount: 1, totalCount: 3, silent: true });
    expect(() => encodeSilentBadgeSync({ accountId: "acct_1", unreadCount: -1, needsYouCount: 0, seq: 1, sentAtMs: 1000 })).toThrow(RangeError);
  });

  it("forwards the relay entitlement on push register and unregister, and rejects a malformed one without echoing it", async () => {
    const entitlement = "eyJhbGciOiJFZERTQSJ9.eyJhY2NvdW50SWQiOiJhY2N0XzEifQ.c2ln";
    await registerPushDevice({
      noiseKey: KEY32,
      baseUrl: "https://push.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      platform: "android",
      pushToken: "fcm-tok",
      entitlement,
    });
    expect(mock.registerPushDevice).toHaveBeenLastCalledWith(expect.objectContaining({ entitlement }));
    await unregisterPushDevice({ noiseKey: KEY32, baseUrl: "https://push.example.com", accountId: "acct_1", deviceId: "dev-1", entitlement });
    expect(mock.unregisterPushDevice).toHaveBeenLastCalledWith(expect.objectContaining({ entitlement }));

    const secretish = "secret value " + "x".repeat(20);
    for (const bad of [secretish, "a".repeat(8193), 42 as unknown as string]) {
      let thrown: unknown;
      try {
        registerPushDevice({ noiseKey: KEY32, baseUrl: "https://push.example.com", accountId: "acct_1", deviceId: "dev-1", platform: "ios", pushToken: "t", entitlement: bad });
      } catch (error) {
        thrown = error;
      }
      expect(thrown).toBeInstanceOf(TypeError);
      expect(String(thrown)).not.toContain("secret value");
      expect(() => unregisterPushDevice({ noiseKey: KEY32, baseUrl: "https://push.example.com", accountId: "acct_1", deviceId: "dev-1", entitlement: bad })).toThrow(TypeError);
    }
  });

  it("bridges sleep ingress key lifecycle, direct open, relay pull/ack/post, and sealing helpers", async () => {
    expect(() => createSleepIngress(0, 1024)).toThrow(RangeError);
    expect(() => restoreSleepIngress("bad-key")).toThrow(TypeError);
    expect(() => pullSleepIngressFromRelay({
      handleId: "sleep-1",
      noiseKey: KEY32,
      baseUrl: "http://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
    })).toThrow(TypeError);
    expect(() => ackSleepIngressRelay({
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      ackIds: [],
    })).toThrow(RangeError);

    const created = await createSleepIngress(32, 8192);
    expect(created).toEqual({ handleId: "sleep-1", publicKey: KEY65, privateKey: KEY32 });

    const restored = await restoreSleepIngress(KEY32, 32, 8192);
    expect(restored).toEqual({ handleId: "sleep-2", publicKey: KEY65 });

    await addSleepIngressTrustedSender(created.handleId, KEY32);
    await setSleepIngressRequireAuth(created.handleId, true);

    const sealed = await sealSleepEnvelope(KEY65, "aGVsbG8");
    expect(sealed).toBe("c2VhbGVk");
    const signed = await sealSleepEnvelopeSigned(KEY65, KEY32, "aGVsbG8");
    expect(signed).toBe("c2lnbmVk");

    const postRes = await postSealedSleepEnvelope({
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      envelope: signed,
      timeoutMs: 5000,
    });
    expect(postRes).toEqual({ envelopeId: "env_1", statusCode: 201, queuedAtMs: 1700000000000 });

    const opened = await openSleepIngressEnvelope(created.handleId, signed);
    expect(opened).toBe("aGVsbG8");

    await enqueueSleepIngressEnvelope(created.handleId, signed);
    await expect(drainSleepIngress(created.handleId)).resolves.toEqual({ items: ["aGVsbG8"], rejectedCount: 1, lastError: "bad tag" });

    // Default autoAck is false for at-least-once delivery; senderPub & envelopeDigest are propagated.
    const pulled = await pullSleepIngressFromRelay({
      handleId: created.handleId,
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      cursor: "cur_1",
      limit: 16,
      timeoutMs: 8000,
    });
    expect(pulled).toEqual({
      items: [{ handleId: "sleep-1", id: "env_1", payload: "aGVsbG8", senderPub: "S".repeat(43), envelopeDigest: "D".repeat(43) }],
      rejectedIds: ["env_bad"],
      rejectedCount: 1,
      lastError: "untrusted sender",
      nextCursor: "cur_2",
      hasMore: true,
      ackedCount: 0,
      ackError: "",
    });
    expect(mock.pullSleepIngressFromRelay).toHaveBeenCalledWith({
      handleId: created.handleId,
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      cursor: "cur_1",
      limit: 16,
      autoAck: false,
      timeoutMs: 8000,
    });

    // Explicit opt-in autoAck: true is forwarded cleanly.
    await pullSleepIngressFromRelay({
      handleId: created.handleId,
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      autoAck: true,
    });
    expect(mock.pullSleepIngressFromRelay).toHaveBeenLastCalledWith({
      handleId: created.handleId,
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      cursor: "",
      limit: 64,
      autoAck: true,
      timeoutMs: 15000,
    });

    await expect(ackSleepIngressRelay({
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      ackIds: ["env_1", "env_2"],
      timeoutMs: 5000,
    })).rejects.toThrow("unbound sleep ingress ACK is unsupported");
    expect(mock.ackSleepIngressRelay).toHaveBeenCalledWith({
      noiseKey: KEY32,
      baseUrl: "https://relay.example.com",
      accountId: "acct_1",
      deviceId: "dev-1",
      ackIdsCsv: "env_1,env_2",
      timeoutMs: 5000,
    });

    expect(await sleepIngressAckVersion()).toBe(2);
    expect(await exportSleepIngressState(created.handleId)).toBe("c3RhdGU");
    await restoreSleepIngressState("c3RhdGU");
    expect(mock.restoreSleepIngress).toHaveBeenLastCalledWith("c3RhdGU", 64, 16384);
    await setSleepIngressLeaseDuration(created.handleId, 30000);
    await releaseSleepIngressLease(created.handleId, KEY32);
    await ackSleepIngressRelay({ handleId: created.handleId, noiseKey: KEY32, baseUrl: "https://relay.example.com", accountId: "acct_1", deviceId: "dev-1", ackIds: [KEY32] });
    expect(mock.ackSleepIngressRelayV2).toHaveBeenCalledWith({ handleId: created.handleId, noiseKey: KEY32, baseUrl: "https://relay.example.com", accountId: "acct_1", deviceId: "dev-1", ackIdsCsv: KEY32, timeoutMs: 15000 });

    await stopSleepIngress(created.handleId);
    expect(mock.stopSleepIngress).toHaveBeenCalledWith(created.handleId);
  });

  it("evicts pooled tunnel sessions, and resolves 0 on a native binary without the pool", async () => {
    await expect(evictPenTunnelSessions()).resolves.toBe(1);
    expect(mock.evictPenTunnelSessions).toHaveBeenCalledTimes(1);
    const saved = mock.evictPenTunnelSessions;
    mock.evictPenTunnelSessions = undefined;
    try {
      await expect(evictPenTunnelSessions()).resolves.toBe(0);
    } finally {
      mock.evictPenTunnelSessions = saved;
    }
  });

  it("validates media proxy route registration and degrades cleanly on older native binaries", async () => {
    expect(isMediaProxyAvailable()).toBe(true);
    const url = await registerMediaProxyRoute({
      noiseKey: KEY32,
      noisePub: KEY32,
      requestId: "req-proxy-1",
      nodeId: "n1",
      relays: ["wss://relay.example"],
      service: "goat2",
      timeoutMs: 15000,
      path: "/api/assets/tok/clip.mp4",
    });
    expect(url).toBe("http://127.0.0.1:43210/m/tok/rid/clip.mp4");
    await unregisterMediaProxyRoute(url);
    expect(mock.unregisterMediaProxyRoute).toHaveBeenCalledWith(url);

    expect(() =>
      registerMediaProxyRoute({
        noiseKey: KEY32,
        noisePub: KEY32,
        requestId: "req-proxy-bad",
        nodeId: "n1",
        relays: ["wss://relay.example"],
        service: "goat2",
        timeoutMs: 15000,
        path: "//evil.example/clip.mp4",
      }),
    ).toThrow(TypeError);

    // Simulate older native binary lacking registerMediaProxyRoute / unregisterMediaProxyRoute.
    const savedReg = mock.registerMediaProxyRoute;
    const savedUnreg = mock.unregisterMediaProxyRoute;
    mock.registerMediaProxyRoute = undefined;
    mock.unregisterMediaProxyRoute = undefined;
    try {
      expect(isMediaProxyAvailable()).toBe(false);
      await expect(
        registerMediaProxyRoute({
          noiseKey: KEY32,
          noisePub: KEY32,
          requestId: "req-proxy-old",
          nodeId: "n1",
          relays: ["wss://relay.example"],
          service: "goat2",
          timeoutMs: 15000,
          path: "/api/assets/tok/clip.mp4",
        }),
      ).rejects.toThrow("unavailable");
      await expect(unregisterMediaProxyRoute(url)).resolves.toBeUndefined();
    } finally {
      mock.registerMediaProxyRoute = savedReg;
      mock.unregisterMediaProxyRoute = savedUnreg;
    }
  });

  it("wraps native biometric approval signing key lifecycle and validates inputs", async () => {
    const status = await getApprovalSigningKeyStatus();
    expect(status).toEqual({
      provisioned: true,
      signPub: "S".repeat(43),
      biometricAvailable: true,
      biometricProtection: "ios_keychain_biometry",
    });

    const prov = await provisionApprovalSigningKey("Bind approval key");
    expect(prov.signPub).toBe("S".repeat(43));
    await expect(provisionApprovalSigningKey("   ")).rejects.toThrow(TypeError);

    const signed = await signApprovalTranscript("aGVsbG8", "Approve device");
    expect(signed.signature).toBe("G".repeat(86));
    await expect(signApprovalTranscript("not base64!", "Approve device")).rejects.toThrow(TypeError);
    await expect(signApprovalTranscript("aGVsbG8", " ")).rejects.toThrow(TypeError);

    await expect(resetApprovalSigningKey()).resolves.toBeUndefined();
  });
});
