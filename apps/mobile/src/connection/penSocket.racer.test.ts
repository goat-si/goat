import { describe, expect, it, vi } from "vite-plus/test";

// The real goat-pen wrapper (its machine socket cap) under PenSocket, with only the Expo native module faked.
const nativePen = vi.hoisted(() => {
  let dials = 0;
  return {
    openSocket: vi.fn(async () => `native-${++dials}`),
    closeSocket: vi.fn(async () => {}),
    cancelOpen: vi.fn(async () => {}),
    sendText: vi.fn(async () => {}),
    allowedRelays: vi.fn(async () => ["wss://relay.example"]),
  };
});
vi.mock("expo", () => ({
  // No GoatPenRs in this build: onTransportActivity subscribes to nothing.
  requireOptionalNativeModule: () => null,
  requireNativeModule: () =>
    new Proxy({ addListener: () => ({ remove() {} }) } as Record<string, unknown>, {
      get(target, prop: string) {
        if (prop in target) return target[prop];
        if (prop in nativePen) return nativePen[prop as keyof typeof nativePen];
        return undefined;
      },
    }),
}));
import { activeSocketCount, MAX_ACTIVE_SOCKETS, setEnforceMachineSocketCap } from "@goat/mobile-pen-native";
import { PenSocket } from "./penSocket";

describe("PenSocket racer under the hybrid machine socket cap", () => {
  it("opens a racing replacement in the cap + 1 slot and still refuses a fourth socket", async () => {
    setEnforceMachineSocketCap(true);
    const sockets: PenSocket[] = [];
    try {
      const key = "A".repeat(43);
      const options = { nodeId: "node", noisePub: key, relays: ["wss://relay.example"], loadNoiseKey: async () => key };
      const home = new PenSocket(options);
      const direct = new PenSocket({ ...options, nodeId: "other" });
      sockets.push(home, direct);
      await vi.waitFor(() => expect(activeSocketCount()).toBe(MAX_ACTIVE_SOCKETS));

      const racer = new PenSocket({ ...options, racing: true });
      sockets.push(racer);
      await vi.waitFor(() => expect(racer.readyState).toBe(1));
      expect(activeSocketCount()).toBe(MAX_ACTIVE_SOCKETS + 1);

      const fourth = new PenSocket({ ...options, nodeId: "third" });
      sockets.push(fourth);
      await vi.waitFor(() => expect(fourth.readyState).not.toBe(0));
      expect(fourth.readyState).not.toBe(1);
      expect(nativePen.openSocket).toHaveBeenCalledTimes(MAX_ACTIVE_SOCKETS + 1);
      expect(activeSocketCount()).toBe(MAX_ACTIVE_SOCKETS + 1);
    } finally {
      for (const socket of sockets) socket.close(1000, "");
      setEnforceMachineSocketCap(false);
    }
  });
});
