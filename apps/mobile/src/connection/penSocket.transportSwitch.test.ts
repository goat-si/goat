import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend, resetHotShellStoreForTests } from "../persistence/hot-shell-store";
import {
  markPenTransportRustActivated,
  notifyPenTransportAppForegrounded,
  penTransportLaunch,
  resetPenTransportSwitchForTests,
} from "./penTransportSwitch";

const goNative = vi.hoisted(() => ({
  isMachineSocketCapEnforced: vi.fn(() => false),
  MAX_ACTIVE_SOCKETS: 2,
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
  // The Rust adapters below spread this object; only they answer the compiled relay list.
  compiledRelays: vi.fn((): readonly string[] | null => ["wss://relay.example"]),
  closeIdleTunnelSessionsForNode: vi.fn(async (_key: string, _node: string) => undefined),
}));
// LAN discovery's live hints come from the Go-free native shell (penShell.ts).
const shell = vi.hoisted(() => ({
  lanCandidates: vi.fn((_node: string): string[] => []),
  goTransportUsed: vi.fn(() => false),
}));
// The process's Rust HTTP service as the Expo module table shows it (penPhoneSlots.ts).
const rustHttp = vi.hoisted(() => ({
  started: false,
  native: {
    started: vi.fn((): boolean => false),
    closeIdleForNode: vi.fn(async (_json: string) => '{"closed":true}'),
  },
}));

const rustAdapterMock = vi.hoisted(() => ({
  current: null as null | typeof goNative,
}));

vi.mock("@goat/mobile-pen-native", () => goNative);
vi.mock("./penRelays", async (load) => ({
  ...await load<typeof import("./penRelays")>(),
  loadPenRelays: vi.fn(async () => ["wss://relay.example"]),
}));
vi.mock("./penTransportBridge", () => ({
  resolveRustPenAdapter: vi.fn(async () => rustAdapterMock.current),
}));
vi.mock("./penShell", () => ({ loadPenShell: async () => shell }));


import { PenSocket } from "./penSocket";
import { setRunningRustHttpForTests } from "./penPhoneSlots";

describe("PenSocket machine transport dispatch", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    rustAdapterMock.current = null;
    rustHttp.native.started.mockReturnValue(false);
    setRunningRustHttpForTests(rustHttp.native);
    shell.goTransportUsed.mockReturnValue(false);
    resetHotShellStoreForTests(createMemoryKvBackend(), { durable: true });
    resetPenTransportSwitchForTests();
  });

  afterEach(() => {
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("uses Rust on the first machine open without a settings change", async () => {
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
      expect(rustSock.openSocket).toHaveBeenCalledTimes(1);
    });
    expect(goNative.openSocket).not.toHaveBeenCalled();
    sock.close();
  });

  it("dispatches machine sockets to Rust when linked, while keeping pairing sockets on Go", async () => {
    const kv = createMemoryKvBackend();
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

  it("does not start a parallel Go connection when background promotion cannot write", async () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    const openSocket = vi.fn(async () => "rust-background");
    rustAdapterMock.current = { ...goNative, openSocket };
    const options = {
      nodeId: "background", noisePub: "pub", relays: ["wss://relay.example"],
      loadNoiseKey: async () => "priv",
    };
    const initial = new PenSocket({ ...options, isForeground: () => false });
    await vi.waitFor(() => expect(initial.readyState).toBe(1));
    const write = vi.spyOn(kv, "setStringSync").mockImplementation(() => { throw new Error("busy"); });
    notifyPenTransportAppForegrounded();
    const racer = new PenSocket({ ...options, isForeground: () => true, racing: true });
    await vi.waitFor(() => expect(racer.readyState).toBe(3));
    expect(initial.readyState).toBe(1);
    expect(goNative.openSocket).not.toHaveBeenCalled();
    expect(openSocket).toHaveBeenCalledOnce();
    write.mockRestore();
    notifyPenTransportAppForegrounded();
    expect(penTransportLaunch().effectiveBackend).toBe("rust");
    initial.close();
  });

  it("reads current LAN hints on every Rust probe and admits cache-only reconnects", async () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    const openSocket = vi.fn(async () => "rs-probe");
    rustAdapterMock.current = { ...goNative, openSocket };
    shell.lanCandidates.mockReturnValueOnce(["10.2.3.4:4321"]);
    const options = { nodeId: "probe", noisePub: "pub", relays: [], loadNoiseKey: async () => "priv" };
    const probe = new PenSocket(options);
    await vi.waitFor(() => expect(openSocket).toHaveBeenCalledWith(expect.objectContaining({
      relays: [], direct: ["10.2.3.4:4321"],
    })));
    probe.close();
    const reconnect = new PenSocket(options);
    await vi.waitFor(() => expect(openSocket).toHaveBeenCalledTimes(2));
    expect(shell.lanCandidates.mock.calls).toEqual([["probe"], ["probe"]]);
    expect(goNative.openSocket).not.toHaveBeenCalled();
    reconnect.close();
  });

  it("falls back to Go cleanly without burning crash budget when GoatPenRs is unlinked", async () => {
    const kv = createMemoryKvBackend();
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
  it("frees the key's idle Go HTTP sessions before a Rust socket only after a Go dial in this process", async () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });
    const openSocket = vi.fn(async () => "rs-slots");
    rustAdapterMock.current = { ...goNative, openSocket };
    const options = { nodeId: "slots", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv" };
    const cold = new PenSocket(options);
    await vi.waitFor(() => expect(openSocket).toHaveBeenCalledTimes(1));
    expect(goNative.closeIdleTunnelSessionsForNode).not.toHaveBeenCalled();
    cold.close();
    shell.goTransportUsed.mockReturnValue(true);
    const afterGo = new PenSocket(options);
    await vi.waitFor(() => expect(openSocket).toHaveBeenCalledTimes(2));
    expect(goNative.closeIdleTunnelSessionsForNode).toHaveBeenCalledExactlyOnceWith("priv", "slots");
    expect(goNative.closeIdleTunnelSessionsForNode.mock.invocationCallOrder[0]).toBeLessThan(
      openSocket.mock.invocationCallOrder[1] ?? 0,
    );
    afterGo.close();
  });

  it("frees the key's idle Rust HTTP sessions before a Go socket only while the process's Rust HTTP service runs", async () => {
    const options = {
      nodeId: "pair-slots", noisePub: "pub", relays: ["wss://relay.example"], loadNoiseKey: async () => "priv",
      purpose: "pairing" as const,
    };
    const first = new PenSocket(options);
    await vi.waitFor(() => expect(goNative.openSocket).toHaveBeenCalledTimes(1));
    expect(rustHttp.native.closeIdleForNode).not.toHaveBeenCalled();
    first.close();
    // A service that runs in this process (also one a JS reload left running).
    rustHttp.native.started.mockReturnValue(true);
    const second = new PenSocket(options);
    await vi.waitFor(() => expect(goNative.openSocket).toHaveBeenCalledTimes(2));
    expect(rustHttp.native.closeIdleForNode).toHaveBeenCalledExactlyOnceWith(
      JSON.stringify({ noiseKey: "priv", nodeId: "pair-slots" }),
    );
    expect(rustHttp.native.closeIdleForNode.mock.invocationCallOrder[0]).toBeLessThan(
      goNative.openSocket.mock.invocationCallOrder[1] ?? 0,
    );
    second.close();
  });
});
