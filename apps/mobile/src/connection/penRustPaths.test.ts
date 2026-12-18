import { describe, expect, it, vi } from "vite-plus/test";

import { forgetPenPathsEverywhere, setRustPenPathsNativeForTests, type PenPathForgetters } from "./penRustPaths";

// A network path change reaches every Rust dialer once (mobile Pen L2-E; Rust only since L3-A): through the hint store,
// else the Rust socket adapter, else the process-wide forget (Rust HTTP alone).
function world(options: { hints: boolean; adapter: boolean }) {
  const calls: string[] = [];
  const forgetters: PenPathForgetters = {
    rustHints: options.hints ? { directHintsNetworkChanged: async () => void calls.push("hints") } : null,
    rustSocketAdapter: async () =>
      options.adapter ? { forgetRelayWinners: async () => void calls.push("adapter") } : null,
  };
  setRustPenPathsNativeForTests({ penForgetPaths: () => void calls.push("paths"), penRetireTunnels: () => 0 });
  return { calls, forgetters };
}

describe("forgetPenPathsEverywhere", () => {
  it.each([
    { hints: true, adapter: true, want: ["hints"] },
    { hints: true, adapter: false, want: ["hints"] },
    { hints: false, adapter: true, want: ["adapter"] },
    { hints: false, adapter: false, want: ["paths"] },
  ])("hints=$hints adapter=$adapter reaches $want", async ({ want, ...options }) => {
    const w = world(options);
    await forgetPenPathsEverywhere(w.forgetters);
    expect(w.calls).toEqual(want);
  });

  it("forgets the Rust paths when the socket adapter lookup fails", async () => {
    const w = world({ hints: false, adapter: false });
    await forgetPenPathsEverywhere({
      ...w.forgetters,
      rustSocketAdapter: vi.fn(async () => {
        throw new Error("lookup failed");
      }),
    });
    expect(w.calls).toEqual(["paths"]);
  });

  it("resolves when the hint store's forget fails", async () => {
    const w = world({ hints: false, adapter: false });
    await expect(forgetPenPathsEverywhere({
      ...w.forgetters,
      rustHints: { directHintsNetworkChanged: async () => { throw new Error("store gone"); } },
    })).resolves.toBeUndefined();
  });

  it("skips a binary without the process-wide functions", async () => {
    setRustPenPathsNativeForTests({});
    await expect(forgetPenPathsEverywhere({ rustHints: null, rustSocketAdapter: async () => null })).resolves.toBeUndefined();
  });
});
