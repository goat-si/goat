import { describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  openSocket: vi.fn(), cancelOpen: vi.fn(async () => {}), sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}), onSocketMessage: vi.fn(), onSocketClose: vi.fn(),
  onTransportActivity: vi.fn((_id: string, _listener: (event: { socketId: string }) => void) => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
}));
// The socket double as the Rust transport adapter (mobile Pen L3-A: every Pen socket runs on Rust).
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: async () => ({
    ...native,
    compiledRelays: () => ["wss://relay.example"],
    socketPath: async () => "direct",
    forgetNodeRelayWinner: async () => {},
  }),
}));
import { readPhoneHello } from "@goat2/client/phone-hello";
import { RECONNECT_HEALTHY_RESET_MS } from "@goat2/client";
import { createMobileSocketGovernor } from "./mobile-socket-governor";
import {
  PenSocket,
  observePenInput,
  MAX_UNGOVERNED_PEN_SOCKET_NODES,
  forgetPenSocketNodeState,
  getPenSocketBackoff,
  getPenSocketReconnectDelayMs,
  getUngovernedPenSocketNodeCount,
  resetPenSocketBackoffOnNetworkChange,
} from "./penSocket";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
function setup() {
  const dial = deferred<string>();
  const started = deferred<void>();
  const opened = deferred<void>();
  const messages: Array<(event: { socketId: string; text: string }) => void> = [];
  const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void> = [];
  native.openSocket.mockReset().mockImplementation(() => { started.resolve(); return dial.promise; });
  native.cancelOpen.mockClear(); native.sendText.mockClear(); native.closeSocket.mockClear();
  native.onSocketMessage.mockImplementation((_id, callback) => { messages.push(callback); return { remove() {} }; });
  native.onSocketClose.mockImplementation((_id, callback) => { closes.push(callback); return { remove() {} }; });
  const socket = new PenSocket({ nodeId: "node", noisePub: "pub", relays: ["wss://relay.example", "wss://unlisted.example"], loadNoiseKey: async () => "key" });
  const events: Array<unknown> = [];
  socket.addEventListener("open", () => opened.resolve());
  for (const type of ["open", "message", "close", "error"] as const) socket.addEventListener(type, (event) => events.push(event));
  return { dial, started: started.promise, opened: opened.promise, socket, events, messages, closes };
}

