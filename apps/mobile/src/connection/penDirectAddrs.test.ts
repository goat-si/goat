import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const rust = vi.hoisted(() => ({ forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn() }));
vi.mock("./penTransportBridge", () => ({ activeRustPenAdapter: () => rust }));
vi.mock("../persistence/namespaced-secure-store", () => ({ secureStore: {} }));
import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import { PEN_TRANSPORT_STORAGE_KEY, penTransportLaunch, resetPenTransportSwitchForTests } from "./penTransportSwitch";
import { claimPenDirectHintOwner, clearPenDirectAddrs, forgetPenDirectAddrsForEnvironment, forgetPenDirectAddrsForNodes } from "./penDirectAddrs";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX } from "./penMachines";
import type { SecureItems } from "./penSecureItems";

const NODE_A = "a".repeat(25) + "a";
const NODE_B = "b".repeat(25) + "e";
const NODE_C = "c".repeat(25) + "i";
const FRESH = { v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null };
const LATCHED = { ...FRESH, configured: "go", rolledBackAtMs: 5 };

function storageWith(machines: Array<{ nodeId: string; environmentId?: string }>): SecureItems {
  const values = new Map<string, string>([[MACHINE_INDEX_KEY, JSON.stringify(machines.map((m) => m.nodeId))]]);
  for (const m of machines) {
    values.set(MACHINE_KEY_PREFIX + m.nodeId, JSON.stringify({ nodeId: m.nodeId, noisePub: "A".repeat(43), relays: [], phoneKeyRef: "k", pairedAt: 1, ...(m.environmentId ? { environmentId: m.environmentId } : {}) }));
  }
  return {
    getItem: async (key) => values.get(key) ?? null,
    setItem: async (key, value) => { values.set(key, value); },
    removeItem: async (key) => { values.delete(key); },
  };
}

/** GoatPenRs's hint functions; \`claimed\` is whether this process already has the provider (an earlier JS runtime's). */
function provider(options: { claimed?: boolean; discard?: () => Promise<boolean> } = {}) {
  return {
    claimDirectHints: vi.fn(() => true),
    directHintsReady: vi.fn(async () => true),
    directHintsForget: vi.fn(async (_nodes: readonly string[]) => {}),
    directHintsForgetStoredBefore: vi.fn(async (_nodes: readonly string[], _ms: number) => {}),
    directHintsClear: vi.fn(async () => {}),
    directHintsNetworkChanged: vi.fn(async () => {}),
    directHintsClaimed: vi.fn(() => options.claimed === true),
    discardDirectHints: vi.fn(options.discard ?? (async () => true)),
  };
}

const kv = createMemoryKvBackend();
const read = () => JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY) ?? "null") as Record<string, unknown> | null;
function launch(record: unknown = null, durable = true) {
  vi.stubGlobal("__GOAT_PEN_DIRECT_HINT_OWNER__", undefined);
  vi.stubGlobal("__GOAT_PEN_DIRECT_HINT_UNOWNED__", undefined);
  resetPenTransportSwitchForTests();
  if (record === null) kv.deleteKeySync(PEN_TRANSPORT_STORAGE_KEY);
  else kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify(record));
  return penTransportLaunch({ kv, isDurable: () => durable });
}

beforeEach(() => {
  launch(FRESH);
  vi.clearAllMocks();
});
afterEach(() => {
  vi.unstubAllGlobals();
  resetPenTransportSwitchForTests();
});

describe("claiming the direct-hint file (mobile Pen L3-A: no Go owner)", () => {
  it("arms the crash marker before the claim and clears it once the load completed", async () => {
    const native = provider();
    native.claimDirectHints.mockImplementation(() => {
      expect(read()).toMatchObject({ hintInitPending: true });
      return true;
    });
    expect(claimPenDirectHintOwner(() => native, true)).toBe("claimed");
    await vi.waitFor(() => expect(read()).toEqual(FRESH));
    expect(claimPenDirectHintOwner(() => provider(), true)).toBe("claimed");
    expect(native.claimDirectHints).toHaveBeenCalledOnce();
  });

  it("claims without a marker on a background launch", () => {
    launch(null);
    expect(claimPenDirectHintOwner(() => provider(), false)).toBe("claimed");
    expect(read()).toBeNull();
  });

  it("never opens a latched file, and adopts the provider an earlier JS runtime left in this process", async () => {
    launch(LATCHED);
    const fresh = provider();
    expect(claimPenDirectHintOwner(() => fresh, true)).toBe("memory");
    expect(fresh.claimDirectHints).not.toHaveBeenCalled();
    launch(LATCHED);
    const inherited = provider({ claimed: true });
    expect(claimPenDirectHintOwner(() => inherited, true)).toBe("adopted");
    expect(inherited.claimDirectHints).not.toHaveBeenCalled();
    await forgetPenDirectAddrsForNodes([NODE_A], 77);
    expect(inherited.directHintsForgetStoredBefore.mock.calls).toEqual([[[NODE_A], 77]]);
    expect(inherited.discardDirectHints).not.toHaveBeenCalled();
  });

  it("leaves the file unclaimed when the native claim fails, and disarms its marker", () => {
    const native = provider();
    native.claimDirectHints.mockReturnValue(false);
    expect(claimPenDirectHintOwner(() => native, true)).toBe("memory");
    expect(read()).toEqual(FRESH);
  });
});

