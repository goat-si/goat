import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const rust = vi.hoisted(() => ({ forgetDirectAddrs: vi.fn(), clearDirectAddrs: vi.fn() }));
vi.mock("./penTransportBridge", () => ({ activeRustPenAdapter: () => rust }));
vi.mock("../persistence/namespaced-secure-store", () => ({ secureStore: {} }));
import { createMemoryKvBackend } from "../persistence/hot-shell-store";
import {
  PEN_TRANSPORT_STORAGE_KEY, markPenTransportRustActivated, markPenTransportRustHealthy,
  notifyPenTransportAppForegrounded, penTransportLaunch, resetPenTransportSwitchForTests,
} from "./penTransportSwitch";
import { claimPenDirectHintOwner, clearPenDirectAddrs, forgetPenDirectAddrsForEnvironment, forgetPenDirectAddrsForNodes } from "./penDirectAddrs";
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

describe("direct hint owner", () => {
  const kv = createMemoryKvBackend();
  const read = () => JSON.parse(kv.getStringSync(PEN_TRANSPORT_STORAGE_KEY) ?? "{}");
  function start(durable = true) {
    vi.stubGlobal("__GOAT_PEN_DIRECT_HINT_OWNER__", undefined);
    resetPenTransportSwitchForTests();
    return penTransportLaunch({ kv, isDurable: () => durable });
  }
  function provider() {
    return {
      claimDirectHints: vi.fn(() => true),
      directHintsReady: vi.fn(async () => true),
      directHintsForget: vi.fn(async (_nodes: readonly string[]) => {}),
      directHintsForgetStoredBefore: vi.fn(async (_nodes: readonly string[], _ms: number) => {}),
      directHintsClear: vi.fn(async () => {}),
      directHintsNetworkChanged: vi.fn(async () => {}),
    };
  }
  beforeEach(() => {
    kv.setStringSync(PEN_TRANSPORT_STORAGE_KEY, JSON.stringify({
      v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null,
    }));
    start();
    vi.clearAllMocks();
  });
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    resetPenTransportSwitchForTests();
  });

  it("skips lookup after rollback and counts concurrent pending markers only once per launch", () => {
    const native = provider();
    native.directHintsReady.mockImplementation(() => new Promise<boolean>(() => {}));
    for (let crash = 1; crash <= 2; crash++) {
      expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
      expect(markPenTransportRustActivated()).toBe(true);
      expect(read()).toMatchObject({ hintInitPending: true, pendingActivation: true });
      expect(start().rolledBack).toBe(crash === 2);
    }
    const lookup = vi.fn(() => native);
    expect(claimPenDirectHintOwner(lookup, true)).toBe("go");
    expect(lookup).not.toHaveBeenCalled();
  });

  it("arms before opening, preserves the marker through socket health and clears on load", async () => {
    const native = provider();
    native.claimDirectHints.mockImplementation(() => {
      expect(read().hintInitPending).toBe(true);
      return true;
    });
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    expect(claimPenDirectHintOwner(() => null, true)).toBe("rust");
    expect(native.claimDirectHints).toHaveBeenCalledOnce();
    markPenTransportRustActivated();
    markPenTransportRustHealthy();
    expect(read().hintInitPending).toBe(true);
    await vi.waitFor(() => expect(read().hintInitPending).toBe(false));
  });

  it("counts a crash during hint initialization alone and preserves an outstanding socket marker", async () => {
    const native = provider();
    native.directHintsReady.mockImplementationOnce(() => new Promise<boolean>(() => {}));
    claimPenDirectHintOwner(() => native, true);
    start();
    expect(read().crashes).toBe(1);
    claimPenDirectHintOwner(() => native, true);
    markPenTransportRustActivated();
    await vi.waitFor(() => expect(read()).toMatchObject({ pendingActivation: true, hintInitPending: false }));
  });

  it.each(["unlinked", "lookup throws", "throws", "declines"])("falls back to Go when native %s", (mode) => {
    const native = provider();
    native.claimDirectHints.mockImplementation(() => {
      if (mode === "throws") throw new Error("open failed");
      return false;
    });
    expect(claimPenDirectHintOwner(() => {
      if (mode === "lookup throws") throw new Error("unavailable");
      return mode === "unlinked" ? null : native;
    }, true)).toBe("go");
    expect(read().hintInitPending).toBeFalsy();
    expect(native.directHintsReady).not.toHaveBeenCalled();
    expect(claimPenDirectHintOwner(() => provider(), true)).toBe("go");
  });

  it("keeps the marker through a readiness timeout, then clears when loading finishes", async () => {
    const native = provider();
    native.directHintsReady.mockResolvedValueOnce(false);
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    await Promise.resolve();
    expect(read().hintInitPending).toBe(true);
    await vi.waitFor(() => expect(read().hintInitPending).toBe(false));
    expect(native.directHintsReady).toHaveBeenCalledTimes(2);
  });

  it("recovers from two interrupted hint-only launches without starting any sockets", () => {
    const native = provider();
    native.directHintsReady.mockRejectedValue(new Error("readiness unavailable"));
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    expect(start().rolledBack).toBe(false);
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    expect(start().rolledBack).toBe(true);
    expect(claimPenDirectHintOwner(() => native, true)).toBe("go");
    expect(native.claimDirectHints).toHaveBeenCalledTimes(2);
  });

  it.each(["launch read", "arm read", "arm write"])("keeps Go ownership on a failed durable %s", (step) => {
    const native = provider();
    const fail = () => { throw new Error("storage unavailable"); };
    if (step === "arm write") vi.spyOn(kv, "setStringSync").mockImplementationOnce(fail);
    else vi.spyOn(kv, "getStringSync").mockImplementationOnce(fail);
    if (step === "launch read") start();
    expect(claimPenDirectHintOwner(() => native, true)).toBe("go");
    expect(native.claimDirectHints).not.toHaveBeenCalled();
    expect(claimPenDirectHintOwner(() => native, true)).toBe("go");
    expect(read().hintInitPending).toBeFalsy();
  });

  it.each(["health", "foreground"])("retries a completed loader's failed clear on %s", async (retry) => {
    const native = provider();
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    if (retry === "health") expect(markPenTransportRustActivated()).toBe(true);
    const write = vi.spyOn(kv, "setStringSync").mockImplementationOnce(() => { throw new Error("busy"); });
    await vi.waitFor(() => expect(write).toHaveBeenCalledOnce());
    expect(read().hintInitPending).toBe(true);
    if (retry === "health") markPenTransportRustHealthy();
    else notifyPenTransportAppForegrounded();
    expect(read()).toMatchObject({ hintInitPending: false, pendingActivation: false });
    expect(start().rolledBack).toBe(false);
    expect(read().crashes).toBe(0);
  });

  it("does not arm on background launches", () => {
    const native = provider();
    expect(claimPenDirectHintOwner(() => native, false)).toBe("rust");
    expect(read().hintInitPending).toBeUndefined();
  });

  it("sends one Rust operation per environment or sign-out, including nonzero cutoffs", async () => {
    const native = provider();
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    const go = vi.fn();
    await forgetPenDirectAddrsForEnvironment("env-a", storageWith([
      { nodeId: NODE_A, environmentId: "env-a" }, { nodeId: NODE_B, environmentId: "env-a" },
      { nodeId: NODE_C, environmentId: "env-b" },
    ]), go);
    await forgetPenDirectAddrsForNodes([NODE_B, NODE_C], 1234, go);
    expect(native.directHintsForget.mock.calls).toEqual([[[NODE_A, NODE_B]]]);
    expect(native.directHintsForgetStoredBefore.mock.calls).toEqual([[[NODE_B, NODE_C], 1234]]);
    expect(go).not.toHaveBeenCalled();
    expect(rust.forgetDirectAddrs).not.toHaveBeenCalled();
  });

  it("uses only the Rust store even before a manager exists and propagates write errors", async () => {
    expect(start(false).effectiveBackend).toBe("go");
    const native = provider();
    expect(claimPenDirectHintOwner(() => native, true)).toBe("rust");
    const go = vi.fn();
    await forgetPenDirectAddrsForEnvironment("env-a", storageWith([{ nodeId: NODE_A, environmentId: "env-a" }]), go);
    native.directHintsForgetStoredBefore.mockRejectedValueOnce(new Error("disk full"));
    await expect(forgetPenDirectAddrsForNodes([NODE_A, NODE_B], 0, go)).rejects.toThrow("disk full");
    await clearPenDirectAddrs(go);
    expect(native.directHintsForget.mock.calls).toEqual([[[NODE_A]]]);
    expect(native.directHintsForgetStoredBefore.mock.calls).toEqual([[[NODE_A, NODE_B], 0]]);
    expect(native.directHintsClear).toHaveBeenCalledOnce();
    expect(go).not.toHaveBeenCalled();
    expect(rust.forgetDirectAddrs).not.toHaveBeenCalled();
    expect(rust.clearDirectAddrs).not.toHaveBeenCalled();
  });

  it.each([-1, Infinity, NaN, 2 ** 63])("rejects invalid cutoff %s before any forget", async (ms) => {
    const native = provider();
    claimPenDirectHintOwner(() => native, true);
    await expect(forgetPenDirectAddrsForNodes([NODE_A], ms)).rejects.toThrow(/cutoff/);
    expect(native.directHintsForgetStoredBefore).not.toHaveBeenCalled();
    expect(native.directHintsForget).not.toHaveBeenCalled();
  });
});
