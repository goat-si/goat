import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const rust = vi.hoisted(() => ({ adapter: null as null | { forgetNodeRelayWinner: (nodeId: string) => Promise<void> } }));
vi.mock("./penTransportBridge", () => ({ activeRustPenAdapter: () => rust.adapter }));
vi.mock("./penShell", () => ({ loadPenShell: async () => ({}) }));
import { forgetMachineRelayWinner } from "./penDirectNative";

const NODE = "a".repeat(26);

describe("Try direct connection: the relay win is forgotten in the Rust transport (no Go since L3-A)", () => {
  beforeEach(() => {
    rust.adapter = null;
  });

  it("clears the active Rust transport's record", async () => {
    const forget = vi.fn().mockResolvedValue(undefined);
    rust.adapter = { forgetNodeRelayWinner: forget };
    await forgetMachineRelayWinner(NODE);
    expect(forget).toHaveBeenCalledWith(NODE);
  });

  it("resolves without a Rust transport, and when an older Rust build lacks the call", async () => {
    await expect(forgetMachineRelayWinner(NODE)).resolves.toBeUndefined();
    rust.adapter = { forgetNodeRelayWinner: vi.fn().mockRejectedValue(new Error("older Rust build")) };
    await expect(forgetMachineRelayWinner(NODE)).resolves.toBeUndefined();
  });
});
