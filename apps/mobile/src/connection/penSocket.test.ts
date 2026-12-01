import { describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  openSocket: vi.fn(), cancelOpen: vi.fn(async () => {}), sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}), onSocketMessage: vi.fn(), onSocketClose: vi.fn(),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
}));
vi.mock("@goat/mobile-pen-native", () => native);
import { readPhoneHello } from "@goat/client-runtime/goat2/phone-hello";
import { createMobileSocketGovernor } from "./mobile-socket-governor";
import { PenSocket } from "./penSocket";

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
  it("reports unclean closes", async () => {
    const t = setup(); await t.started; t.dial.resolve("socket"); await t.opened;
    t.closes[0]!({ socketId: "socket", code: 1006, reason: "", clean: false, error: "lost" });
    expect(t.events.at(-1)).toMatchObject({ type: "close", code: 1006, wasClean: false });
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
});
