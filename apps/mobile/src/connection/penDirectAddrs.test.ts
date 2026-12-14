import { describe, expect, it, vi } from "vite-plus/test";

const rust = vi.hoisted(() => ({ forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn() }));
vi.mock("./penTransportBridge", () => ({ activeRustPenAdapter: () => rust }));
vi.mock("../persistence/namespaced-secure-store", () => ({ secureStore: {} }));
import { clearPenDirectAddrs, forgetPenDirectAddrsForEnvironment } from "./penDirectAddrs";
import { MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX } from "./penMachines";
import type { SecureItems } from "./penSecureItems";

const NODE_A = "a".repeat(25) + "a";
const NODE_B = "b".repeat(25) + "e";
const NODE_C = "c".repeat(25) + "i";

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

describe("Pen direct addresses on unpair", () => {
  it("forgets the nodes saved for the removed environment only", async () => {
    const native = { forgetDirectAddrs: vi.fn().mockResolvedValue(undefined), clearDirectAddrs: vi.fn() };
    const storage = storageWith([{ nodeId: NODE_A, environmentId: "env-a" }, { nodeId: NODE_B, environmentId: "env-b" }, { nodeId: NODE_C }]);
    await forgetPenDirectAddrsForEnvironment("env-a", storage, async () => native);
    expect(rust.forgetDirectAddrs.mock.calls).toEqual([[NODE_A]]);
    expect(native.forgetDirectAddrs.mock.calls).toEqual([[NODE_A]]);
  });

  it("loads nothing native for an environment with no Pen machine", async () => {
    const load = vi.fn();
    await forgetPenDirectAddrsForEnvironment("env-x", storageWith([{ nodeId: NODE_A, environmentId: "env-a" }]), load);
    expect(load).not.toHaveBeenCalled();
  });

  it("clears every node's addresses", async () => {
    const native = { forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn().mockResolvedValue(undefined) };
    await clearPenDirectAddrs(async () => native);
    expect(rust.clearDirectAddrs).toHaveBeenCalledOnce();
    expect(native.clearDirectAddrs).toHaveBeenCalledOnce();
  });
});
