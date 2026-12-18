import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { PEN_TRANSPORT_STORAGE_KEY, resetPenTransportSwitchForTests } from "./penTransportSwitch";
import { createMemoryKvBackend, resetHotShellStoreForTests, type HotShellKvStore } from "../persistence/hot-shell-store";

// Mobile Pen L3-A: every Pen socket runs on the Rust transport; the Go-linked module is a trap that records any access.
const goTrap = vi.hoisted(() => {
  const touches: string[] = [];
  return {
    touches,
    module: new Proxy({}, {
      get(_target, key) {
        if (typeof key !== "string" || key === "then") return undefined;
        touches.push(key);
        throw new Error("Go Pen module touched: " + key);
      },
    }),
  };
});
function rustAdapter(overrides: Record<string, unknown> = {}) {
  return {
    openSocket: vi.fn(async (_options: { readonly nodeId: string }) => "rs-sock-1"),
    cancelOpen: vi.fn(async () => undefined),
    sendText: vi.fn(async () => undefined),
    closeSocket: vi.fn(async () => undefined),
    socketPath: vi.fn(async (): Promise<"direct" | "relay" | ""> => "direct"),
    forgetRelayWinners: vi.fn(async () => undefined),
    forgetNodeRelayWinner: vi.fn(async () => undefined),
    onSocketMessage: vi.fn(() => ({ remove: vi.fn() })),
    onSocketClose: vi.fn(() => ({ remove: vi.fn() })),
    onTransportActivity: vi.fn(() => ({ remove: vi.fn() })),
    compiledRelays: vi.fn((): readonly string[] | null => ["wss://relay.example"]),
    ...overrides,
  };
}
// LAN discovery's live hints come from the Go-free native shell (penShell.ts).
const shell = vi.hoisted(() => ({ lanCandidates: vi.fn((_node: string): string[] => []) }));
// The process's Rust HTTP service as the Expo module table shows it (penPhoneSlots.ts).
const rustHttp = vi.hoisted(() => ({
  started: vi.fn((): boolean => true),
  closeIdleForNode: vi.fn(async (_json: string) => '{"closed":true}'),
}));
const rustAdapterMock = vi.hoisted(() => ({ current: null as null | ReturnType<typeof rustAdapter> }));

vi.mock("@goat/mobile-pen-native", () => goTrap.module);
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: vi.fn(async () => rustAdapterMock.current),
}));
vi.mock("./penShell", () => ({ loadPenShell: async () => shell }));

import { PenSocket } from "./penSocket";
import { setRunningRustHttpForTests } from "./penPhoneSlots";

describe("PenSocket on the Rust transport only (mobile Pen L3-A)", () => {
  let kv: HotShellKvStore;
  beforeEach(() => {
    vi.clearAllMocks();
    rustAdapterMock.current = null;
    setRunningRustHttpForTests(rustHttp);
    kv = createMemoryKvBackend();
    resetHotShellStoreForTests(kv, { durable: true });
    resetPenTransportSwitchForTests();
  });

  afterEach(() => {
    expect(goTrap.touches).toEqual([]);
    setRunningRustHttpForTests(undefined);
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("opens machine and pairing sockets on Rust and writes no activation marker", async () => {
    const adapter = rustAdapter();
    rustAdapterMock.current = adapter;
    const machine = new PenSocket({ nodeId: "node-rust", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv" });
    const pairing = new PenSocket({
      nodeId: "node-pair", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv", purpose: "pairing",
    });
    await vi.waitFor(() => expect(adapter.openSocket).toHaveBeenCalledTimes(2));
    expect(adapter.openSocket.mock.calls.map(([options]) => options.nodeId).sort()).toEqual(["node-pair", "node-rust"]);
    expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBeNull();
    machine.close();
    pairing.close();
  });

  it("opens in the background too, without a marker", async () => {
    const adapter = rustAdapter({ openSocket: vi.fn(async () => "rust-background") });
    rustAdapterMock.current = adapter;
    const sock = new PenSocket({
      nodeId: "background", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv",
      isForeground: () => false,
    });
    await vi.waitFor(() => expect(sock.readyState).toBe(1));
    expect(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY)).toBeNull();
    sock.close();
  });

  it("reads current LAN hints on every probe and admits cache-only reconnects", async () => {
    const adapter = rustAdapter({ openSocket: vi.fn(async () => "rs-probe") });
    rustAdapterMock.current = adapter;
    shell.lanCandidates.mockReturnValueOnce(["10.2.3.4:4321"]);
    const options = { nodeId: "probe", noisePub: "pub", relays: [], loadNoiseKey: async () => "priv" };
    const probe = new PenSocket(options);
    await vi.waitFor(() => expect(adapter.openSocket).toHaveBeenCalledWith(expect.objectContaining({
      relays: [], direct: ["10.2.3.4:4321"],
    })));
    probe.close();
    const reconnect = new PenSocket(options);
    await vi.waitFor(() => expect(adapter.openSocket).toHaveBeenCalledTimes(2));
    expect(shell.lanCandidates.mock.calls).toEqual([["probe"], ["probe"]]);
    reconnect.close();
  });

  it("fails closed on a binary without the Rust transport: the socket ends, nothing else is dialed", async () => {
    rustAdapterMock.current = null;
    const sock = new PenSocket({ nodeId: "node-unlinked", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv" });
    await vi.waitFor(() => expect(sock.readyState).toBe(3));
    expect(String((sock.failure as { message?: string } | undefined)?.message ?? sock.failure)).toMatch(/ERR_PEN_RS_UNAVAILABLE/);
  });

  it("leaves the key's idle Rust HTTP sessions to Rust (it frees them natively for its own sockets)", async () => {
    const adapter = rustAdapter({ openSocket: vi.fn(async () => "rs-slots") });
    rustAdapterMock.current = adapter;
    const sock = new PenSocket({ nodeId: "slots", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv" });
    await vi.waitFor(() => expect(adapter.openSocket).toHaveBeenCalledTimes(1));
    expect(rustHttp.closeIdleForNode).not.toHaveBeenCalled();
    sock.close();
  });
});
