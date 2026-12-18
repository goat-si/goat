import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const native = vi.hoisted(() => ({ shell: null as Record<string, unknown> | null, lookups: [] as string[] }));
vi.mock("../native/lazyNativeModules", () => ({
  loadExpo: async () => ({
    requireOptionalNativeModule: (name: string) => {
      native.lookups.push(name);
      return name === "GoatPenShell" ? native.shell : null;
    },
  }),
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
    goNativeEntries: vi.fn(() => []),
    ...overrides,
  };
}

afterEach(() => {
  resetPenShellForTests();
  native.shell = null;
  native.lookups.length = 0;
});

describe("penShell (mobile Pen L1-E; Go-free only since L3-A)", () => {
  it("reads the Go-free shell and looks up no other module", async () => {
    native.shell = shellNative();
    const shell = await loadPenShell();
    expect(shell.lanCandidates("node")).toEqual(["10.0.0.1:4000", "[fd7a::1]:4000"]);
    expect(await shell.lanDiscoveryStatus("node")).toEqual({
      permission: "granted", browsing: true, advertised: false, resolved: false, lastResult: "",
    });
    expect(await shell.localTailnet()).toBe(true);
    expect(shell.goNativeEntries()).toEqual([]);
    shell.addNetworkPathListener(() => undefined);
    shell.addLanCandidateListener(() => undefined);
    shell.addBackgroundQuiesceListener(() => undefined);
    expect((native.shell as ReturnType<typeof shellNative>).addListener.mock.calls.map(([name]) => name)).toEqual([
      "onPenShellNetworkPath", "onPenShellLanCandidate", "onPenShellBackgroundQuiesce",
    ]);
    expect(native.lookups).toEqual(["GoatPenShell"]);
  });

  it("reports the native Go record as read, and unknown when it cannot be read", async () => {
    native.shell = shellNative({ goNativeEntries: vi.fn(() => ["relayList"]) });
    expect((await loadPenShell()).goNativeEntries()).toEqual(["relayList"]);
    resetPenShellForTests();
    native.shell = shellNative({ goNativeEntries: vi.fn(() => { throw new Error("registry unavailable"); }) });
    expect((await loadPenShell()).goNativeEntries()).toBeNull();
    resetPenShellForTests();
    native.shell = shellNative({ goNativeEntries: vi.fn(() => ["dial", 3]) });
    expect((await loadPenShell()).goNativeEntries()).toBeNull();
  });

  it("rejects on a native build without the shell, and never falls back to GoatPen", async () => {
    await expect(loadPenShell()).rejects.toThrow(/no GoatPenShell/);
    expect(native.lookups).toEqual(["GoatPenShell"]);
    // The next call looks again (a rejection is not cached).
    native.shell = shellNative();
    await expect(loadPenShell()).resolves.toBeDefined();
  });
});