describe("forgets of a runtime that owns the file go through the Rust store only", () => {
  it("sends one store operation per environment, sign-out (with its cutoff) or clear", async () => {
    const native = provider();
    expect(claimPenDirectHintOwner(() => native, true)).toBe("claimed");
    await forgetPenDirectAddrsForEnvironment("env-a", storageWith([
      { nodeId: NODE_A, environmentId: "env-a" }, { nodeId: NODE_B, environmentId: "env-a" },
      { nodeId: NODE_C, environmentId: "env-b" },
    ]));
    await forgetPenDirectAddrsForNodes([NODE_B, NODE_C], 1234);
    await clearPenDirectAddrs();
    expect(native.directHintsForget.mock.calls).toEqual([[[NODE_A, NODE_B]]]);
    expect(native.directHintsForgetStoredBefore.mock.calls).toEqual([[[NODE_B, NODE_C], 1234]]);
    expect(native.directHintsClear).toHaveBeenCalledOnce();
    expect(native.discardDirectHints).not.toHaveBeenCalled();
    expect(rust.forgetDirectAddrs).not.toHaveBeenCalled();
  });

  it("propagates a store write error", async () => {
    const native = provider();
    claimPenDirectHintOwner(() => native, true);
    native.directHintsForgetStoredBefore.mockRejectedValueOnce(new Error("disk full"));
    await expect(forgetPenDirectAddrsForNodes([NODE_A], 0)).rejects.toThrow("disk full");
  });

  it.each([-1, Infinity, NaN, 2 ** 63])("rejects invalid cutoff %s before any forget", async (ms) => {
    const native = provider();
    claimPenDirectHintOwner(() => native, true);
    await expect(forgetPenDirectAddrsForNodes([NODE_A], ms)).rejects.toThrow(/cutoff/);
    expect(native.directHintsForgetStoredBefore).not.toHaveBeenCalled();
  });
});

describe("forgets of a runtime that does not own the file are durable (memory forgotten, file deleted unloaded)", () => {
  function unowned(options?: Parameters<typeof provider>[0]) {
    launch(LATCHED);
    const native = provider(options);
    expect(claimPenDirectHintOwner(() => native, true)).toBe("memory");
    return native;
  }

  it("forgets the environment's nodes in the running transport, then discards the file", async () => {
    const native = unowned();
    await forgetPenDirectAddrsForEnvironment("env-a", storageWith([
      { nodeId: NODE_A, environmentId: "env-a" }, { nodeId: NODE_B, environmentId: "env-b" }, { nodeId: NODE_C },
    ]));
    expect(rust.forgetDirectAddrs.mock.calls).toEqual([[NODE_A]]);
    expect(native.discardDirectHints).toHaveBeenCalledOnce();
    expect(native.directHintsForget).not.toHaveBeenCalled();
    await forgetPenDirectAddrsForEnvironment("env-x", storageWith([{ nodeId: NODE_A, environmentId: "env-a" }]));
    expect(native.discardDirectHints).toHaveBeenCalledOnce();
  });

  it("discards the file for the fenced sign-out forget and for clear caches", async () => {
    const native = unowned();
    await forgetPenDirectAddrsForNodes([NODE_B, NODE_C], 1000);
    expect(rust.forgetDirectAddrs.mock.calls).toEqual([[NODE_B], [NODE_C]]);
    await clearPenDirectAddrs();
    expect(rust.clearDirectAddrs).toHaveBeenCalledOnce();
    expect(native.discardDirectHints).toHaveBeenCalledTimes(2);
    await forgetPenDirectAddrsForNodes([], 1000);
    expect(native.discardDirectHints).toHaveBeenCalledTimes(2);
  });

  it("goes through a provider that appeared after all (the discard refused), keeping the cutoff", async () => {
    const native = unowned({ discard: async () => false });
    await forgetPenDirectAddrsForNodes([NODE_A], 99);
    await clearPenDirectAddrs();
    await forgetPenDirectAddrsForEnvironment("env-a", storageWith([{ nodeId: NODE_A, environmentId: "env-a" }]));
    expect(native.directHintsForgetStoredBefore.mock.calls).toEqual([[[NODE_A], 99]]);
    expect(native.directHintsClear).toHaveBeenCalledOnce();
    expect(native.directHintsForget.mock.calls).toEqual([[[NODE_A]]]);
  });

  it("rejects when the file cannot be deleted, so the caller never reports the addresses forgotten", async () => {
    unowned({ discard: async () => { throw new Error("could not delete goat-pen-direct-addrs.json"); } });
    await expect(forgetPenDirectAddrsForNodes([NODE_A], 1)).rejects.toThrow(/could not delete/);
    await expect(clearPenDirectAddrs()).rejects.toThrow(/could not delete/);
  });

  it("rejects on a native build that cannot delete the file", async () => {
    launch(LATCHED);
    const older = provider();
    delete (older as Partial<typeof older>).discardDirectHints;
    claimPenDirectHintOwner(() => older, true);
    await expect(forgetPenDirectAddrsForNodes([NODE_A], 1)).rejects.toThrow(/cannot delete its direct address file/);
    launch(LATCHED);
    claimPenDirectHintOwner(() => null, true);
    await expect(clearPenDirectAddrs()).rejects.toThrow(/cannot delete its direct address file/);
  });
});
