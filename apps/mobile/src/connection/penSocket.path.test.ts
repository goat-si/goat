import { describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({
  openSocket: vi.fn(), cancelOpen: vi.fn(async () => {}), sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}), onSocketMessage: vi.fn(), onSocketClose: vi.fn(),
  onTransportActivity: vi.fn((_id: string, _listener: (event: { socketId: string }) => void) => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
  socketPath: vi.fn(async (): Promise<"direct" | "relay" | ""> => "relay"),
  forgetNodeRelayWinner: vi.fn(async (_nodeId: string) => {}),
}));
// The socket double as the Rust transport adapter (mobile Pen L3-A: every Pen socket runs on Rust).
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: async () => ({ ...native, compiledRelays: () => ["wss://relay.example"] }),
}));
import { penPaths } from "./penPaths";
import { PenSocket, getPenSocketBackoff, redialPenMachine } from "./penSocket";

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
  it("answers its session's path while open, and null before it knows or after close", async () => {
    const closes = harness();
    native.openSocket.mockReset().mockImplementation(async () => "socket-path-read");
    native.socketPath.mockReset().mockImplementation(async () => "relay");
    const socket = new PenSocket({ nodeId: "node-path-read", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    expect(await socket.penPath()).toBeNull();
    await vi.waitFor(() => expect(socket.readyState).toBe(1));
    expect(await socket.penPath()).toBe("relay");
    closes.at(-1)!({ socketId: "socket-path-read", code: 1000, reason: "", clean: true });
    expect(await socket.penPath()).toBeNull();

    native.openSocket.mockReset().mockImplementation(async () => "socket-path-unknown");
    native.socketPath.mockReset().mockImplementation(async () => "");
    const unknown = new PenSocket({ nodeId: "node-path-unknown", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(unknown.readyState).toBe(1));
    expect(await unknown.penPath()).toBeNull();
    unknown.close();
  });

  it("forgets the machine's relay winner before an upgrade dial (preferDirect), and never before a plain one", async () => {
    harness();
    const order: string[] = [];
    native.forgetNodeRelayWinner.mockReset().mockImplementation(async (nodeId: string) => void order.push(`forget:${nodeId}`));
    native.openSocket.mockReset().mockImplementation(async () => {
      order.push("open");
      return `socket-upgrade-${order.length}`;
    });
    const upgrade = new PenSocket({ nodeId: "node-upgrade", noisePub: "pub", relays: ["wss://relay.example"], racing: true, preferDirect: true, loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(upgrade.readyState).toBe(1));
    expect(order).toEqual(["forget:node-upgrade", "open"]);
    const plain = new PenSocket({ nodeId: "node-upgrade", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(plain.readyState).toBe(1));
    expect(order).toEqual(["forget:node-upgrade", "open", "open"]);
    upgrade.close();
    plain.close();
  });

  it("refuses an upgrade dial while the app is in the background", async () => {
    harness();
    native.forgetNodeRelayWinner.mockReset().mockResolvedValue(undefined);
    native.openSocket.mockReset().mockImplementation(async () => "socket-upgrade-background");
    const upgrade = new PenSocket({ nodeId: "node-upgrade-bg", noisePub: "pub", relays: ["wss://relay.example"], preferDirect: true, isForeground: () => false, loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(upgrade.readyState).toBe(3));
    // An upgrade dial never wakes the radio while the app is in the background: it fails before any native call.
    expect(native.openSocket).not.toHaveBeenCalled();
    expect(native.forgetNodeRelayWinner).not.toHaveBeenCalled();
    expect(String(upgrade.failure)).toContain("background");
    expect(getPenSocketBackoff("node-upgrade-bg").getAttempt()).toBe(0);
  });

  it("dials an upgrade anyway when forgetting the relay winner fails", async () => {
    harness();
    native.forgetNodeRelayWinner.mockReset().mockImplementation(async () => {
      throw new Error("native queue busy");
    });
    native.openSocket.mockReset().mockImplementation(async () => "socket-upgrade-failed-forget");
    const upgrade = new PenSocket({ nodeId: "node-upgrade-2", noisePub: "pub", relays: ["wss://relay.example"], preferDirect: true, loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(upgrade.readyState).toBe(1));
    upgrade.close();
  });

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

  it("tells its owner once when the machine answers that it no longer lists this phone", async () => {
    harness();
    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), { code: "ERR_PEN_REFUSED" });
    });
    const onNotListed = vi.fn();
    const socket = new PenSocket({ nodeId: "node-unlisted-hook", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key", onNotListed });
    await vi.waitFor(() => expect(penPaths.get("node-unlisted-hook").failure).toBe("not-listed"));
    socket.close();
    expect(onNotListed).toHaveBeenCalledTimes(1);
  });

  it("never reads a plain refusal, GOAT not registered or a 4401 close as a removal", async () => {
    const closes = harness();
    const onNotListed = vi.fn();
    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: refused (4401)"), { code: "ERR_PEN_REFUSED" });
    });
    new PenSocket({ nodeId: "node-plain-refusal", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key", onNotListed });
    await vi.waitFor(() => expect(penPaths.get("node-plain-refusal").failure).toBe("not-admitted"));

    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: GOAT is not registered right now"), { code: "ERR_PEN_REFUSED" });
    });
    new PenSocket({ nodeId: "node-unregistered", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key", onNotListed });
    await vi.waitFor(() => expect(penPaths.get("node-unregistered").failure).toBe("unregistered"));

    native.openSocket.mockReset().mockImplementation(async () => "socket-4401");
    const live = new PenSocket({ nodeId: "node-4401", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key", onNotListed });
    await vi.waitFor(() => expect(live.readyState).toBe(1));
    closes.at(-1)!({ socketId: "socket-4401", code: 4401, reason: "", clean: false });
    expect(penPaths.get("node-4401").failure).toBe("not-admitted");

    expect(onNotListed).not.toHaveBeenCalled();
  });

  it("leaves a pairing socket's refusal to the machine store", async () => {
    harness();
    native.openSocket.mockReset().mockImplementation(async () => {
      throw Object.assign(new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: no longer listed"), { code: "ERR_PEN_REFUSED" });
    });
    const onNotListed = vi.fn();
    const socket = new PenSocket({ nodeId: "node-pairing-unlisted", noisePub: "pub", relays: ["wss://relay.example"], purpose: "pairing", loadNoiseKey: async () => "key", onNotListed });
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(onNotListed).not.toHaveBeenCalled();
  });

  it("ends only that machine's live machine sockets with a retryable close when the person asks to try direct", async () => {
    harness();
    let next = 0;
    native.openSocket.mockReset().mockImplementation(async () => `redial-${++next}`);
    native.socketPath.mockReset().mockImplementation(async () => "relay");
    native.closeSocket.mockClear();
    // One after another: the first dynamic import of the mocked native module must settle before the next.
    const machine = new PenSocket({ nodeId: "node-redial", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(machine.readyState).toBe(1));
    const pairing = new PenSocket({ nodeId: "node-redial", noisePub: "pub", relays: ["wss://relay.example"], purpose: "pairing", loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(pairing.readyState).toBe(1));
    const other = new PenSocket({ nodeId: "node-other", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "key" });
    await vi.waitFor(() => expect(other.readyState).toBe(1));
    const reset = vi.spyOn(getPenSocketBackoff("node-redial"), "resetOnNetworkChange");
    expect(redialPenMachine("node-redial")).toBe(1);
    expect(reset).toHaveBeenCalledOnce();
    expect(native.closeSocket.mock.calls).toEqual([[expect.stringMatching(/^redial-/), 4000, "trying the direct path"]]);
    expect(machine.readyState).toBe(2);
    expect(pairing.readyState).toBe(1);
    expect(other.readyState).toBe(1);
    expect(redialPenMachine("node-none")).toBe(0);
  });
});
