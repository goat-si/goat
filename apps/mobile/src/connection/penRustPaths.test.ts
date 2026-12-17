import { describe, expect, it, vi } from "vite-plus/test";

import { forgetPenPathsEverywhere, setRustPenPathsNativeForTests, type PenPathForgetters } from "./penRustPaths";

// A network path change reaches every transport of the launch once (mobile Pen L2-E): Go where this process dialed with
// it; Rust through the hint store, else the Rust socket adapter, else the process-wide forget (Rust HTTP alone).
function world(options: { goUsed: boolean; hints: boolean; adapter: boolean }) {
  const calls: string[] = [];
  const forgetters: PenPathForgetters = {
    goTransportUsed: async () => options.goUsed,
    forgetGo: async () => void calls.push("go"),
    rustHints: options.hints ? { directHintsNetworkChanged: async () => void calls.push("hints") } : null,
    rustSocketAdapter: async () =>
      options.adapter ? { forgetRelayWinners: async () => void calls.push("adapter") } : null,
  };
  setRustPenPathsNativeForTests({ penForgetPaths: () => void calls.push("paths"), penRetireTunnels: () => 0 });
  return { calls, forgetters };
}

describe("forgetPenPathsEverywhere", () => {
  it.each([
    { goUsed: false, hints: true, adapter: true, want: ["hints"] },
    { goUsed: true, hints: true, adapter: false, want: ["go", "hints"] },
    { goUsed: false, hints: false, adapter: true, want: ["adapter"] },
    { goUsed: true, hints: false, adapter: false, want: ["go", "paths"] },
    { goUsed: false, hints: false, adapter: false, want: ["paths"] },
  ])("go=$goUsed hints=$hints adapter=$adapter reaches $want", async ({ want, ...options }) => {
    const w = world(options);
    await forgetPenPathsEverywhere(w.forgetters);
    expect([...w.calls].sort()).toEqual([...want].sort());
  });

  it("forgets the Rust paths when the socket adapter lookup fails, and survives a failing Go forget", async () => {
    const w = world({ goUsed: true, hints: false, adapter: false });
    await forgetPenPathsEverywhere({
      ...w.forgetters,
      forgetGo: async () => {
        throw new Error("go module gone");
      },
      rustSocketAdapter: vi.fn(async () => {
        throw new Error("lookup failed");
      }),
    });
    expect(w.calls).toEqual(["paths"]);
  });

  it("starts the Rust forget without waiting for Go's", async () => {
    const w = world({ goUsed: true, hints: false, adapter: false });
    const goPending = Promise.withResolvers<void>();
    const all = forgetPenPathsEverywhere({ ...w.forgetters, forgetGo: () => goPending.promise });
    await vi.waitFor(() => expect(w.calls).toEqual(["paths"]));
    goPending.resolve();
    await all;
  });

  it("skips a binary without the process-wide functions", async () => {
    setRustPenPathsNativeForTests({});
    const w = { goTransportUsed: async () => false, forgetGo: vi.fn(), rustHints: null, rustSocketAdapter: async () => null };
    await expect(forgetPenPathsEverywhere(w)).resolves.toBeUndefined();
  });
});
