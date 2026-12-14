import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend, resetHotShellStoreForTests } from "../persistence/hot-shell-store";
import {
  markPenTransportRustActivated,
  penTransportLaunch,
  resetPenTransportSwitchForTests,
  setPenTransportPreference,
} from "./penTransportSwitch";

const goNative = vi.hoisted(() => ({
  openSocket: vi.fn(async () => "go-sock-1"),
  cancelOpen: vi.fn(async () => undefined),
  sendText: vi.fn(async () => undefined),
  closeSocket: vi.fn(async () => undefined),
  socketPath: vi.fn(async (): Promise<"direct" | "relay" | ""> => "relay"),
  forgetRelayWinners: vi.fn(async () => undefined),
  forgetNodeRelayWinner: vi.fn(async () => undefined),
  onSocketMessage: vi.fn(() => ({ remove: vi.fn() })),
  onSocketClose: vi.fn(() => ({ remove: vi.fn() })),
  onTransportActivity: vi.fn(() => ({ remove: vi.fn() })),
}));

const rustAdapterMock = vi.hoisted(() => ({
  current: null as null | typeof goNative,
}));

vi.mock("@goat/mobile-pen-native", () => goNative);
vi.mock("./penRelays", () => ({
  loadPenRelays: vi.fn(async () => ["wss://relay.example"]),
  dialPenRelays: vi.fn((_cfg: string[], relays: string[]) => relays),
}));
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: vi.fn(async () => rustAdapterMock.current),
}));

import { PenSocket } from "./penSocket";

describe("PenSocket experimental Go/Rust transport dispatch", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    rustAdapterMock.current = null;
    resetHotShellStoreForTests(createMemoryKvBackend(), { durable: true });
    resetPenTransportSwitchForTests();
  });

  afterEach(() => {
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("uses Go Pen by default and does not call Rust adapter", async () => {
    const rustSock = {
      ...goNative,
      openSocket: vi.fn(async () => "rs-sock-1"),
      onSocketMessage: vi.fn(() => ({ remove: vi.fn() })),
      onSocketClose: vi.fn(() => ({ remove: vi.fn() })),
      onTransportActivity: vi.fn(() => ({ remove: vi.fn() })),
    };
    rustAdapterMock.current = rustSock;

    const sock = new PenSocket({
      nodeId: "node-default",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "priv",
    });
    await vi.waitFor(() => {
      expect(goNative.openSocket).toHaveBeenCalledTimes(1);
    });
    expect(rustSock.openSocket).not.toHaveBeenCalled();
    sock.close();
  });

  it("dispatches machine sockets to Rust when opted in and linked, while keeping pairing sockets on Go", async () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    setPenTransportPreference("rust");
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch({ kv, isDurable: () => true }).active).toBe("rust");

    const rustSock = {
      ...goNative,
      openSocket: vi.fn(async () => "rs-sock-1"),
      closeSocket: vi.fn(async () => undefined),
      socketPath: vi.fn(async () => "direct" as const),
      onSocketMessage: vi.fn(() => ({ remove: vi.fn() })),
      onSocketClose: vi.fn(() => ({ remove: vi.fn() })),
      onTransportActivity: vi.fn(() => ({ remove: vi.fn() })),
    };
    rustAdapterMock.current = rustSock;

    // 1. Machine socket -> Rust!
    const machineSock = new PenSocket({
      nodeId: "node-rust",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "priv",
    });
    await vi.waitFor(() => {
      expect(rustSock.openSocket).toHaveBeenCalledTimes(1);
    });
    expect(goNative.openSocket).not.toHaveBeenCalled();

    // 2. Pairing socket -> still Go!
    const pairingSock = new PenSocket({
      nodeId: "node-pair",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "priv",
      purpose: "pairing",
    });
    await vi.waitFor(() => {
      expect(goNative.openSocket).toHaveBeenCalledTimes(1);
    });
    expect(rustSock.openSocket).toHaveBeenCalledTimes(1);

    machineSock.close();
    pairingSock.close();
  });

  it("falls back to Go cleanly without burning crash budget when GoatPenRs is unlinked", async () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    setPenTransportPreference("rust");
    resetPenTransportSwitchForTests();
    expect(penTransportLaunch({ kv, isDurable: () => true }).active).toBe("rust");

    rustAdapterMock.current = null;

    const sock = new PenSocket({
      nodeId: "node-unlinked",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "priv",
    });
    await vi.waitFor(() => {
      expect(goNative.openSocket).toHaveBeenCalledTimes(1);
    });
    expect(penTransportLaunch({ kv, isDurable: () => true }).effectiveBackend).toBe("go");
    expect(markPenTransportRustActivated()).toBe(false);
    sock.close();
  });
});
