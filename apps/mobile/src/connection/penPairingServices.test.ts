import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({ AppState: { addEventListener: vi.fn(() => ({ remove: vi.fn() })) } }));

import { createMemoryKvBackend, type HotShellKvStore } from "../persistence/hot-shell-store";
import { readPhoneHello } from "@goat2/client/phone-hello";
import {
  PEN_SERVICES_STORAGE_KEY,
  subscribePenServicesCounters,
  penServicesCounters,
  penServicesLaunch,
  resetPenServicesSwitchForTests,
  retirePenServicesForReload,
  type PenServicesNative,
} from "../lib/penServicesSwitch";
import { createMobileCloudSessionController, type MobileAccountRoomBridge, type SecureKeyValueStore } from "../features/cloud/mobileCloudSession";
import { encodePairQr } from "../../../../packages/pen-protocol/src/client/pairing";
import { createPenPairing } from "./penPairing";
import { createPenPairingServices, ERR_PEN_STALE, type PairingRustNative, type PenPairingServicesDependencies } from "./penPairingServices";
import { createPairDialGuard, PairDialCancelledError, setRunningRustHttpForTests } from "./penPhoneSlots";

const KEY = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
const NODE = { nodeId: "node-1", noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", relays: ["https://relay.example"], noiseKey: KEY, service: "goat2", timeoutMs: 15_000, requestId: "r1" };
const ROOM = { noiseKey: KEY, accountId: "acct_1", roomKey: "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE", relayUrl: "https://relay.example" };
const RUST_ENTRY = { configured: "rust", pending: false, crashes: 0, latchedAtMs: null, activation: 0 };

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

// discipline-allow: test-fixed-sleep a zero-delay macrotask flush, no deadline and no child process
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const fault = () => Object.assign(new Error("ERR_PEN_RS_FAULT: panic"), { code: "ERR_PEN_RS_FAULT" });

/** GoatPenRs.Pairing with every function recorded; room events are pushed through `emit`. */
function fakeRust(version = 1) {
  let nextRoom = 0;
  const events = new Map<string, Set<(event: Record<string, unknown>) => void>>();
  const native = {
    version: vi.fn(() => version),
    newIdentity: vi.fn(async () => ({ noiseKey: KEY, noisePub: "NP", signPub: "SP", nodeId: "n" })),
    identityFromNoiseKey: vi.fn(async () => ({ noisePub: "NP", signPub: "SP", nodeId: "n" })),
    compiledRelays: vi.fn(async () => ["https://relay.example"]),
    pairOpen: vi.fn(async () => ({ pairingId: "pp-1", code: "123456", sas: "S", handshakeHash: "H" })),
    pairRequest: vi.fn(async () => ({ status: 202, body: "" })),
    pairClose: vi.fn(async () => undefined),
    pairProbe: vi.fn(async () => true),
    readFirstFrame: vi.fn(async () => '{"type":"phone_hello"}'),
    startDeviceLogin: vi.fn(async () => '{"provider":"google","deviceCode":"d","userCode":"u","verificationUri":"https://v","expiresInSec":600,"intervalSec":5}'),
    pollDeviceToken: vi.fn(async () => '{"pending":true}'),
    signInWithApple: vi.fn(async () => '{"pending":false,"provider":"apple","accountId":"a","assertionJson":"{}"}'),
    requestAccountPhoneAdmit: vi.fn(async () => '{"requestId":"q","code":"111111","machineName":"M","nodeId":"n","noisePub":"p","expiresAt":"e"}'),
    fetchAccountRoomKey: vi.fn(async () => '{"status":200,"accountId":"acct_1","roomKey":"K"}'),
    subscribeAccountRoom: vi.fn(async () => "ar-" + String(++nextRoom)),
    updateAccountRoomNetworkState: vi.fn(async () => undefined),
    stopAccountRoom: vi.fn(async () => undefined),
    registerPushDevice: vi.fn(async () => ({ deviceId: "dev-1", statusCode: 201, registered: true, registeredAtMs: 7 })),
    unregisterPushDevice: vi.fn(async () => undefined),
  } satisfies PairingRustNative;
  const emitter = {
    addListener: vi.fn((name: string, listener: (event: Record<string, unknown>) => void) => {
      let set = events.get(name);
      if (!set) events.set(name, (set = new Set()));
      set.add(listener);
      return { remove: () => set.delete(listener) };
    }),
  };
  const emit = (name: string, event: Record<string, unknown>) => { for (const fn of events.get(name) ?? []) fn(event); };
  return { native, emitter, emit };
}

/** The Go module: every call recorded; `loads` counts loads. */
function fakeGo() {
  const calls: string[] = [];
  const record = (name: string, value: unknown) => vi.fn(async (..._args: unknown[]) => { calls.push(name); return value; });
  const go = {
    pair: record("pair", { pairingId: "go-p", code: "1", sas: "s", handshakeHash: "h" }),
    pairRequest: record("pairRequest", { status: 202, body: "" }),
    closePairing: record("closePairing", undefined),
    openSocket: record("openSocket", "go-sock"),
    closeSocket: record("closeSocket", undefined),
    startMobileDeviceLoginNative: record("start", { provider: "google" }),
    pollMobileDeviceTokenNative: record("poll", { pending: true }),
    requestAccountPhoneAdmit: record("admit", { code: "1" }),
    fetchAccountRoomKeyNative: record("roomKey", { status: 200 }),
    newIdentity: record("newIdentity", { noiseKey: KEY, noisePub: "GO" }),
    signPubFromKey: record("signPub", "GO"),
    noisePubFromKey: record("noisePub", "GO"),
    subscribeAccountRoom: record("subscribe", "go-room"),
    updateAccountRoomNetworkState: record("update", undefined),
    stopAccountRoom: record("stop", undefined),
    onAccountRoomPresence: vi.fn(() => ({ remove: vi.fn() })),
    onAccountRoomState: vi.fn(() => ({ remove: vi.fn() })),
    onAccountRoomError: vi.fn(() => ({ remove: vi.fn() })),
    registerPushDevice: record("register", { registered: true }),
    unregisterPushDevice: record("unregister", undefined),
  };
  return { go, calls };
}

interface World {
  kv: HotShellKvStore;
  active: boolean;
  appState: Set<(state: string) => void>;
  rust: ReturnType<typeof fakeRust>;
  go: ReturnType<typeof fakeGo>;
  goLoads: number;
  goForbidden: boolean;
  services: ReturnType<typeof createPenPairingServices>;
  /** Moves the app (the switch and the facade hear the same AppState edge). */
  setAppState(state: "active" | "background"): void;
}

function world(options: { rust?: boolean; version?: number; goForbidden?: boolean; freeGoHttpSlots?: PenPairingServicesDependencies["freeGoHttpSlots"] } = {}): World {
  const kv = createMemoryKvBackend();
  if (options.rust !== false) {
    kv.setStringSync(PEN_SERVICES_STORAGE_KEY, JSON.stringify({ v: 1, groups: { pairing: RUST_ENTRY } }));
  }
  const rust = fakeRust(options.version ?? 1);
  const w = { kv, active: true, appState: new Set(), rust, go: fakeGo(), goLoads: 0, goForbidden: options.goForbidden ?? false } as unknown as World;
  w.setAppState = (state) => {
    w.active = state === "active";
    for (const fn of [...w.appState]) fn(state);
  };
  penServicesLaunch({
    kv,
    isDurable: () => true,
    isForeground: () => w.active,
    subscribeAppState: (fn) => { w.appState.add(fn); return { remove: () => w.appState.delete(fn) }; },
    native: () => ({ Pairing: rust.native }) as unknown as PenServicesNative,
    // discipline-allow: test-fixed-sleep the switch's injected timer (its 10 s health window), never awaited by a test
    setTimer: (cb, ms) => setTimeout(cb, ms),
    clearTimer: (t) => clearTimeout(t),
  });
  const deps: PenPairingServicesDependencies = {
    prepare: async () => undefined,
    rust: () => rust.native,
    rustEvents: () => rust.emitter,
    go: async () => {
      w.goLoads += 1;
      if (w.goForbidden) throw new Error("GoatPen must not load");
      return w.go.go as never;
    },
    goApple: () => (w.goForbidden ? null : { exchange: vi.fn(async () => "{}") }),
    goRelays: async () => {
      w.goLoads += 1;
      if (w.goForbidden) throw new Error("GoatPen must not load");
      return ["https://relay.example"];
    },
    ...(options.freeGoHttpSlots ? { freeGoHttpSlots: options.freeGoHttpSlots } : {}),
  };
  w.services = createPenPairingServices(deps);
  return w;
}

const pairingCounters = () => penServicesCounters().pairing;
const storedPairing = (kv: HotShellKvStore) => JSON.parse(kv.getStringSync(PEN_SERVICES_STORAGE_KEY)!).groups.pairing;

describe("penPairingServices", () => {
  beforeEach(() => resetPenServicesSwitchForTests());
  afterEach(() => {
    resetPenServicesSwitchForTests();
    vi.restoreAllMocks();
  });

  it("keeps every call on Go while the group is on its default", async () => {
    const w = world({ rust: false });
    const s = w.services;
    await s.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    await s.startMobileDeviceLogin({ noiseKey: KEY, provider: "google", deviceName: "x" });
    await s.fetchAccountRoomKey(NODE);
    await s.pushNative.unregisterPushDevice({ noiseKey: KEY, baseUrl: "https://r", accountId: "a", deviceId: "d", entitlement: "" });
    const room = await s.accountBridge.subscribeAccountRoom(ROOM);
    await s.accountBridge.stopAccountRoom(room);
    expect(w.go.calls).toEqual(["pair", "start", "roomKey", "unregister", "subscribe", "stop"]);
    for (const fn of Object.values(w.rust.native)) if (fn !== w.rust.native.version) expect(fn).not.toHaveBeenCalled();
    expect(pairingCounters().actual).toBe(0);
  });

  it("serves pairing, login, Apple, admission, the room key, rooms and push on Rust without loading Go", async () => {
    const w = world({ goForbidden: true });
    const s = w.services;
    const r = w.rust.native;

    const opened = await s.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    expect(opened.code).toBe("123456");
    expect(await s.pairingNative.pairRequest(opened.pairingId, "POST", "/api/pen/pair", "{}", 35_000)).toEqual({ status: 202, body: "" });
    expect(r.pairRequest).toHaveBeenCalledWith({ pairingId: "pp-1", method: "POST", path: "/api/pen/pair", body: "{}", timeoutMs: 35_000 });
    await s.pairingNative.closePairing(opened.pairingId);
    expect(r.pairClose).toHaveBeenCalledWith({ pairingId: "pp-1" });
    const probe = await s.pairingNative.openSocket({ ...NODE, path: "/ws", purpose: "pairing" });
    await s.pairingNative.closeSocket(probe, 1000, "");
    r.pairProbe.mockResolvedValueOnce(false);
    await expect(s.pairingNative.openSocket({ ...NODE, path: "/ws", purpose: "pairing" })).rejects.toThrow("not issued");
    expect(await s.loadPairingRelays()).toEqual(["https://relay.example"]);
    const hello = await s.readFirstFrame(NODE, (socket) => new Promise((resolve) => socket.addEventListener("message", (e) => resolve(String(e.data)))), async () => "go");
    expect(hello).toBe('{"type":"phone_hello"}');

    expect((await s.startMobileDeviceLogin({ noiseKey: KEY, provider: "google", deviceName: "x" })).deviceCode).toBe("d");
    expect(r.startDeviceLogin).toHaveBeenCalledWith(expect.objectContaining({ timeoutMs: 15_000 }));
    expect(await s.pollMobileDeviceToken({ noiseKey: KEY, deviceCode: "d" })).toEqual({ pending: true });
    expect(await s.appleSignInAvailable()).toBe(true);
    expect(await s.exchangeAppleSignIn({ noiseKey: KEY, nonce: "n" })).toContain('"apple"');
    expect((await s.requestAccountPhoneAdmit({ ...NODE, assertionJson: "{}", deviceName: "d", platform: "ios" })).code).toBe("111111");
    expect((await s.fetchAccountRoomKey(NODE)).roomKey).toBe("K");
    expect(await s.accountBridge.newIdentity()).toEqual({ noiseKey: KEY, noisePub: "NP" });
    expect(await s.accountBridge.signPubFromKey(KEY)).toBe("SP");
    expect(await s.accountBridge.noisePubFromKey(KEY)).toBe("NP");

    const room = await s.accountBridge.subscribeAccountRoom(ROOM);
    const states: string[] = [];
    s.accountBridge.onAccountRoomState(room, (e) => states.push(e.state));
    w.rust.emit("onPairingAccountRoomState", { roomId: "ar-1", state: "connected" });
    await s.updateActiveAccountRoomsNetworkState("wifi");
    expect(r.updateAccountRoomNetworkState).toHaveBeenCalledWith({ roomId: "ar-1", state: "wifi" });
    await s.accountBridge.stopAccountRoom(room);
    expect(r.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-1" });
    w.rust.emit("onPairingAccountRoomState", { roomId: "ar-1", state: "stopped" });
    expect(states).toEqual(["connected"]);

    await s.pushNative.registerPushDevice({ noiseKey: KEY, baseUrl: "https://r", accountId: "a", deviceId: "d", platform: "ios", pushToken: "t", environment: "production", entitlement: "" });
    await s.pushNative.unregisterPushDevice({ noiseKey: KEY, baseUrl: "https://r", accountId: "a", deviceId: "d", entitlement: "" });
    expect(r.unregisterPushDevice).toHaveBeenCalled();

    expect(w.goLoads).toBe(0);
    expect(w.go.calls).toEqual([]);
    const c = pairingCounters();
    expect(c.fallback).toBe(0);
    expect(c.actual).toBe(c.eligible);
  });

  it("keeps the group on Go when the binary's Pairing version is 0 (a JS update on an older binary)", async () => {
    const w = world({ version: 0 });
    await w.services.fetchAccountRoomKey(NODE);
    expect(w.go.calls).toEqual(["roomKey"]);
    expect(w.rust.native.fetchAccountRoomKey).not.toHaveBeenCalled();
    expect(pairingCounters().fallbackBy["native-missing"]).toBe(1);
  });

  it("latches the group to Go on a Rust fault, for this run and the next launch", async () => {
    const w = world();
    w.rust.native.fetchAccountRoomKey.mockRejectedValueOnce(fault());
    await expect(w.services.fetchAccountRoomKey(NODE)).rejects.toMatchObject({ code: "ERR_PEN_RS_FAULT" });
    await w.services.fetchAccountRoomKey(NODE);
    expect(w.go.calls).toEqual(["roomKey"]);
    expect(storedPairing(w.kv).latchedAtMs).not.toBeNull();
    expect(pairingCounters().fatal).toBe(1);
  });

  it("treats a missing native function as a fault", async () => {
    const w = world();
    (w.rust.native as unknown as Partial<PairingRustNative>).pollDeviceToken = undefined;
    await expect(w.services.pollMobileDeviceToken({ noiseKey: KEY, deviceCode: "d" })).rejects.toBeInstanceOf(TypeError);
    expect(storedPairing(w.kv).latchedAtMs).not.toBeNull();
  });

  it("drops a pairing stream that opened while its activation retired, and closes it", async () => {
    const w = world();
    const open = deferred<{ pairingId: string; code: string; sas: string; handshakeHash: string }>();
    w.rust.native.pairOpen.mockReturnValueOnce(open.promise);
    const pending = w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    await vi.waitFor(() => expect(w.rust.native.pairOpen).toHaveBeenCalled());
    w.setAppState("background");
    open.resolve({ pairingId: "pp-9", code: "1", sas: "s", handshakeHash: "h" });
    await expect(pending).rejects.toMatchObject({ code: ERR_PEN_STALE });
    expect(w.rust.native.pairClose).toHaveBeenCalledWith({ pairingId: "pp-9" });
    expect(pairingCounters().stale).toBe(1);
  });

  it("releases a Rust pairing stream when its activation retires and refuses its next request", async () => {
    const w = world();
    const opened = await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    w.setAppState("background");
    expect(w.rust.native.pairClose).toHaveBeenCalledWith({ pairingId: "pp-1" });
    w.setAppState("active");
    await expect(w.services.pairingNative.pairRequest(opened.pairingId, "GET", "/api/pen/pair/result", "", 35_000)).rejects.toMatchObject({ code: ERR_PEN_STALE });
    expect(w.rust.native.pairRequest).not.toHaveBeenCalled();
    expect(w.go.calls).toEqual([]);
  });

  it("latches on a fault of a current request but not of a request whose activation retired", async () => {
    const w = world();
    const opened = await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    const held = deferred<{ status: number; body: string }>();
    w.rust.native.pairRequest.mockReturnValueOnce(held.promise);
    const poll = w.services.pairingNative.pairRequest(opened.pairingId, "GET", "/api/pen/pair/result", "", 35_000);
    await vi.waitFor(() => expect(w.rust.native.pairRequest).toHaveBeenCalled());
    w.setAppState("background");
    held.reject(fault());
    await expect(poll).rejects.toMatchObject({ code: ERR_PEN_STALE });
    expect(storedPairing(w.kv).latchedAtMs).toBeNull();

    w.setAppState("active");
    const again = await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    w.rust.native.pairRequest.mockRejectedValueOnce(fault());
    await expect(w.services.pairingNative.pairRequest(again.pairingId, "GET", "/x", "", 1_000)).rejects.toMatchObject({ code: "ERR_PEN_RS_FAULT" });
    expect(storedPairing(w.kv).latchedAtMs).not.toBeNull();
  });

  it("delivers room events sent before the subscribe resolved and before a listener registered, once", async () => {
    const w = world();
    const sub = deferred<string>();
    w.rust.native.subscribeAccountRoom.mockReturnValueOnce(sub.promise);
    const pending = w.services.accountBridge.subscribeAccountRoom(ROOM);
    await flush();
    w.rust.emit("onPairingAccountRoomState", { roomId: "ar-7", state: "connecting" });
    w.rust.emit("onPairingAccountRoomPresence", { roomId: "ar-7", snapshotJson: '{"accountId":"acct_1","nodes":[]}' });
    sub.resolve("ar-7");
    const room = await pending;
    w.rust.emit("onPairingAccountRoomState", { roomId: "ar-7", state: "connected" });
    const states: string[] = [];
    const presence: unknown[] = [];
    w.services.accountBridge.onAccountRoomState(room, (e) => states.push(e.state));
    w.services.accountBridge.onAccountRoomPresence(room, (e) => presence.push(e.snapshot));
    expect(states).toEqual(["connecting", "connected"]);
    expect(presence).toEqual([{ accountId: "acct_1", nodes: [] }]);
    expect(w.rust.emitter.addListener).toHaveBeenCalledTimes(3);
  });

  it("suspends a Rust room in the background and asks for one restart when the app is active again", async () => {
    const w = world();
    const room = await w.services.accountBridge.subscribeAccountRoom(ROOM);
    const ended: string[] = [];
    const states: string[] = [];
    w.services.accountBridge.onAccountRoomEnded(room, (e) => ended.push(e.roomId));
    w.services.accountBridge.onAccountRoomState(room, (e) => states.push(e.state));
    w.setAppState("background");
    expect(w.rust.native.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-1" });
    // A late event of the released room and network updates while in the background change nothing.
    w.rust.emit("onPairingAccountRoomState", { roomId: "ar-1", state: "connected" });
    await w.services.updateActiveAccountRoomsNetworkState("offline");
    await w.services.updateActiveAccountRoomsNetworkState("wifi");
    expect(ended).toEqual([]);
    w.setAppState("active");
    w.setAppState("active");
    await w.services.updateActiveAccountRoomsNetworkState("wifi");
    expect(ended).toEqual([room]);
    expect(states).toEqual([]);
    expect(w.go.calls).toEqual([]);
  });

  it("fails a room back to Go at once when an unrelated operation latches the group", async () => {
    const w = world();
    const room = await w.services.accountBridge.subscribeAccountRoom(ROOM);
    const ended: string[] = [];
    w.services.accountBridge.onAccountRoomEnded(room, (e) => ended.push(e.roomId));
    w.rust.native.fetchAccountRoomKey.mockRejectedValueOnce(fault());
    await expect(w.services.fetchAccountRoomKey(NODE)).rejects.toThrow();
    expect(w.rust.native.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-1" });
    expect(ended).toEqual([room]);
    // The session's restart lands on Go now.
    await w.services.accountBridge.stopAccountRoom(room);
    await w.services.accountBridge.subscribeAccountRoom(ROOM);
    expect(w.go.calls).toEqual(["subscribe"]);
  });

  it("waits for a reload's restore before asking a room to restart", async () => {
    const w = world();
    const room = await w.services.accountBridge.subscribeAccountRoom(ROOM);
    const ended: string[] = [];
    w.services.accountBridge.onAccountRoomEnded(room, (e) => ended.push(e.roomId));
    const retirement = retirePenServicesForReload();
    expect(w.rust.native.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-1" });
    await w.services.updateActiveAccountRoomsNetworkState("wifi");
    expect(ended).toEqual([]);
    retirement.restore();
    expect(ended).toEqual([room]);
  });

  it("never starts a Go room for a Rust group that refuses only for now, and restarts it on Rust", async () => {
    const w = world({ goForbidden: true });
    w.active = false;
    const room = await w.services.accountBridge.subscribeAccountRoom(ROOM);
    const ended: string[] = [];
    w.services.accountBridge.onAccountRoomEnded(room, (e) => ended.push(e.roomId));
    expect(w.rust.native.subscribeAccountRoom).not.toHaveBeenCalled();
    w.setAppState("active");
    expect(ended).toEqual([room]);
    await w.services.accountBridge.stopAccountRoom(room);
    await w.services.accountBridge.subscribeAccountRoom(ROOM);
    expect(w.rust.native.subscribeAccountRoom).toHaveBeenCalledTimes(1);
    expect(w.goLoads).toBe(0);
  });

  it("keeps a Go room's id when its stop fails, so the session's retry stops it", async () => {
    const w = world({ rust: false });
    const room = await w.services.accountBridge.subscribeAccountRoom(ROOM);
    w.go.go.stopAccountRoom.mockRejectedValueOnce(new Error("busy"));
    await expect(w.services.accountBridge.stopAccountRoom(room)).rejects.toThrow("busy");
    await w.services.accountBridge.stopAccountRoom(room);
    expect(w.go.go.stopAccountRoom).toHaveBeenCalledTimes(2);
  });
});

describe("penPairingServices review regressions (L2-A-wire code review round 1)", () => {
  beforeEach(() => resetPenServicesSwitchForTests());
  afterEach(() => resetPenServicesSwitchForTests());

  async function lateSubscribe(w: World, between: () => unknown, settle: (d: ReturnType<typeof deferred<string>>) => void) {
    const sub = deferred<string>();
    w.rust.native.subscribeAccountRoom.mockReturnValueOnce(sub.promise);
    const pending = w.services.accountBridge.subscribeAccountRoom(ROOM);
    await vi.waitFor(() => expect(w.rust.native.subscribeAccountRoom).toHaveBeenCalled());
    await between();
    settle(sub);
    const room = await pending;
    const ended: string[] = [];
    w.services.accountBridge.onAccountRoomEnded(room, (e) => ended.push(e.roomId));
    return { room, ended };
  }

  it("asks for a restart when a subscribe resolves after a background and an active edge", async () => {
    const w = world();
    const { room, ended } = await lateSubscribe(w, () => { w.setAppState("background"); w.setAppState("active"); }, (d) => d.resolve("ar-late"));
    expect(ended).toEqual([room]);
    expect(w.rust.native.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-late" });
  });

  it("keeps the handle and asks for a restart when a subscribe rejects after a reload restored", async () => {
    const w = world();
    const { room, ended } = await lateSubscribe(w, () => retirePenServicesForReload().restore(), (d) => d.reject(new Error("net")));
    expect(ended).toEqual([room]);
  });

  it("asks for a restart when a subscribe resolves after an unrelated fault latched the group", async () => {
    const w = world();
    const { room, ended } = await lateSubscribe(w, async () => {
      w.rust.native.fetchAccountRoomKey.mockRejectedValueOnce(fault());
      await w.services.fetchAccountRoomKey(NODE).catch(() => undefined);
    }, (d) => d.resolve("ar-x"));
    expect(ended).toEqual([room]);
  });

  it("retries a Rust room stop that failed, with the same id", async () => {
    const w = world();
    const room = await w.services.accountBridge.subscribeAccountRoom(ROOM);
    w.rust.native.stopAccountRoom.mockRejectedValueOnce(new Error("busy"));
    await expect(w.services.accountBridge.stopAccountRoom(room)).rejects.toThrow("busy");
    await w.services.accountBridge.stopAccountRoom(room);
    expect(w.rust.native.stopAccountRoom.mock.calls).toEqual([[{ roomId: "ar-1" }], [{ roomId: "ar-1" }]]);
  });

  it("retries a failed stop of a released room at the next lifecycle edge", async () => {
    const w = world();
    await w.services.accountBridge.subscribeAccountRoom(ROOM);
    w.rust.native.stopAccountRoom.mockRejectedValueOnce(new Error("busy"));
    w.setAppState("background");
    await flush();
    w.setAppState("active");
    await vi.waitFor(() => expect(w.rust.native.stopAccountRoom).toHaveBeenCalledTimes(2));
  });

  it("never dispatches Rust when a switch subscriber retires the activation while the ticket is issued", async () => {
    const w = world();
    let once = true;
    const off = subscribePenServicesCounters(() => {
      if (once) { once = false; w.setAppState("background"); }
    });
    await expect(w.services.fetchAccountRoomKey(NODE)).rejects.toMatchObject({ code: ERR_PEN_STALE });
    off();
    expect(w.rust.native.fetchAccountRoomKey).not.toHaveBeenCalled();
  });

  it("does not publish a room whose activation retired while its subscribe settled", async () => {
    const w = world();
    const sub = deferred<string>();
    w.rust.native.subscribeAccountRoom.mockReturnValueOnce(sub.promise);
    const room = await (async () => {
      const pending = w.services.accountBridge.subscribeAccountRoom(ROOM);
      await vi.waitFor(() => expect(w.rust.native.subscribeAccountRoom).toHaveBeenCalled());
      // The success settlement notifies counters: retire right there.
      const off = subscribePenServicesCounters((_, c) => { if (c.success === 1) w.setAppState("background"); });
      sub.resolve("ar-1");
      const id = await pending;
      off();
      return id;
    })();
    expect(w.rust.native.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-1" });
    const ended: string[] = [];
    w.services.accountBridge.onAccountRoomEnded(room, (e) => ended.push(e.roomId));
    w.setAppState("active");
    expect(ended).toEqual([room]);
  });

  it("latches and fails a room back to Go when GoatPenRs room events are missing or fail to install", async () => {
    for (const broken of ["missing", "throws"] as const) {
      resetPenServicesSwitchForTests();
      const w = world();
      const removed = vi.fn();
      const services = createPenPairingServices({
        prepare: async () => undefined,
        rust: () => w.rust.native,
        rustEvents: () => broken === "missing" ? null : {
          addListener: vi.fn((name: string) => {
            if (name === "onPairingAccountRoomState") throw new Error("no");
            return { remove: removed };
          }),
        },
        go: async () => w.go.go as never,
        goApple: () => null,
        goRelays: async () => [],
      });
      await services.accountBridge.subscribeAccountRoom(ROOM);
      expect(w.rust.native.subscribeAccountRoom).not.toHaveBeenCalled();
      expect(w.go.calls).toEqual(["subscribe"]);
      expect(storedPairing(w.kv).latchedAtMs).not.toBeNull();
      if (broken === "throws") expect(removed).toHaveBeenCalledOnce();
    }
  });

  it("reports a Rust stream close that fails", async () => {
    const w = world();
    const opened = await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY });
    w.rust.native.pairClose.mockRejectedValueOnce(new Error("close failed"));
    await expect(w.services.pairingNative.closePairing(opened.pairingId)).rejects.toThrow("close failed");
  });
});

describe("penPairingServices phone slots and cancellation (mobile Pen L2-E)", () => {
  beforeEach(() => resetPenServicesSwitchForTests());
  afterEach(() => {
    resetPenServicesSwitchForTests();
    setRunningRustHttpForTests(undefined);
    vi.restoreAllMocks();
  });

  it("a Go pair cancelled while the key's idle Rust HTTP sessions close never reaches GoatPen", async () => {
    const w = world({ rust: false });
    const held = deferred<void>();
    const asked = deferred<void>();
    setRunningRustHttpForTests({ started: () => true, closeIdleForNode: async () => { asked.resolve(); await held.promise; } });
    const guard = createPairDialGuard();
    const pairing = w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY }, guard);
    await asked.promise;
    guard.cancel();
    await expect(pairing).rejects.toBeInstanceOf(PairDialCancelledError);
    held.resolve();
    expect(w.go.calls).toEqual([]);
    // Uncancelled, the same route frees the slots and then dials Go.
    await w.services.pairingNative.openSocket({ ...NODE, path: "/ws", purpose: "pairing" }, createPairDialGuard());
    expect(w.go.calls).toEqual(["openSocket"]);
  });

  it("a Rust pair, probe and identity read free the key's idle Go HTTP sessions before they dial", async () => {
    const freeGoHttpSlots = vi.fn(async (_key: string, _node: string) => undefined);
    const w = world({ goForbidden: true, freeGoHttpSlots });
    const r = w.rust.native;
    await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY }, createPairDialGuard());
    await w.services.pairingNative.openSocket({ ...NODE, path: "/ws", purpose: "pairing" }, createPairDialGuard());
    await w.services.readFirstFrame(NODE, async () => "read", async () => "go");
    expect(freeGoHttpSlots.mock.calls).toEqual([[KEY, NODE.nodeId], [KEY, NODE.nodeId], [KEY, NODE.nodeId]]);
    const order = freeGoHttpSlots.mock.invocationCallOrder;
    expect(order[0]).toBeLessThan(r.pairOpen.mock.invocationCallOrder[0]!);
    expect(order[1]).toBeLessThan(r.pairProbe.mock.invocationCallOrder[0]!);
    expect(order[2]).toBeLessThan(r.readFirstFrame.mock.invocationCallOrder[0]!);
  });

  it("a Rust pair cancelled or retired during that wait dispatches nothing and latches nothing", async () => {
    let held = deferred<void>();
    let asked = deferred<void>();
    const freeGoHttpSlots = vi.fn(async () => { asked.resolve(); await held.promise; });
    const w = world({ goForbidden: true, freeGoHttpSlots });
    const r = w.rust.native;
    const guard = createPairDialGuard();
    const pairing = w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY }, guard);
    await asked.promise;
    guard.cancel();
    await expect(pairing).rejects.toBeInstanceOf(PairDialCancelledError);
    held.resolve();

    held = deferred<void>();
    asked = deferred<void>();
    const probing = w.services.pairingNative.openSocket({ ...NODE, path: "/ws", purpose: "pairing" }, createPairDialGuard());
    await asked.promise;
    const retirement = retirePenServicesForReload();
    held.resolve();
    await expect(probing).rejects.toMatchObject({ code: ERR_PEN_STALE });
    retirement.restore();

    expect(r.pairOpen).not.toHaveBeenCalled();
    expect(r.pairProbe).not.toHaveBeenCalled();
    expect(storedPairing(w.kv)).toMatchObject({ configured: "rust", latchedAtMs: null });
  });

  it("a cancel or retirement queued right after the final check never comes before the Rust dial", async () => {
    // Once the slot wait has settled, every guard read queues a cancel and a retirement for the next microtask: a dial
    // that awaited between its last check and the native call would see them.
    let settled = false;
    const w = world({ goForbidden: true, freeGoHttpSlots: async () => { settled = true; } });
    const r = w.rust.native;
    const base = createPairDialGuard();
    let retirement: ReturnType<typeof retirePenServicesForReload> | null = null;
    const racing = {
      cancelled: () => {
        if (settled) queueMicrotask(() => { base.cancel(); retirement ??= retirePenServicesForReload(); });
        return base.cancelled();
      },
      onCancel: base.onCancel,
    };
    const seen: boolean[] = [];
    const record = () => { seen.push(base.cancelled() || retirement !== null); };
    r.pairOpen.mockImplementationOnce(async () => { record(); return { pairingId: "pp-9", code: "1", sas: "s", handshakeHash: "h" }; });
    await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY }, racing).catch(() => undefined);
    expect(seen).toEqual([false]);
    (retirement as ReturnType<typeof retirePenServicesForReload> | null)?.restore();
  });

  it("a Rust probe and identity read free the key's idle Rust HTTP sessions too; the Rust service pairing frees its own", async () => {
    const closeIdleForNode = vi.fn(async (_json: string) => '{"closed":true}');
    setRunningRustHttpForTests({ started: () => true, closeIdleForNode });
    const w = world({ goForbidden: true });
    const r = w.rust.native;
    await w.services.pairingNative.pair({ ...NODE, inviteSecret: KEY }, createPairDialGuard());
    expect(closeIdleForNode).not.toHaveBeenCalled();
    await w.services.pairingNative.openSocket({ ...NODE, path: "/ws", purpose: "pairing" }, createPairDialGuard());
    await w.services.readFirstFrame(NODE, async () => "read", async () => "go");
    const only = JSON.stringify({ noiseKey: KEY, nodeId: NODE.nodeId });
    expect(closeIdleForNode.mock.calls).toEqual([[only], [only]]);
    expect(closeIdleForNode.mock.invocationCallOrder[0]).toBeLessThan(r.pairProbe.mock.invocationCallOrder[0]!);
    expect(closeIdleForNode.mock.invocationCallOrder[1]).toBeLessThan(r.readFirstFrame.mock.invocationCallOrder[0]!);
  });
});

