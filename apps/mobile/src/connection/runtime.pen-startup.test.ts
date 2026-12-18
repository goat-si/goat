import { afterEach, describe, expect, it, vi } from "vite-plus/test";

// Keep the real lazy loader, compiled-list promise, transport switch, shell and Rust adapter. Only the Expo endpoints are
// fake. Each test represents a separate process launch. Mobile Pen L3-A: the first dial runs on Rust only; the Go-linked
// module (requireNativeModule("GoatPen")) is never asked for anything.
const compiled = ["https://relay.example"];
type Dial = { relays: string[]; direct?: string[]; socketId: string; generation: number };

async function launch(options: {
  unlinked?: boolean;
  /** GoatPenRs answers pen_compiled_relays (L1-E); absent on an older Rust build. */
  rustRelays?: string[] | null;
  /** The launch's hint claim: "rust" claimed the Rust store, "memory" claimed none, undefined never ran. */
  hintOwner?: "rust" | "memory";
} = {}) {
  vi.resetModules();
  const calls: string[] = [];
  const goRequested: string[] = [];
  const listeners = new Map<string, (data: unknown) => void>();
  const shell = {
    addListener: () => ({ remove() {} }),
    lanCandidates: vi.fn(() => "192.168.1.2:4000"),
    lanDiscoveryStatus: vi.fn(async () => ({})),
    networkPathSummary: vi.fn(async () => null),
    localTailnet: vi.fn(async () => false),
    goNativeEntries: vi.fn(() => []),
  };
  const rust = {
    addListener(name: string, listener: (data: unknown) => void) {
      listeners.set(name, listener);
      return { remove() { listeners.delete(name); } };
    },
    penTransportAvailable: () => true,
    penOpenSocket: vi.fn(({ socketId, generation }: Dial) => {
      calls.push("rust");
      listeners.get("onPenSocketClose")?.({
        socketId, generation, code: 4401, clean: false, reason: "", refusalReason: "unlisted",
      });
      return true;
    }),
    penCancelOpen: vi.fn(), penSendText: vi.fn(), penOfferSchemaBinary: vi.fn(),
    penSendSchemaBinary: vi.fn(), penCloseSocket: vi.fn(), penSocketPath: vi.fn(),
    penForgetDirectAddrs: vi.fn(), penClearDirectAddrs: vi.fn(),
    penForgetRelayWinners: vi.fn(), penForgetNodeRelayWinner: vi.fn(),
    ...(options.rustRelays === null ? {} : { penCompiledRelays: vi.fn(() => options.rustRelays ?? compiled) }),
  };
  if (options.hintOwner !== undefined) {
    (globalThis as { __GOAT_PEN_DIRECT_HINT_OWNER__?: unknown }).__GOAT_PEN_DIRECT_HINT_OWNER__ =
      options.hintOwner === "rust" ? rust : null;
  }
  vi.doMock("expo", () => ({
    requireNativeModule: (name: string) => {
      goRequested.push(name);
      throw new Error("no required native module in this launch: " + name);
    },
    requireOptionalNativeModule: (name: string) =>
      name === "GoatPenRs" && !options.unlinked ? rust : name === "GoatPenShell" ? shell : null,
  }));
  const { createMemoryKvBackend } = await import("../persistence/hot-shell-store");
  const transport = await import("./penTransportSwitch");
  const { PenSocket } = await import("./penSocket");
  const kv = createMemoryKvBackend();
  transport.penTransportLaunch({ kv, isDurable: () => true });
  const loadNoiseKey = vi.fn(async () => { calls.push("key"); return "A".repeat(43); });
  const onNotListed = vi.fn();
  const dial = (purpose: "machine" | "pairing" = "machine") => new PenSocket({
    nodeId: "test", noisePub: "A".repeat(43), loadNoiseKey, onNotListed, purpose,
    relays: ["wss://other.example", "wss://relay.example"],
  });
  return { rust, shell, calls, dial, onNotListed, loadNoiseKey, kv, goRequested };
}

async function resetLaunch() {
  delete (globalThis as { __GOAT_PEN_DIRECT_HINT_OWNER__?: unknown }).__GOAT_PEN_DIRECT_HINT_OWNER__;
  (await import("./penTransportBridge")).resetRustPenAdapterCacheForTests();
  (await import("./penTransportSwitch")).resetPenTransportSwitchForTests();
  (await import("./penRelays")).resetPenRelaysForTests();
  (await import("./penShell")).resetPenShellForTests();
  vi.doUnmock("expo");
}

