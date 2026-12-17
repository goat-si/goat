import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({ shell: null as Record<string, unknown> | null, goatPen: { requested: 0 } }));
vi.mock("../native/lazyNativeModules", () => ({
  loadExpo: async () => ({ requireOptionalNativeModule: (name: string) => (name === "GoatPenShell" ? native.shell : null) }),
  loadPenNative: async () => {
    native.goatPen.requested += 1;
    return {
      lanCandidates: () => ["10.0.0.2:4000"],
      localTailnet: async () => null,
      networkPathSummary: async () => "satisfied|wifi",
      lanDiscoveryStatus: async () => null,
      addNetworkPathListener: () => ({ remove() {} }),
      addLanCandidateListener: () => ({ remove() {} }),
      addBackgroundQuiesceListener: () => ({ remove() {} }),
    };
  },
}));
import { loadPenShell, resetPenShellForTests } from "./penShell";

function shellNative(overrides: Record<string, unknown> = {}) {
  return {
    addListener: vi.fn((_name: string, _listener: (event: unknown) => void) => ({ remove() {} })),
    lanCandidates: vi.fn(() => "10.0.0.1:4000\n[fd7a::1]:4000"),
    lanDiscoveryStatus: vi.fn(async () => ({ permission: "granted", browsing: true, lastResult: "bogus" })),
    networkPathSummary: vi.fn(async () => null),
    localTailnet: vi.fn(async () => true),
    goTransportUsed: vi.fn(() => false),
    goNativeEntries: vi.fn(() => ["relayList"]),
    ...overrides,
  };
}

afterEach(() => {
  resetPenShellForTests();
  native.shell = null;
  native.goatPen.requested = 0;
});

describe("penShell (mobile Pen L1-E)", () => {
  it("reads the Go-free shell and never loads GoatPen", async () => {
    native.shell = shellNative();
    const shell = await loadPenShell();
    expect(shell.native).toBe("shell");
    expect(shell.lanCandidates("node")).toEqual(["10.0.0.1:4000", "[fd7a::1]:4000"]);
    expect(await shell.lanDiscoveryStatus("node")).toEqual({
      permission: "granted", browsing: true, advertised: false, resolved: false, lastResult: "",
    });
    expect(await shell.localTailnet()).toBe(true);
    expect(shell.goTransportUsed()).toBe(false);
    expect(shell.goNativeEntries()).toEqual(["relayList"]);
    shell.addNetworkPathListener(() => undefined);
    shell.addLanCandidateListener(() => undefined);
    shell.addBackgroundQuiesceListener(() => undefined);
    expect((native.shell as ReturnType<typeof shellNative>).addListener.mock.calls.map(([name]) => name)).toEqual([
      "onPenShellNetworkPath", "onPenShellLanCandidate", "onPenShellBackgroundQuiesce",
    ]);
    expect(native.goatPen.requested).toBe(0);
  });

  it("answers unknown Go evidence conservatively: Go housekeeping runs, the diagnostic says unknown", async () => {
    native.shell = shellNative({
      goTransportUsed: vi.fn(() => { throw new Error("registry unavailable"); }),
      goNativeEntries: vi.fn(() => { throw new Error("registry unavailable"); }),
    });
    const shell = await loadPenShell();
    expect(shell.goTransportUsed()).toBe(true);
    expect(shell.goNativeEntries()).toBeNull();
    resetPenShellForTests();
    native.shell = shellNative({ goNativeEntries: vi.fn(() => ["dial", 3]) });
    expect((await loadPenShell()).goNativeEntries()).toBeNull();
  });

  it("falls back to GoatPen on a native build without the shell", async () => {
    const shell = await loadPenShell();
    expect(shell.native).toBe("goat-pen");
    expect(shell.lanCandidates("node")).toEqual(["10.0.0.2:4000"]);
    expect(shell.goTransportUsed()).toBe(true);
    expect(shell.goNativeEntries()).toBeNull();
    expect(native.goatPen.requested).toBe(1);
  });
});
