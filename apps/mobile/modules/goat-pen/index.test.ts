import { describe, expect, it, vi } from "vite-plus/test";

const mock = vi.hoisted(() => ({
  newIdentity: vi.fn().mockResolvedValue({ noiseKey: "A".repeat(43), noisePub: "A".repeat(43) }), openSocket: vi.fn().mockResolvedValue("socket"), pair: vi.fn().mockResolvedValue({}), noisePubFromKey: vi.fn(), closeSocket: vi.fn().mockResolvedValue(undefined), cancelOpen: vi.fn().mockResolvedValue(undefined),
  allowedRelays: vi.fn().mockResolvedValue(["wss://relay.example"]),
  listeners: new Map<string, (event: any) => void>(),
}));
vi.mock("expo", () => ({ requireNativeModule: () => ({
  ...mock,
  addListener: (name: string, listener: (event: any) => void) => { mock.listeners.set(name, listener); return { remove() { mock.listeners.delete(name); } }; },
}) }));
import { allowedRelays, newIdentity, openSocket, pair, noisePubFromKey, cancelOpen, onSocketMessage, onSocketClose, closeSocket } from "./index";
const options = { noiseKey: "A".repeat(43), nodeId: "node", noisePub: "A".repeat(43), relays: ["wss://relay"], service: "goat2", path: "/ws", timeoutMs: 1000, requestId: "r1" };
describe("Pen native wrapper", () => {
  it("returns the compiled native relay allowlist", async () => {
    await expect(allowedRelays()).resolves.toEqual(["wss://relay.example"]);
    expect(mock.allowedRelays).toHaveBeenCalled();
  });
  it("returns the native Noise identity and derives public keys", async () => {
    mock.noisePubFromKey.mockResolvedValueOnce("pub");
    await expect(newIdentity()).resolves.toEqual({ noiseKey: "A".repeat(43), noisePub: "A".repeat(43) });
    await expect(noisePubFromKey("A".repeat(43))).resolves.toBe("pub");
    expect(mock.noisePubFromKey).toHaveBeenCalledWith("A".repeat(43));
  });
  it("checks canonical base64url keys and invite length", () => {
    expect(() => noisePubFromKey("bad=" )).toThrow();
    expect(() => noisePubFromKey("A".repeat(42) + "B")).toThrow();
    expect(() => pair({ ...options, inviteSecret: "x" })).toThrow();
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).not.toThrow();
  });
  it("checks relays and timeout bounds", () => {
    expect(() => openSocket({ ...options, relays: [] })).toThrow();
    expect(() => openSocket({ ...options, relays: ["a\nb"] })).toThrow();
    for (const timeoutMs of [0, 120001, 1.5]) expect(() => openSocket({ ...options, timeoutMs })).toThrow();
    expect(() => openSocket(options)).not.toThrow();
  });
  it("rejects duplicate in-flight request ids across opens and permits reuse after settlement", async () => {
    let resolve!: (value: string) => void;
    mock.openSocket.mockReturnValueOnce(new Promise<string>((done) => { resolve = done; }));
    const pending = openSocket(options);
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).toThrow(/requestId/);
    await cancelOpen(options.requestId);
    expect(mock.cancelOpen).toHaveBeenCalledWith(options.requestId);
    resolve("socket"); await pending;
    mock.openSocket.mockResolvedValueOnce("again");
    await expect(openSocket(options)).resolves.toBe("again");
    expect(() => openSocket({ ...options, requestId: "" })).toThrow(/requestId/);
  });
  it("closes and reports overflow once, even when the native close follows", async () => {
    const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "overflow", text: "x".repeat(128 * 1024 * 1024 + 1)});
    const subscription = onSocketClose("overflow", close);
    await Promise.resolve(); await Promise.resolve();
    expect(mock.closeSocket).toHaveBeenCalledWith("overflow", 1009, "receive queue exceeded");
    mock.listeners.get("onSocketClose")!({socketId: "overflow", code: 1009, reason: "receive queue exceeded", clean: true});
    expect(close).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledWith(expect.objectContaining({clean: false, error: "socket message queue exceeded limit"}));
    subscription.remove();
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
});