describe("mobileCloudSession over the routed bridge", () => {
  beforeEach(() => resetPenServicesSwitchForTests());
  afterEach(() => resetPenServicesSwitchForTests());

  function store(): SecureKeyValueStore & { map: Map<string, string>; hold: ReturnType<typeof deferred<void>> | null } {
    const map = new Map<string, string>();
    const s = {
      map,
      hold: null as ReturnType<typeof deferred<void>> | null,
      getItemAsync: async (k: string) => {
        if (s.hold) await s.hold.promise;
        return map.get(k) ?? null;
      },
      setItemAsync: async (k: string, v: string) => { map.set(k, v); },
      deleteItemAsync: async (k: string) => { map.delete(k); },
    };
    return s;
  }

  async function signedInWithRoom(w: World) {
    const s = store();
    const ctrl = createMobileCloudSessionController({ store: s, loadPenBridge: async () => w.services.accountBridge as unknown as MobileAccountRoomBridge });
    await ctrl.applySignedInPayload({ accountId: "acct_1", email: "o@x", provider: "google", meshId: "m", entitlement: "ent", members: [] });
    s.map.set("goat.mobile.cloud.noiseKey.v1", KEY);
    await ctrl.provisionAccountRoomKey({ roomKey: ROOM.roomKey, relayUrl: "https://relay.example" });
    return { ctrl, s };
  }

  it("restarts a suspended room once on Rust after the app returns, and never after sign-out", async () => {
    const w = world({ goForbidden: true });
    const { ctrl, s } = await signedInWithRoom(w);
    expect(w.rust.native.subscribeAccountRoom).toHaveBeenCalledTimes(1);
    w.setAppState("background");
    expect(w.rust.native.stopAccountRoom).toHaveBeenCalledWith({ roomId: "ar-1" });
    w.setAppState("active");
    w.setAppState("active");
    for (let i = 0; i < 5; i++) await flush();
    // Exactly one restart, on Rust, through the session's fenced start.
    expect(w.rust.native.subscribeAccountRoom).toHaveBeenCalledTimes(2);
    const subscribedBefore = 2;

    // A restart whose credential reads are held while the session signs out never subscribes.
    w.setAppState("background");
    s.hold = deferred<void>();
    w.setAppState("active");
    await flush();
    const signOut = ctrl.signOut();
    s.hold.resolve();
    s.hold = null;
    await signOut;
    await flush();
    await flush();
    expect(w.rust.native.subscribeAccountRoom.mock.calls.length).toBe(subscribedBefore);
    expect(w.goLoads).toBe(0);
  });
});

