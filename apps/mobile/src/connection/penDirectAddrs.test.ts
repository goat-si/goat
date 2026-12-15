import { describe, expect, it, vi } from "vite-plus/test";

const rust = vi.hoisted(() => ({ forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn() }));
vi.mock("./penTransportBridge", () => ({ activeRustPenAdapter: () => rust }));
vi.mock("../persistence/namespaced-secure-store", () => ({ secureStore: {} }));
import { clearPenDirectAddrs, forgetPenDirectAddrsForEnvironment, forgetPenDirectAddrsForNodes } from "./penDirectAddrs";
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

describe("Pen direct addresses: Rust's generation moves before Go forgets", () => {
  it("waits for Rust's forget and clear before Go's", async () => {
    let releaseForget!: () => void;
    rust.forgetDirectAddrs.mockImplementationOnce(() => new Promise<void>((resolve) => { releaseForget = resolve; }));
    let releaseClear!: () => void;
    rust.clearDirectAddrs.mockImplementationOnce(() => new Promise<void>((resolve) => { releaseClear = resolve; }));
    const native = { forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn().mockResolvedValue(undefined), forgetDirectAddrsStoredBefore: vi.fn().mockResolvedValue(undefined) };

    const forgetting = forgetPenDirectAddrsForNodes([NODE_A], 1000, async () => native);
    const clearing = clearPenDirectAddrs(async () => native);
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory storage microtasks run; it waits for no clock or child.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(native.forgetDirectAddrsStoredBefore).not.toHaveBeenCalled();
    expect(native.clearDirectAddrs).not.toHaveBeenCalled();
    releaseForget();
    releaseClear();
    await Promise.all([forgetting, clearing]);
    expect(native.forgetDirectAddrsStoredBefore.mock.calls).toEqual([[NODE_A, 1000]]);
    expect(native.clearDirectAddrs).toHaveBeenCalledOnce();
  });

  it("forgets the listed nodes only and loads nothing for none", async () => {
    rust.forgetDirectAddrs.mockClear();
    const native = { forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn(), forgetDirectAddrsStoredBefore: vi.fn().mockResolvedValue(undefined) };
    await forgetPenDirectAddrsForNodes([NODE_B, NODE_C], 1000, async () => native);
    expect(native.forgetDirectAddrsStoredBefore.mock.calls).toEqual([[NODE_B, 1000], [NODE_C, 1000]]);
    expect(rust.forgetDirectAddrs.mock.calls).toEqual([[NODE_B], [NODE_C]]);
    const load = vi.fn();
    await forgetPenDirectAddrsForNodes([], 1000, load);
    expect(load).not.toHaveBeenCalled();
  });
});

describe("Pen direct addresses: every forget is attempted and fenced", () => {
  it("runs Go's forget and clear when Rust's fail, and reports the failure afterwards", async () => {
    rust.forgetDirectAddrs.mockRejectedValueOnce(new Error("rust down"));
    rust.clearDirectAddrs.mockRejectedValueOnce(new Error("rust down"));
    const native = { forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn().mockResolvedValue(undefined), forgetDirectAddrsStoredBefore: vi.fn().mockResolvedValue(undefined) };
    await expect(forgetPenDirectAddrsForNodes([NODE_A], 1000, async () => native)).rejects.toThrow("rust down");
    await expect(clearPenDirectAddrs(async () => native)).rejects.toThrow("rust down");
    expect(native.forgetDirectAddrsStoredBefore.mock.calls).toEqual([[NODE_A, 1000]]);
    expect(native.clearDirectAddrs).toHaveBeenCalledOnce();
  });

  it("settles every node before reporting one node's failure", async () => {
    rust.forgetDirectAddrs.mockReset().mockResolvedValue(undefined);
    let releaseB!: () => void;
    const native = {
      forgetDirectAddrs: vi.fn(),
      clearDirectAddrs: vi.fn(),
      forgetDirectAddrsStoredBefore: vi.fn((nodeId: string) =>
        nodeId === NODE_A ? Promise.reject(new Error("A failed")) : new Promise<void>((resolve) => { releaseB = resolve; })),
    };
    let settled = false;
    const forgetting = forgetPenDirectAddrsForNodes([NODE_A, NODE_B], 1234, async () => native).finally(() => { settled = true; });
    // discipline-allow: test-fixed-sleep A zero-delay macrotask lets the in-memory microtasks run; it waits for no clock or child.
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(settled).toBe(false);
    releaseB();
    await expect(forgetting).rejects.toThrow("A failed");
    expect(native.forgetDirectAddrsStoredBefore.mock.calls).toEqual([[NODE_A, 1234], [NODE_B, 1234]]);
    expect(native.forgetDirectAddrs).not.toHaveBeenCalled();
  });
});

describe("Pen direct addresses: the sign-out forget is never unfenced", () => {
  it("reports a native build without the fenced forget instead of forgetting everything", async () => {
    rust.forgetDirectAddrs.mockReset().mockResolvedValue(undefined);
    const native = { forgetDirectAddrs: vi.fn().mockResolvedValue(undefined), clearDirectAddrs: vi.fn() };
    await expect(forgetPenDirectAddrsForNodes([NODE_A], 1000, async () => native)).rejects.toThrow(/no fenced/);
    expect(native.forgetDirectAddrs).not.toHaveBeenCalled();
  });
});