afterEach(resetLaunch);

describe("first Pen dial on the Rust transport (mobile Pen L3-A)", () => {
  it.each(["machine", "pairing"] as const)("a %s dial reads Rust's compiled list and opens on Rust, asking Go for nothing", async (purpose) => {
    const { rust, calls, dial, onNotListed, kv, goRequested } = await launch({ hintOwner: "rust" });
    const socket = dial(purpose);
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(calls).toEqual(["key", "rust"]);
    expect(rust.penOpenSocket).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ relays: compiled }));
    expect(onNotListed).toHaveBeenCalledTimes(purpose === "machine" ? 1 : 0);
    // No activation marker any more: the transport has nothing to roll back to.
    expect(kv.getStringSync("goat.mobile.pen_transport.v1")).toBeNull();
    expect(goRequested).toEqual([]);
  });

  it("keeps LAN hints live across dials while sharing the same channel list", async () => {
    const { rust, shell, dial } = await launch({ hintOwner: "rust" });
    const first = dial();
    await vi.waitFor(() => expect(first.readyState).toBe(3));
    shell.lanCandidates.mockReturnValue("192.168.2.3:4000");
    const second = dial();
    await vi.waitFor(() => expect(second.readyState).toBe(3));
    expect(rust.penOpenSocket.mock.calls.map(([opts]) => opts.direct)).toEqual([["192.168.1.2:4000"], ["192.168.2.3:4000"]]);
  });

  it("does not read the list or open after key removal", async () => {
    const { rust, calls, dial, loadNoiseKey } = await launch();
    loadNoiseKey.mockRejectedValueOnce(new Error("missing key"));
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(rust.penCompiledRelays).not.toHaveBeenCalled();
    expect(calls).toEqual([]);
  });

  it("preserves the empty-build error and opens nothing", async () => {
    const { calls, dial } = await launch({ rustRelays: [] });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ message: "this build has no Pen relay list" });
    expect(calls).toEqual(["key"]);
  });

  it("fails closed on a binary without GoatPenRs, opening nothing and asking Go for nothing", async () => {
    const { calls, dial, goRequested } = await launch({ unlinked: true });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ code: "ERR_PEN_RS_UNAVAILABLE" });
    expect(calls).toEqual(["key"]);
    expect(goRequested).toEqual([]);
  });

  it("fails closed on a GoatPenRs older than the relay export, for the dial and every other caller", async () => {
    const { rust, calls, dial, goRequested } = await launch({ rustRelays: null, hintOwner: "memory" });
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ code: "ERR_PEN_RS_UNAVAILABLE" });
    expect(calls).toEqual(["key"]);
    expect(rust.penOpenSocket).not.toHaveBeenCalled();
    await expect((await import("./penRelays")).loadPenRelays()).rejects.toMatchObject({ code: "ERR_PEN_RS_UNAVAILABLE" });
    expect(goRequested).toEqual([]);
  });

  it("reads Rust's list for every caller whether or not this launch claimed the hint file", async () => {
    for (const hintOwner of ["rust", "memory"] as const) {
      await launch({ hintOwner });
      expect(await (await import("./penRelays")).loadPenRelays()).toEqual(compiled);
      await resetLaunch();
    }
  });

  it.each([
    ["a broken Rust relay export", () => { throw new Error("bad export"); }, "bad export"],
    ["a malformed Rust relay answer", () => ["https://relay.example\nhttps://other.example"], "Rust Pen relay list is unusable"],
  ] as const)("%s fails the dial before any open", async (_name, answer, message) => {
    const { rust, dial, calls, goRequested } = await launch({ hintOwner: "rust" });
    rust.penCompiledRelays!.mockImplementation(answer as () => string[]);
    const socket = dial();
    await vi.waitFor(() => expect(socket.readyState).toBe(3));
    expect(socket.failure).toMatchObject({ message });
    expect(calls).toEqual(["key"]);
    expect(rust.penOpenSocket).not.toHaveBeenCalled();
    await expect((await import("./penRelays")).loadPenRelays()).rejects.toThrow(message);
    expect(goRequested).toEqual([]);
  });
});