describe("the pairing controller on Rust with GoatPen forbidden", () => {
  beforeEach(() => resetPenServicesSwitchForTests());
  afterEach(() => resetPenServicesSwitchForTests());

  const relay = "wss://relay.example";
  const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
  const qr = encodePairQr({ nodeId, serverNoisePub: new Uint8Array(32).fill(1), secret: new Uint8Array(32).fill(2), expiresAt: 2000000000, relays: [relay] });
  const hash = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM";

  function controller(w: World) {
    const items = (map: Map<string, string>) => ({ getItem: async (k: string) => map.get(k) ?? null,
      setItem: async (k: string, v: string) => { map.set(k, v); }, removeItem: async (k: string) => { map.delete(k); } });
    const targets: unknown[] = [];
    w.rust.native.compiledRelays.mockResolvedValue([relay]);
    w.rust.native.pairOpen.mockResolvedValue({ pairingId: "pp-1", code: "123456", sas: "S", handshakeHash: hash });
    const keys = new Map<string, string>();
    const client = createPenPairing({
      native: w.services.pairingNative, relays: w.services.loadPairingRelays,
      storage: items(new Map()), phoneKeys: items(keys),
      register: async (target) => { targets.push(target); },
      random: (n) => new Uint8Array(n).fill(4),
      // discipline-allow: test-fixed-sleep pairingFlow's injected clock (Checking timers); the tests end before they fire
      clock: { now: Date.now, setTimer: (ms, fn) => { const t = setTimeout(fn, ms); return { cancel: () => clearTimeout(t) }; } },
      device: { name: "Phone", platform: "ios", appVersion: "1" },
      show: () => undefined, requestId: () => "r",
      readIdentity: async (machine) => {
        const noiseKey = keys.get(machine.phoneKeyRef)!;
        return w.services.readFirstFrame(
          { nodeId: machine.nodeId, noisePub: machine.noisePub, relays: [...machine.relays], noiseKey, service: "goat2", timeoutMs: 15_000, requestId: "r" },
          (socket) => readPhoneHello(socket),
          async () => { throw new Error("GoatPen must not read the identity"); },
        );
      },
    });
    return { client, targets };
  }

  it("pairs through 202, 204 and 200 on Rust", async () => {
    const w = world({ goForbidden: true });
    w.rust.native.pairRequest
      .mockResolvedValueOnce({ status: 202, body: "" })
      .mockResolvedValueOnce({ status: 204, body: "" })
      .mockResolvedValueOnce({ status: 200, body: JSON.stringify({ deviceId: "device-1", environmentId: "env-1", label: "Mac" }) });
    const { client, targets } = controller(w);
    expect(await client.pair(qr)).toEqual({ tag: "paired", deviceId: "device-1", machineNodeId: nodeId });
    expect(targets).toHaveLength(1);
    expect(w.rust.native.pairClose).toHaveBeenCalledWith({ pairingId: "pp-1" });
    expect(w.goLoads).toBe(0);
  });

  it("recovers a lost 200 with the Rust probe and reads the machine's identity on Rust", async () => {
    const w = world({ goForbidden: true });
    w.rust.native.pairRequest
      .mockResolvedValueOnce({ status: 202, body: "" })
      .mockRejectedValueOnce(Object.assign(new Error("pairing: the pairing stream is closed"), { code: "ERR_PEN_PAIR_REQUEST" }));
    w.rust.native.readFirstFrame.mockResolvedValueOnce(JSON.stringify({
      type: "phone_hello", environmentId: "env-1", label: "Mac", phoneId: "abcdefghijklmnopqrstuvwxyz",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "2.0.0" },
    }));
    const { client, targets } = controller(w);
    expect(await client.pair(qr)).toEqual({ tag: "paired", deviceId: null, machineNodeId: nodeId });
    expect(await client.identified()).toBe("completed");
    expect(w.rust.native.pairProbe).toHaveBeenCalledWith(expect.objectContaining({ nodeId, path: "/ws", relays: [relay] }));
    expect(w.rust.native.readFirstFrame).toHaveBeenCalledOnce();
    expect(targets[0]).toMatchObject({ environmentId: "env-1", label: "Mac" });
    expect(w.goLoads).toBe(0);
  });
});