describe("PenSocket", () => {
  it("dials a relay-less machine on its direct addresses and a v1 machine exactly as before", async () => {
    native.openSocket.mockReset().mockImplementation(async () => "socket");
    const relayless = new PenSocket({ nodeId: "node", noisePub: "pub", relays: ["wss://unlisted.example"], direct: ["100.101.1.2:47021"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(native.openSocket).toHaveBeenCalledOnce());
    expect(native.openSocket.mock.calls[0]![0]).toMatchObject({ relays: [], direct: ["100.101.1.2:47021"] });
    relayless.close(1000, "");
    native.openSocket.mockClear();
    const v1 = new PenSocket({ nodeId: "node", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(native.openSocket).toHaveBeenCalledOnce());
    expect(native.openSocket.mock.calls[0]![0]).not.toHaveProperty("direct");
    v1.close(1000, "");
  });

  it("opens using the phone key and delivers messages and a clean close", async () => {
    const t = setup();
    expect(() => t.socket.send("early")).toThrow("INVALID_STATE_ERR");
    await t.started;
    expect(native.openSocket).toHaveBeenCalledWith(expect.objectContaining({ noiseKey: "key", nodeId: "node", path: "/ws", service: "goat2", requestId: expect.any(String) }));
    expect(native.openSocket.mock.calls[0]![0].relays).toEqual(["wss://relay.example"]);
    t.dial.resolve("socket"); await t.opened;
    expect(t.socket.readyState).toBe(1);
    t.socket.send("hello"); expect(native.sendText).toHaveBeenCalledWith("socket", "hello");
    t.socket.send(new TextEncoder().encode("안녕"));
    expect(native.sendText).toHaveBeenLastCalledWith("socket", "안녕");
    t.messages[0]!({ socketId: "socket", text: "reply" });
    t.closes[0]!({ socketId: "socket", code: 1000, reason: "done", clean: true });
    expect(t.events).toEqual([{ type: "open" }, { type: "message", data: "reply" }, { type: "close", code: 1000, reason: "done", wasClean: true }]);
    // CLOSED: dropped silently, as a browser WebSocket does (cc-02 review S2 finding 1).
    native.sendText.mockClear();
    expect(() => t.socket.send("late")).not.toThrow();
    expect(native.sendText).not.toHaveBeenCalled();
  });
  it("drops data sent while CLOSING instead of throwing", async () => {
    const t = setup(); await t.started; t.dial.resolve("socket"); await t.opened;
    t.socket.close(1000, "bye");
    expect(t.socket.readyState).toBe(2);
    native.sendText.mockClear();
    expect(() => t.socket.send("during teardown")).not.toThrow();
    expect(native.sendText).not.toHaveBeenCalled();
  });
  it("delivers no message after close() started, as a browser WebSocket in CLOSING", async () => {
    const t = setup(); await t.started; t.dial.resolve("socket"); await t.opened;
    t.socket.close(1000, "bye");
    // The native side can still flush a frame before its close event arrives (a race loser or an evicted slot).
    t.messages[0]!({ socketId: "socket", text: "late" });
    t.closes[0]!({ socketId: "socket", code: 1000, reason: "bye", clean: true });
    expect(t.events).toEqual([{ type: "open" }, { type: "close", code: 1000, reason: "bye", wasClean: true }]);
  });
  it("delivers no message when an open listener closes the socket synchronously", async () => {
    const t = setup();
    t.socket.addEventListener("open", () => t.socket.close(1000, "not needed"));
    await t.started; t.dial.resolve("socket"); await t.opened;
    expect(t.socket.readyState).toBe(2);
    expect(native.closeSocket).toHaveBeenCalledWith("socket", 1000, "not needed");
    // Native flushes the frames it queued before listeners attached.
    for (const deliver of t.messages) deliver({ socketId: "socket", text: "queued" });
    for (const close of t.closes) close({ socketId: "socket", code: 1000, reason: "not needed", clean: true });
    expect(t.events).toEqual([{ type: "open" }, { type: "close", code: 1000, reason: "not needed", wasClean: true }]);
  });
  it("reports unclean closes", async () => {
    const t = setup(); await t.started; t.dial.resolve("socket"); await t.opened;
    t.closes[0]!({ socketId: "socket", code: 1006, reason: "", clean: false, error: "lost" });
    expect(t.events.at(-1)).toMatchObject({ type: "close", code: 1006, wasClean: false });
  });
  it("takes transport activity for its own socket only, while open, and unsubscribes when it finishes (P12-9)", async () => {
    const heartbeats = new Set<(event: { socketId: string }) => void>();
    // A facade that hands every heartbeat to every socket: PenSocket itself keeps only its own.
    native.onTransportActivity.mockImplementation((_id: string, listener: (event: { socketId: string }) => void) => {
      heartbeats.add(listener);
      return { remove: () => { heartbeats.delete(listener); } };
    });
    const emit = (socketId: string) => { for (const listener of [...heartbeats]) listener({ socketId }); };
    const t = setup(); await t.started; t.dial.resolve("socket"); await t.opened;
    expect(native.onTransportActivity).toHaveBeenLastCalledWith("socket", expect.any(Function));
    const activity: unknown[] = [];
    t.socket.addEventListener("activity", (event) => activity.push(event));
    emit("other-socket");
    emit("socket");
    expect(activity).toEqual([{ type: "activity" }]);
    t.socket.close(1000, "bye");
    emit("socket");
    expect(activity).toHaveLength(1);
    t.closes[0]!({ socketId: "socket", code: 1000, reason: "bye", clean: true });
    expect(heartbeats.size).toBe(0);
    native.onTransportActivity.mockImplementation(() => ({ remove() {} }));
  });
  it("cancels a connecting dial, emits one close, and closes a late socket", async () => {
    const t = setup(); await t.started;
    const requestId = native.openSocket.mock.calls[0]![0].requestId;
    t.socket.close(); expect(native.cancelOpen).toHaveBeenCalledWith(requestId);
    await Promise.resolve();
    expect(t.events).toEqual([{ type: "close", code: 1000, reason: "", wasClean: true }]);
    t.dial.resolve("late"); await Promise.resolve();
    expect(native.closeSocket).toHaveBeenCalledWith("late", 1000, "");
    expect(t.events).toHaveLength(1);
  });
  it("does not dial if closed while loading the key", async () => {
    const key = deferred<string>();
    native.openSocket.mockClear(); native.cancelOpen.mockClear();
    const socket = new PenSocket({ nodeId: "node", noisePub: "pub", relays: ["relay"], loadNoiseKey: () => key.promise });
    const close = vi.fn(); socket.addEventListener("close", close);
    socket.close(); key.resolve("key"); await Promise.resolve();
    expect(close).toHaveBeenCalledOnce();
    expect(native.openSocket).not.toHaveBeenCalled();
    expect(native.cancelOpen).not.toHaveBeenCalled();
  });
it("carries the host's phone_hello to readPhoneHello and leaves the socket open", async () => {
    const t = setup();
    const hello = readPhoneHello(t.socket, { timeoutMs: 5000 });
    await t.started;
    t.dial.resolve("socket"); await t.opened;
    t.messages[0]!({ socketId: "socket", text: JSON.stringify({ type: "phone_hello", environmentId: "env-1", label: "Mac", phoneId: "paaaaaaaaaaaaaaaaaaaaaaaaa",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "v" } }) });
    await expect(hello).resolves.toEqual({ environmentId: "env-1", label: "Mac", phoneId: "paaaaaaaaaaaaaaaaaaaaaaaaa" });
    expect(t.socket.readyState).toBe(1);
  });
it("keeps the native error that failed the dial, so a 4401 refusal stays recognisable", async () => {
    const t = setup();
    await t.started;
    const hello = readPhoneHello(t.socket, { timeoutMs: 5000 });
    t.dial.reject(Object.assign(new Error("ERR_PEN_REFUSED: refused"), { code: "ERR_PEN_REFUSED" }));
    await expect(hello).rejects.toThrow("before phone_hello");
    expect((t.socket.failure as { code?: string }).code).toBe("ERR_PEN_REFUSED");
  });

  it("enforces <= 2 active sockets through MobileSocketGovernor when opening direct sockets", async () => {
    const gov = createMobileSocketGovernor();
    gov.setHomeMachine("home-node");
    let seq = 0;
    native.openSocket.mockReset().mockImplementation(async () => `native-sock-${++seq}`);
    native.closeSocket.mockClear();
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation(() => ({ remove() {} }));

    const home = new PenSocket({
      nodeId: "home-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      role: "home",
      routeKind: "relay",
    });
    const direct1 = new PenSocket({
      nodeId: "machine-1",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      role: "direct",
      routeKind: "lan",
    });
    expect(gov.getActiveSocketCount()).toBe(2);

    const direct2 = new PenSocket({
      nodeId: "machine-2",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      role: "direct",
      routeKind: "relay",
    });
    // Opening a 2nd direct socket evicted direct1, keeping active sockets strictly <= 2.
    expect(gov.getActiveSocketCount()).toBe(2);
    expect(direct1.readyState).toBeGreaterThanOrEqual(2);
    expect(gov.getActiveNodeIds()).toEqual(["home-node", "machine-2"]);

    home.close();
    direct2.close();
    gov.dispose();
  });

  it("forwards purpose: 'pairing' to native openSocket for short-lived pairing identity reads", async () => {
    native.openSocket.mockReset().mockResolvedValueOnce("pair-sock");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation(() => ({ remove() {} }));
    const opened = deferred<void>();
    const socket = new PenSocket({
      nodeId: "pair-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      purpose: "pairing",
      loadNoiseKey: async () => "key",
    });
    socket.addEventListener("open", () => opened.resolve());
    await opened.promise;
    expect(native.openSocket).toHaveBeenCalledWith(
      expect.objectContaining({ nodeId: "pair-node", purpose: "pairing" }),
    );
    socket.close();
  });

  it("wires reconnectBackoff through MobileSocketGovernor across open, flapping, healthy uptime, and network change", async () => {
    let clock = 10_000;
    const gov = createMobileSocketGovernor({ random: () => 1, now: () => clock });
    gov.setHomeMachine("backoff-node");
    const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void> = [];
    native.openSocket.mockReset().mockResolvedValue("sock-1");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((_id, callback) => {
      closes.push(callback);
      return { remove() {} };
    });

    const opened1 = deferred<void>();
    const sock1 = new PenSocket({
      nodeId: "backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => clock,
    });
    sock1.addEventListener("open", () => opened1.resolve());
    await opened1.promise;

    // Flapping disconnect (< 30s healthy) advances attempt 0 -> 1 with base ceiling 300ms.
    clock += 5_000;
    closes[0]!({ socketId: "sock-1", code: 1006, reason: "", clean: false, error: "drop" });
    expect(sock1.getBackoffAttempt()).toBe(1);
    expect(sock1.getReconnectDelayMs()).toBe(300);
    expect(gov.getBackoff("backoff-node").getAttempt()).toBe(1);

    // Second failure without healthy uptime escalates backoff ceiling 300 -> 600ms.
    native.openSocket.mockReset().mockRejectedValueOnce(new Error("dial failed"));
    const closed2 = deferred<void>();
    const sock2 = new PenSocket({
      nodeId: "backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => clock,
    });
    sock2.addEventListener("close", () => closed2.resolve());
    await closed2.promise;
    expect(sock2.getBackoffAttempt()).toBe(2);
    expect(sock2.getReconnectDelayMs()).toBe(600);

    // Healthy connection >= 30s resets backoff attempt back to 0 on disconnect.
    native.openSocket.mockReset().mockResolvedValueOnce("sock-3");
    const opened3 = deferred<void>();
    const sock3 = new PenSocket({
      nodeId: "backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => clock,
    });
    sock3.addEventListener("open", () => opened3.resolve());
    await opened3.promise;
    clock += RECONNECT_HEALTHY_RESET_MS;
    closes.at(-1)!({ socketId: "sock-3", code: 1006, reason: "", clean: false, error: "reset" });
    expect(sock3.getReconnectDelayMs()).toBe(300);
    expect(sock3.getBackoffAttempt()).toBe(1);

    // Network change resets backoff immediately.
    sock3.resetOnNetworkChange();
    expect(sock3.getBackoffAttempt()).toBe(0);
    expect(gov.getBackoff("backoff-node").getAttempt()).toBe(0);
    gov.dispose();
  });

  it("tracks per-node reconnectBackoff when PenSocket runs ungoverned", async () => {
    const nodeId = "ungoverned-backoff-node";
    resetPenSocketBackoffOnNetworkChange(nodeId);
    native.openSocket.mockReset().mockRejectedValueOnce(new Error("offline"));
    const closed = deferred<void>();
    const socket = new PenSocket({
      nodeId,
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
    });
    socket.addEventListener("close", () => closed.resolve());
    await closed.promise;

    expect(getPenSocketBackoff(nodeId).getAttempt()).toBe(1);
    const nextDelay = getPenSocketReconnectDelayMs(nodeId);
    expect(nextDelay).toBeGreaterThanOrEqual(0);
    expect(nextDelay).toBeLessThanOrEqual(600);
    expect(getPenSocketBackoff(nodeId).getAttempt()).toBe(2);

    resetPenSocketBackoffOnNetworkChange(nodeId);
    expect(getPenSocketBackoff(nodeId).getAttempt()).toBe(0);
  });

  it("records a 60s OverCap backoff floor on MobileSocketGovernor for ERR_PEN_OVER_CAP dial refusal and 4430 close", async () => {
    let nowMs = 10_000;
    const gov = createMobileSocketGovernor({ now: () => nowMs, random: () => 0.5 });

    // 1. Dial refusal with ERR_PEN_OVER_CAP
    const dialErr = Object.assign(
      new Error("ERR_PEN_OVER_CAP: relay metered allowance reached (4430)"),
      { code: "ERR_PEN_OVER_CAP" },
    );
    const dialClosed = deferred<void>();
    native.openSocket.mockReset().mockRejectedValueOnce(dialErr);
    const dialSocket = new PenSocket({
      nodeId: "capped-dial-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      role: "direct",
      routeKind: "relay",
    });
    dialSocket.addEventListener("close", () => dialClosed.resolve());
    await dialClosed.promise;
    expect(dialSocket.readyState).toBe(3);
    expect(gov.getOverCapUntilMs("capped-dial-node")).toBe(70_000);
    expect(dialSocket.getReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);
    expect(getPenSocketReconnectDelayMs("capped-dial-node", gov)).toBeGreaterThanOrEqual(60_000);
    expect(gov.getReconnectDelayMs("capped-dial-node")).toBeGreaterThanOrEqual(60_000);

    // 2. Live socket closed with relay code 4430 (OverCap)
    const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void> = [];
    native.openSocket.mockReset().mockResolvedValueOnce("live-cap-sock");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((_id: string, cb: (event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void) => {
      closes.push(cb);
      return { remove() {} };
    });
    const opened = deferred<void>();
    const liveSocket = new PenSocket({
      nodeId: "capped-close-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      role: "direct",
      routeKind: "relay",
    });
    liveSocket.addEventListener("open", () => opened.resolve());
    await opened.promise;
    closes[0]!({ socketId: "live-cap-sock", code: 4430, reason: "ERR_PEN_OVER_CAP", clean: true });
    expect(liveSocket.readyState).toBe(3);
    expect(gov.getOverCapUntilMs("capped-close-node")).toBe(70_000);
    expect(liveSocket.getReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);
    expect(gov.getReconnectDelayMs("capped-close-node")).toBeGreaterThanOrEqual(60_000);

    // After 60s elapses, OverCap floor clears cleanly.
    nowMs = 75_000;
    expect(gov.getOverCapUntilMs("capped-close-node")).toBeNull();
    expect(gov.getReconnectDelayMs("capped-close-node")).toBeLessThan(60_000);
    gov.dispose();
  });

  it("enforces the 60s OverCap backoff floor on PenSocket.getReconnectDelayMs() even when ungoverned and before error listeners return", async () => {
    let nowMs = 50_000;
    const dialNode = "ungoverned-overcap-dial";
    const closeNode = "ungoverned-overcap-close";
    resetPenSocketBackoffOnNetworkChange(dialNode);
    resetPenSocketBackoffOnNetworkChange(closeNode);

    // 1. Dial refusal with ERR_PEN_OVER_CAP while ungoverned (default cap-disabled mobile build)
    const dialErr = Object.assign(
      new Error("ERR_PEN_OVER_CAP: relay metered allowance reached (4430)"),
      { code: "ERR_PEN_OVER_CAP" },
    );
    native.openSocket.mockReset().mockRejectedValueOnce(dialErr);
    let delayObservedOnErrorEvent = -1;
    const dialClosed = deferred<void>();
    const dialSocket = new PenSocket({
      nodeId: dialNode,
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      now: () => nowMs,
    });
    dialSocket.addEventListener("error", () => {
      delayObservedOnErrorEvent = dialSocket.getReconnectDelayMs();
    });
    dialSocket.addEventListener("close", () => dialClosed.resolve());
    await dialClosed.promise;
    expect(delayObservedOnErrorEvent).toBeGreaterThanOrEqual(60_000);
    expect(dialSocket.getReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);

    // 2. Live socket closed with 4430 while ungoverned
    const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void> = [];
    native.openSocket.mockReset().mockResolvedValueOnce("ungoverned-cap-sock");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((_id: string, cb: (event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void) => {
      closes.push(cb);
      return { remove() {} };
    });
    const opened = deferred<void>();
    let delayObservedOnCloseEvent = -1;
    const liveSocket = new PenSocket({
      nodeId: closeNode,
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      now: () => nowMs,
    });
    liveSocket.addEventListener("open", () => opened.resolve());
    liveSocket.addEventListener("close", () => {
      delayObservedOnCloseEvent = liveSocket.getReconnectDelayMs();
    });
    await opened.promise;
    closes[0]!({
      socketId: "ungoverned-cap-sock",
      code: 4430,
      reason: "ERR_PEN_OVER_CAP: relay metered allowance reached",
      clean: true,
    });
    expect(delayObservedOnCloseEvent).toBeGreaterThanOrEqual(60_000);
    expect(liveSocket.getReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);
  });

  it("returns null from peekReconnectDelayMs() on non-OverCap disconnects without advancing backoff (governed and ungoverned)", async () => {
    let nowMs = 10_000;
    const gov = createMobileSocketGovernor({ now: () => nowMs, random: () => 1 });
    const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void> = [];
    native.openSocket.mockReset().mockResolvedValueOnce("noncap-gov-sock");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((_id: string, cb: (event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void) => {
      closes.push(cb);
      return { remove() {} };
    });

    // 1. Governed non-OverCap unclean 1006 close
    const opened = deferred<void>();
    const govCloseSock = new PenSocket({
      nodeId: "noncap-gov-close",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => nowMs,
    });
    govCloseSock.addEventListener("open", () => opened.resolve());
    await opened.promise;
    closes[0]!({ socketId: "noncap-gov-sock", code: 1006, reason: "", clean: false, error: "drop" });
    expect(govCloseSock.isOverCap).toBe(false);
    expect(govCloseSock.peekReconnectDelayMs()).toBeNull();
    expect(govCloseSock.getBackoffAttempt()).toBe(1);
    // Repeated peeks must stay null and never advance backoff.
    expect(govCloseSock.peekReconnectDelayMs()).toBeNull();
    expect(govCloseSock.peekReconnectDelayMs()).toBeNull();
    expect(govCloseSock.getBackoffAttempt()).toBe(1);
    expect(govCloseSock.getReconnectDelayMs()).toBe(300);
    expect(govCloseSock.getBackoffAttempt()).toBe(1);

    // 2. Governed non-OverCap dial failure
    native.openSocket.mockReset().mockRejectedValueOnce(new Error("dial failed"));
    const dialClosed = deferred<void>();
    const govDialSock = new PenSocket({
      nodeId: "noncap-gov-dial",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => nowMs,
    });
    govDialSock.addEventListener("close", () => dialClosed.resolve());
    await dialClosed.promise;
    expect(govDialSock.isOverCap).toBe(false);
    expect(govDialSock.peekReconnectDelayMs()).toBeNull();
    expect(govDialSock.getBackoffAttempt()).toBe(1);
    expect(govDialSock.peekReconnectDelayMs()).toBeNull();
    expect(govDialSock.getBackoffAttempt()).toBe(1);

    // 3. Ungoverned non-OverCap 1006 close and dial failure
    const ungovernedNode = "noncap-ungoverned-node";
    resetPenSocketBackoffOnNetworkChange(ungovernedNode);
    native.openSocket.mockReset().mockRejectedValueOnce(new Error("offline"));
    const ungovernedClosed = deferred<void>();
    const ungovernedSock = new PenSocket({
      nodeId: ungovernedNode,
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      now: () => nowMs,
    });
    ungovernedSock.addEventListener("close", () => ungovernedClosed.resolve());
    await ungovernedClosed.promise;
    expect(ungovernedSock.isOverCap).toBe(false);
    expect(ungovernedSock.peekReconnectDelayMs()).toBeNull();
    expect(ungovernedSock.getBackoffAttempt()).toBe(1);
    expect(ungovernedSock.peekReconnectDelayMs()).toBeNull();
    expect(ungovernedSock.getBackoffAttempt()).toBe(1);

    gov.dispose();
  });

  it("returns remaining OverCap delay from peekReconnectDelayMs() and clears to null once expired (governed and ungoverned)", async () => {
    let nowMs = 20_000;
    const gov = createMobileSocketGovernor({ now: () => nowMs, random: () => 0.5 });

    // 1. Governed OverCap 4430 close (even without passing `now` to PenSocket)
    const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void> = [];
    native.openSocket.mockReset().mockResolvedValueOnce("peek-cap-gov-sock");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((_id: string, cb: (event: { socketId: string; code: number; reason: string; clean: boolean; error?: string }) => void) => {
      closes.push(cb);
      return { remove() {} };
    });
    const openedGov = deferred<void>();
    const govCapSock = new PenSocket({
      nodeId: "peek-cap-gov-close",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
    });
    govCapSock.addEventListener("open", () => openedGov.resolve());
    await openedGov.promise;
    closes[0]!({ socketId: "peek-cap-gov-sock", code: 4430, reason: "ERR_PEN_OVER_CAP", clean: true });
    expect(govCapSock.isOverCap).toBe(true);
    expect(govCapSock.peekReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);
    const attemptAfterCap = govCapSock.getBackoffAttempt();
    expect(govCapSock.peekReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);
    expect(govCapSock.getBackoffAttempt()).toBe(attemptAfterCap);

    // Network path change resets backoff attempt to 0 while keeping active OverCap window enforced until expiry.
    govCapSock.resetOnNetworkChange();
    expect(govCapSock.getBackoffAttempt()).toBe(0);
    expect(govCapSock.peekReconnectDelayMs()).toBeGreaterThanOrEqual(60_000);

    // Once the 60s OverCap window expires, peekReconnectDelayMs() drops cleanly to null.
    nowMs = 80_000;
    expect(govCapSock.peekReconnectDelayMs()).toBeNull();

    // 2. Ungoverned OverCap ERR_PEN_OVER_CAP dial failure counts down and expires to null
    let ungovernedNow = 30_000;
    const dialErr = Object.assign(
      new Error("ERR_PEN_OVER_CAP: relay metered allowance reached (4430)"),
      { code: "ERR_PEN_OVER_CAP" },
    );
    native.openSocket.mockReset().mockRejectedValueOnce(dialErr);
    const dialClosed = deferred<void>();
    const ungovernedCapSock = new PenSocket({
      nodeId: "peek-cap-ungoverned-dial",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      now: () => ungovernedNow,
    });
    ungovernedCapSock.addEventListener("close", () => dialClosed.resolve());
    await dialClosed.promise;
    expect(ungovernedCapSock.isOverCap).toBe(true);
    expect(ungovernedCapSock.peekReconnectDelayMs()).toBe(60_000);
    const ungovernedAttempt = ungovernedCapSock.getBackoffAttempt();
    ungovernedNow = 55_000;
    expect(ungovernedCapSock.peekReconnectDelayMs()).toBe(35_000);
    expect(ungovernedCapSock.getBackoffAttempt()).toBe(ungovernedAttempt);
    ungovernedNow = 90_000;
    expect(ungovernedCapSock.peekReconnectDelayMs()).toBeNull();

    gov.dispose();
  });

  it("suppresses sendText rejection caused by a concurrent app-initiated close()", async () => {
    const t = setup();
    await t.started;
    t.dial.resolve("socket");
    await t.opened;

    let rejectSend!: (error: unknown) => void;
    native.sendText.mockImplementationOnce(
      () => new Promise<void>((_resolve, reject) => { rejectSend = reject; }),
    );
    t.socket.send("in-flight");
    t.socket.close(1000, "governor-evicted");
    rejectSend(new Error("ERR_PEN_SEND: context canceled"));
    await Promise.resolve();
    await Promise.resolve();

    // No spurious error or 1006 close emitted; native clean close still finishes cleanly.
    expect(t.events.some((event) => (event as { type?: string }).type === "error")).toBe(false);
    t.closes[0]!({ socketId: "socket", code: 1000, reason: "governor-evicted", clean: true });
    expect(t.events.at(-1)).toMatchObject({
      type: "close",
      code: 1000,
      reason: "governor-evicted",
      wasClean: true,
    });
  });
});

describe("PenSocket resume race", () => {
  it("dials a racing socket beside the open one and takes its governor slot only after the old one closes", async () => {
    let dials = 0;
    const closes = new Map<string, (event: { socketId: string; code: number; reason: string; clean: boolean }) => void>();
    native.openSocket.mockReset().mockImplementation(async () => `native-${++dials}`);
    native.closeSocket.mockReset().mockImplementation((async (...args: Array<unknown>) => {
      const [id, code, reason] = args as [string, number, string];
      closes.get(id)?.({ socketId: id, code, reason, clean: true });
    }) as never);
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((id: string, callback: (event: { socketId: string; code: number; reason: string; clean: boolean }) => void) => {
      closes.set(id, callback);
      return { remove() {} };
    });
    const governor = createMobileSocketGovernor();
    governor.setHomeMachine("node");
    const options = { nodeId: "node", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key", governor };
    const old = new PenSocket(options);
    await vi.waitFor(() => expect(old.readyState).toBe(1));
    const oldId = governor.getSnapshot().homeSocket?.socketId;
    const racer = new PenSocket({ ...options, racing: true });
    await vi.waitFor(() => expect(racer.readyState).toBe(1));
    expect(native.openSocket.mock.calls[0]![0]).not.toHaveProperty("racer");
    expect(native.openSocket.mock.calls[1]![0]).toMatchObject({ racer: true });
    expect(old.readyState).toBe(1);
    expect(native.closeSocket).not.toHaveBeenCalled();
    expect(governor.getActiveSocketCount()).toBe(2);
    expect(governor.getSnapshot().homeSocket?.socketId).toBe(oldId);

    old.close(1000, "");
    await vi.waitFor(() => expect(old.readyState).toBe(3));
    const snapshot = governor.getSnapshot();
    expect(snapshot.racingSocket).toBeNull();
    expect(snapshot.homeSocket?.socketId).not.toBe(oldId);
    expect(governor.getActiveSocketCount()).toBe(1);
    racer.close(1000, "");
    await vi.waitFor(() => expect(governor.getActiveSocketCount()).toBe(0));
  });

  it("snapshots listeners during dispatch and isolates exceptions so cleanup listeners still run", async () => {
    const t = setup();
    await t.started;
    t.dial.resolve("socket");
    await t.opened;

    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const secondClose = vi.fn();
    const addedDuringDispatch = vi.fn();
    t.socket.addEventListener("close", () => {
      t.socket.addEventListener("close", addedDuringDispatch);
      throw new Error("boom in early close listener");
    });
    t.socket.addEventListener("close", secondClose);

    expect(() =>
      t.closes[0]!({ socketId: "socket", code: 1006, reason: "lost", clean: false }),
    ).not.toThrow();
    expect(secondClose).toHaveBeenCalledOnce();
    expect(addedDuringDispatch).not.toHaveBeenCalled();
    consoleError.mockRestore();
  });

  it("bounds module-level ungoverned node maps to MAX_UNGOVERNED_PEN_SOCKET_NODES and forgets unpaired nodes", async () => {
    const prefix = "bounded-node-test-";
    const total = MAX_UNGOVERNED_PEN_SOCKET_NODES + 40;
    for (let i = 0; i < total; i += 1) {
      getPenSocketBackoff(`${prefix}${i}`);
    }
    expect(getUngovernedPenSocketNodeCount().backoffs).toBeLessThanOrEqual(
      MAX_UNGOVERNED_PEN_SOCKET_NODES,
    );

    const trackedNode = `${prefix}${total - 1}`;
    const backoffBefore = getPenSocketBackoff(trackedNode);
    backoffBefore.onDisconnected(1000);
    backoffBefore.nextDelayMs();
    expect(backoffBefore.getAttempt()).toBeGreaterThan(0);

    forgetPenSocketNodeState(trackedNode);
    const backoffAfter = getPenSocketBackoff(trackedNode);
    expect(backoffAfter).not.toBe(backoffBefore);
    expect(backoffAfter.getAttempt()).toBe(0);
    forgetPenSocketNodeState(trackedNode);
  });
});

it("binds an accepted input to its machine, thread and command and removes the observer", async () => {
  const t = setup();
  await t.started;
  t.dial.resolve("speech-receipt");
  await t.opened;
  const accept = vi.fn();
  const dispose = observePenInput("node", "owned", "voice-key", accept);
  const line = { type: "input.accepted", inputId: "input", clientRequestId: "voice-key" };
  const emit = (frame: object) => t.messages[0]!({ socketId: "speech-receipt", text: JSON.stringify(frame) });
  emit({ type: "thread_event", threadId: "other", line });
  emit({ type: "thread_event", threadId: "owned", machine: { nodeId: "elsewhere" }, line });
  emit({ type: "thread_event", threadId: "owned", line: { ...line, clientRequestId: "typed" } });
  expect(accept).not.toHaveBeenCalled();
  emit({ type: "thread_event_batch", threadId: "owned", lines: [line] });
  expect(accept).toHaveBeenCalledWith("input");
  dispose();
  emit({ type: "thread_event", threadId: "owned", line });
  expect(accept).toHaveBeenCalledOnce();
  t.socket.close(1000, "");
});

describe("PenSocket listener deduplication, background upgrade re-check, and racing backoff preservation", () => {
  it("deduplicates identical addEventListener registrations and clears listeners after close", async () => {
    const t = setup();
    const onMessage = vi.fn();
    t.socket.addEventListener("message", onMessage);
    t.socket.addEventListener("message", onMessage);
    await t.started;
    t.dial.resolve("sock-dedup");
    await t.opened;
    t.messages[0]!({ socketId: "sock-dedup", text: "ping" });
    expect(onMessage).toHaveBeenCalledTimes(1);
    t.closes[0]!({ socketId: "sock-dedup", code: 1000, reason: "done", clean: true });
    // Registering on an already-closed socket is a no-op.
    const lateListener = vi.fn();
    t.socket.addEventListener("close", lateListener);
    expect(lateListener).not.toHaveBeenCalled();
  });

  it("aborts a preferDirect upgrade dial if the app moves to background while loading the noise key", async () => {
    const key = deferred<string>();
    let foreground = true;
    native.openSocket.mockReset().mockImplementation(async () => "should-not-open");
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation(() => ({ remove() {} }));
    const upgrade = new PenSocket({
      nodeId: "node-upgrade-bg-race",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      preferDirect: true,
      isForeground: () => foreground,
      loadNoiseKey: () => key.promise,
    });
    foreground = false;
    key.resolve("key");
    await vi.waitFor(() => expect(upgrade.readyState).toBe(3));
    expect(native.openSocket).not.toHaveBeenCalled();
  });

  it("preserves healthy uptime when a racing replacement loses cleanly and restores healthy uptime when a winning racer survives primary close", async () => {
    let clock = 10_000;
    const gov = createMobileSocketGovernor({ random: () => 1, now: () => clock });
    gov.setHomeMachine("race-backoff-node");
    const closes = new Map<string, (event: { socketId: string; code: number; reason: string; clean: boolean }) => void>();
    let seq = 0;
    native.openSocket.mockReset().mockImplementation(async () => `sock-race-${++seq}`);
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((id: string, cb: (event: { socketId: string; code: number; reason: string; clean: boolean }) => void) => {
      closes.set(id, cb);
      return { remove() {} };
    });

    // Establish an elevated backoff attempt (attempt = 1) first.
    gov.getBackoff("race-backoff-node").nextDelayMs();
    expect(gov.getBackoff("race-backoff-node").getAttempt()).toBe(1);

    // Primary opens at t=10_000.
    const primary = new PenSocket({
      nodeId: "race-backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => clock,
    });
    await vi.waitFor(() => expect(primary.readyState).toBe(1));

    // At t=35_000 (25s healthy), an upgrade/racing socket opens and loses cleanly at t=36_000.
    clock = 35_000;
    const loser = new PenSocket({
      nodeId: "race-backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      racing: true,
      preferDirect: true,
      now: () => clock,
    });
    await vi.waitFor(() => expect(loser.readyState).toBe(1));
    clock = 36_000;
    closes.get("sock-race-2")!({ socketId: "sock-race-2", code: 1000, reason: "not-better", clean: true });

    // Primary stays healthy until t=45_000 (35s since primary opened >= 30s!) then drops:
    // backoff MUST reset to attempt 0 before computing the next delay (300 ms, not 600 ms).
    clock = 45_000;
    closes.get("sock-race-1")!({ socketId: "sock-race-1", code: 1006, reason: "drop", clean: false });
    expect(primary.getReconnectDelayMs()).toBe(300);
    expect(gov.getBackoff("race-backoff-node").getAttempt()).toBe(1);

    // Now test the winner-survives case: elevate attempt=2, primary2 opens, racer wins, primary2 closes, winner stays healthy >=30s!
    gov.getBackoff("race-backoff-node").nextDelayMs();
    expect(gov.getBackoff("race-backoff-node").getAttempt()).toBe(2);
    clock = 100_000;
    const primary2 = new PenSocket({
      nodeId: "race-backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => clock,
    });
    await vi.waitFor(() => expect(primary2.readyState).toBe(1));
    clock = 105_000;
    const winner = new PenSocket({
      nodeId: "race-backoff-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      racing: true,
      now: () => clock,
    });
    await vi.waitFor(() => expect(winner.readyState).toBe(1));
    // Primary2 closes as winner takes over.
    clock = 106_000;
    closes.get("sock-race-3")!({ socketId: "sock-race-3", code: 1000, reason: "replaced", clean: true });
    // Winner stays up for 35s (>= RECONNECT_HEALTHY_RESET_MS) then drops: backoff MUST reset to attempt 0 (300 ms, not 1200 ms)!
    clock = 140_000;
    closes.get("sock-race-4")!({ socketId: "sock-race-4", code: 1006, reason: "drop", clean: false });
    expect(winner.getReconnectDelayMs()).toBe(300);
    expect(gov.getBackoff("race-backoff-node").getAttempt()).toBe(1);
    gov.dispose();
  });

  it("keeps backoff intact when a racing dial fails beside a live socket and restores winner uptime when primary exits via fail()", async () => {
    let clock = 10_000;
    const gov = createMobileSocketGovernor({ random: () => 1, now: () => clock });
    gov.setHomeMachine("race-fail-node");
    const closes = new Map<string, (event: { socketId: string; code: number; reason: string; clean: boolean }) => void>();
    let seq = 0;
    native.openSocket.mockReset().mockImplementation(async () => `sock-fail-${++seq}`);
    native.sendText.mockReset().mockResolvedValue(undefined);
    native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
    native.onSocketClose.mockImplementation((id: string, cb: (event: { socketId: string; code: number; reason: string; clean: boolean }) => void) => {
      closes.set(id, cb);
      return { remove() {} };
    });

    // Elevate attempt=2 before opening primary.
    gov.getBackoff("race-fail-node").nextDelayMs();
    gov.getBackoff("race-fail-node").nextDelayMs();
    expect(gov.getBackoff("race-fail-node").getAttempt()).toBe(2);

    const primary = new PenSocket({
      nodeId: "race-fail-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      now: () => clock,
    });
    await vi.waitFor(() => expect(primary.readyState).toBe(1));

    // A racing replacement fails its dial while primary is open: must NOT advance backoff attempt!
    native.openSocket.mockRejectedValueOnce(new Error("transient race dial failure"));
    const failedRacer = new PenSocket({
      nodeId: "race-fail-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      racing: true,
      now: () => clock,
    });
    await vi.waitFor(() => expect(failedRacer.readyState).toBe(3));
    expect(gov.getBackoff("race-fail-node").getAttempt()).toBe(2);

    // Now a racing winner opens at t=20_000, and primary fails via sendText error (fail() path) at t=21_000.
    clock = 20_000;
    const winner = new PenSocket({
      nodeId: "race-fail-node",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      governor: gov,
      racing: true,
      now: () => clock,
    });
    await vi.waitFor(() => expect(winner.readyState).toBe(1));

    clock = 21_000;
    native.sendText.mockRejectedValueOnce(new Error("broken pipe"));
    primary.send("ping");
    await vi.waitFor(() => expect(primary.readyState).toBe(3));

    // Winner stays healthy >= 30s (t=55_000, 35s since t=20_000) then drops: backoff MUST reset to attempt 0 (300 ms)!
    clock = 55_000;
    closes.get("sock-fail-2")!({ socketId: "sock-fail-2", code: 1006, reason: "drop", clean: false });
    expect(winner.getReconnectDelayMs()).toBe(300);
    expect(gov.getBackoff("race-fail-node").getAttempt()).toBe(1);
    gov.dispose();
  });
});
