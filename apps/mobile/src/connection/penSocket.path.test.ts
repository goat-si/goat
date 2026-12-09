import { describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  openSocket: vi.fn(), cancelOpen: vi.fn(async () => {}), sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}), onSocketMessage: vi.fn(), onSocketClose: vi.fn(),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
  socketPath: vi.fn(async (): Promise<"direct" | "relay" | ""> => "relay"),
}));
vi.mock("@goat/mobile-pen-native", () => native);
import { penPaths } from "./penPaths";
import { PenSocket } from "./penSocket";

function harness() {
  const closes: Array<(event: { socketId: string; code: number; reason: string; clean: boolean }) => void> = [];
  native.onSocketMessage.mockImplementation(() => ({ remove() {} }));
  native.onSocketClose.mockImplementation((_id: string, callback: (typeof closes)[number]) => {
    closes.push(callback);
    return { remove() {} };
  });
  return closes;
}

describe("PenSocket and the machine's path (Part 8 TS-4)", () => {
  it("records the winning path when a machine socket opens and clears it when it closes", async () => {
    const closes = harness();
    native.openSocket.mockReset().mockImplementation(async () => "socket-a");
    native.socketPath.mockReset().mockImplementation(async () => "direct");
    const socket = new PenSocket({ nodeId: "node-path", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(penPaths.get("node-path")).toMatchObject({ connected: true, path: "direct" }));
    expect(native.socketPath).toHaveBeenCalledWith("socket-a");
    closes[0]!({ socketId: "socket-a", code: 4404, reason: "", clean: false });
    expect(penPaths.get("node-path")).toMatchObject({ connected: false, path: null, failure: "node-offline" });
    expect(socket.readyState).toBe(3);
  });

  it("records how a dial that never opened failed", async () => {
    harness();
    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), { code: "ERR_PEN_REFUSED" });
    });
    new PenSocket({ nodeId: "node-refused", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(penPaths.get("node-refused").failure).toBe("not-listed"));
  });

  it("leaves pairing sockets out of the machine's path", async () => {
    harness();
    native.openSocket.mockReset().mockImplementation(async () => "socket-p");
    const socket = new PenSocket({ nodeId: "node-pairing", noisePub: "pub", relays: ["wss://relay.example"], purpose: "pairing", loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(socket.readyState).toBe(1));
    expect(penPaths.get("node-pairing").at).toBe(0);
  });
});
