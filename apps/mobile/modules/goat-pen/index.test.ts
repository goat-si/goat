import { describe, expect, it, vi } from "vite-plus/test";

const mock = vi.hoisted(() => ({
  openSocket: vi.fn(), pair: vi.fn(), noisePubFromSecret: vi.fn(), closeSocket: vi.fn().mockResolvedValue(undefined),
  listeners: new Map<string, (event: any) => void>(),
}));
vi.mock("expo", () => ({ requireNativeModule: () => ({
  ...mock,
  addListener: (name: string, listener: (event: any) => void) => { mock.listeners.set(name, listener); return { remove() { mock.listeners.delete(name); } }; },
}) }));
import { openSocket, pair, noisePubFromSecret, onSocketMessage, onSocketClose } from "./index";
const options = { secret: "A".repeat(86), nodeId: "node", noisePub: "A".repeat(43), relays: ["wss://relay"], service: "goat2", path: "/ws", timeoutMs: 1000 };
describe("Pen native wrapper", () => {
  it("checks canonical base64url keys and invite length", () => {
    expect(() => noisePubFromSecret("bad=" )).toThrow();
    expect(() => noisePubFromSecret("A".repeat(85) + "B")).toThrow();
    expect(() => pair({ ...options, inviteSecret: "x" })).toThrow();
    expect(() => pair({ ...options, inviteSecret: "A".repeat(43) })).not.toThrow();
  });
  it("checks relays and timeout bounds", () => {
    expect(() => openSocket({ ...options, relays: [] })).toThrow();
    expect(() => openSocket({ ...options, relays: ["a\nb"] })).toThrow();
    for (const timeoutMs of [0, 120001, 1.5]) expect(() => openSocket({ ...options, timeoutMs })).toThrow();
    expect(() => openSocket(options)).not.toThrow();
  });
  it("closes and reports overflow before a message listener is attached", () => {
    const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "overflow", text: "x".repeat(8 * 1024 * 1024 + 1)});
    const subscription = onSocketClose("overflow", close);
    expect(mock.closeSocket).toHaveBeenCalledWith("overflow", 1009, "receive queue exceeded");
    expect(close).toHaveBeenCalledWith(expect.objectContaining({clean: false, error: "socket message queue exceeded limit"}));
    subscription.remove();
  });
  it("routes messages and closes by socket id", () => {
    const message = vi.fn(); const close = vi.fn();
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "early"});
    mock.listeners.get("onSocketClose")!({socketId: "one", code: 1000, reason: "", clean: true});
    const a = onSocketMessage("one", message); const b = onSocketClose("one", close);
    mock.listeners.get("onSocketMessage")!({socketId: "two", text: "ignore"});
    mock.listeners.get("onSocketMessage")!({socketId: "one", text: "hello"});
    mock.listeners.get("onSocketClose")!({socketId: "two", code: 1000, reason: "", clean: true});
    mock.listeners.get("onSocketClose")!({socketId: "one", code: 1000, reason: "", clean: true});
    expect(message).toHaveBeenCalledTimes(2); expect(close).toHaveBeenCalledTimes(2); a.remove(); b.remove();
  });
});
