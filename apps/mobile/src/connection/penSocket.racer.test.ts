import { describe, expect, it, vi } from "vite-plus/test";

// The real Rust adapter (penTransportBridge.ts, its machine socket cap) under PenSocket, with only GoatPenRs faked.
const rust = vi.hoisted(() => {
  const listeners = new Map<string, (event: unknown) => void>();
  const open = new Set<string>();
  const native = {
    penTransportAvailable: () => true,
    addListener: (name: string, listener: (event: unknown) => void) => {
      listeners.set(name, listener);
      return { remove: () => listeners.delete(name) };
    },
    penOpenSocket: vi.fn((options: { socketId: string; generation: number }) => {
      open.add(options.socketId);
      queueMicrotask(() => listeners.get("onPenSocketOpen")?.({ ...options, path: "direct" }));
      return true;
    }),
    penCancelOpen: () => true,
    penSendText: () => true,
    penOfferSchemaBinary: () => true,
    penSendSchemaBinary: () => true,
    penCloseSocket: (socketId: string, code: number, reason: string) => {
      const generation = Number(socketId.split("-").at(-1));
      open.delete(socketId);
      queueMicrotask(() => listeners.get("onPenSocketClose")?.({ socketId, generation, code, reason, clean: code === 1000 }));
      return true;
    },
    penSocketPath: () => "direct",
    penForgetRelayWinners: () => undefined,
    penForgetNodeRelayWinner: () => undefined,
    penForgetDirectAddrs: () => undefined,
    penClearDirectAddrs: () => undefined,
    penCompiledRelays: () => ["wss://relay.example"],
  };
  return { native, open };
});
vi.mock("expo", () => ({ requireOptionalNativeModule: (name: string) => (name === "GoatPenRs" ? rust.native : null) }));
import { MAX_ACTIVE_SOCKETS, setEnforceMachineSocketCap } from "./penSocketCap";
import { resetRustPenAdapterCacheForTests } from "./penTransportBridge";
import { PenSocket } from "./penSocket";

describe("PenSocket racer under the hybrid machine socket cap (Rust adapter, mobile Pen L3-A)", () => {
  it("opens a racing replacement in the cap + 1 slot and still refuses a fourth socket", async () => {
    setEnforceMachineSocketCap(true);
    const sockets: PenSocket[] = [];
    try {
      const key = "A".repeat(43);
      const options = { nodeId: "node", noisePub: key, relays: ["wss://relay.example"], loadNoiseKey: async () => key };
      const home = new PenSocket(options);
      const direct = new PenSocket({ ...options, nodeId: "other" });
      sockets.push(home, direct);
      await vi.waitFor(() => expect([home.readyState, direct.readyState]).toEqual([1, 1]));
      expect(rust.open.size).toBe(MAX_ACTIVE_SOCKETS);

      const racer = new PenSocket({ ...options, racing: true });
      sockets.push(racer);
      await vi.waitFor(() => expect(racer.readyState).toBe(1));
      expect(rust.open.size).toBe(MAX_ACTIVE_SOCKETS + 1);

      const fourth = new PenSocket({ ...options, nodeId: "third" });
      sockets.push(fourth);
      await vi.waitFor(() => expect(fourth.readyState).not.toBe(0));
      expect(fourth.readyState).not.toBe(1);
      expect(rust.native.penOpenSocket).toHaveBeenCalledTimes(MAX_ACTIVE_SOCKETS + 1);
    } finally {
      for (const socket of sockets) socket.close(1000, "");
      setEnforceMachineSocketCap(false);
      resetRustPenAdapterCacheForTests();
    }
  });
});
