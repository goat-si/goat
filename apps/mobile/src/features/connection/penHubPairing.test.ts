import { describe, expect, it, vi } from "vite-plus/test";

const stored = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock("../../connection/penPairingPlatform", () => ({ getMobilePenMachines: async () => ({ list: stored.list }) }));
vi.mock("../../connection/penRelays", () => ({ decodeMobilePenPairQr: vi.fn(), loadPenRelays: async () => [] }));

import { selectPairedPenHub } from "./penHubPairing";

const machine = {
  nodeId: "node-new",
  noisePub: "pub",
  relays: [],
  phoneKeyRef: "key",
  pairedAt: 1,
  environmentId: "env-new",
  label: "Studio Mac",
};
const run = (overrides: Partial<Parameters<typeof selectPairedPenHub>[0]> = {}) => {
  const complete = vi.fn(async (_id: string) => true);
  const refresh = vi.fn(async () => undefined);
  const result = selectPairedPenHub({
    outcome: "completed",
    machineNodeId: "node-new",
    machines: [machine],
    complete,
    refresh,
    fallbackError: "Couldn't save the new hub.",
    isCurrent: () => true,
    ...overrides,
  });
  return { result, complete, refresh };
};

describe("selectPairedPenHub", () => {
  it("makes the identified machine the hub and reads the list again after the old hub goes", async () => {
    const view = run();
    await expect(view.result).resolves.toBeNull();
    expect(view.complete).toHaveBeenCalledWith("env-new");
    expect(view.refresh).toHaveBeenCalledOnce();
  });

  it("reads the stored machines itself when the screen's refresh failed", async () => {
    stored.list.mockResolvedValueOnce([machine]);
    const view = run({ machines: undefined });
    await expect(view.result).resolves.toBeNull();
    expect(view.complete).toHaveBeenCalledWith("env-new");
  });

  it("reports a failed read or save while the attempt is current, and nothing once it is stale", async () => {
    stored.list.mockRejectedValueOnce(new Error("keychain locked"));
    await expect(run({ machines: undefined }).result).resolves.toBe("keychain locked");
    const failing = vi.fn(async () => {
      throw "boom";
    });
    await expect(run({ complete: failing }).result).resolves.toBe("Couldn't save the new hub.");
    await expect(run({ complete: failing, isCurrent: () => false }).result).resolves.toBeNull();
  });

  it("keeps the old hub without a completed identity or a known environment", async () => {
    for (const overrides of [
      { outcome: "pending" as const },
      { outcome: "refused" as const },
      { machines: [{ ...machine, environmentId: undefined }] },
      { machines: [{ ...machine, refusedAt: 5 }] },
    ]) {
      const view = run(overrides);
      await expect(view.result).resolves.toBeNull();
      expect(view.complete).not.toHaveBeenCalled();
      expect(view.refresh).not.toHaveBeenCalled();
    }
  });
});
