import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const go = vi.hoisted(() => ({ forgetNodeRelayWinner: vi.fn() }));
const rust = vi.hoisted(() => ({ adapter: null as null | { forgetNodeRelayWinner: (nodeId: string) => Promise<void> } }));
// Whether this process made a Go dial (the native shell's record): Go keeps a relay win only then.
const shell = vi.hoisted(() => ({ goTransportUsed: vi.fn(() => true) }));
vi.mock("../native/lazyNativeModules", () => ({ loadPenNative: async () => go }));
vi.mock("./penTransportBridge", () => ({ activeRustPenAdapter: () => rust.adapter }));
vi.mock("./penShell", () => ({ loadPenShell: async () => shell }));
import { forgetMachineRelayWinner } from "./penDirectNative";

const NODE = "a".repeat(26);

describe("Try direct connection: the relay win is forgotten in both transports", () => {
  beforeEach(() => {
    go.forgetNodeRelayWinner.mockReset().mockResolvedValue(undefined);
    shell.goTransportUsed.mockReturnValue(true);
    rust.adapter = null;
  });

  it("clears Go's and the active Rust transport's record", async () => {
    const forget = vi.fn().mockResolvedValue(undefined);
    rust.adapter = { forgetNodeRelayWinner: forget };
    await forgetMachineRelayWinner(NODE);
    expect(go.forgetNodeRelayWinner).toHaveBeenCalledWith(NODE);
    expect(forget).toHaveBeenCalledWith(NODE);
  });

  it("still clears Go's without a Rust transport, and either failing leaves the other", async () => {
    await forgetMachineRelayWinner(NODE);
    expect(go.forgetNodeRelayWinner).toHaveBeenCalledOnce();
    const forget = vi.fn().mockRejectedValue(new Error("older Rust build"));
    rust.adapter = { forgetNodeRelayWinner: forget };
    go.forgetNodeRelayWinner.mockRejectedValueOnce(new Error("older Go build"));
    await expect(forgetMachineRelayWinner(NODE)).resolves.toBeUndefined();
    expect(forget).toHaveBeenCalledWith(NODE);
  });

  it("leaves Go alone when this process made no Go dial (machine sockets on Rust)", async () => {
    const forget = vi.fn().mockResolvedValue(undefined);
    rust.adapter = { forgetNodeRelayWinner: forget };
    shell.goTransportUsed.mockReturnValue(false);
    await forgetMachineRelayWinner(NODE);
    expect(forget).toHaveBeenCalledWith(NODE);
    expect(go.forgetNodeRelayWinner).not.toHaveBeenCalled();
  });
});
