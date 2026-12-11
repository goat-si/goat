import { describe, expect, it, vi } from "vite-plus/test";

import { createOfflineRevocation } from "./offlineRevocation";

/** Lets in-memory promise chains settle (no timers, no waiting on a child). */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
}

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe("offline revocation (P9-2 wired to the Pen refusal answers)", () => {
  it("fails a refused machine's offline data closed once per refusal", async () => {
    const wipeRevoked = vi.fn(async (_environmentId: string) => {});
    const reinstate = vi.fn(async (_environmentId: string) => {});
    const revocation = createOfflineRevocation({ wipeRevoked, reinstate });

    await revocation.refused("env-1", "key-a");
    // Every redial after a removal gets the same answer: the data is wiped once, not on every dial.
    await revocation.refused("env-1", "key-a");
    await revocation.refused("env-1", "key-a");

    expect(wipeRevoked.mock.calls).toEqual([["env-1"]]);
    expect(reinstate).not.toHaveBeenCalled();
  });

  it("ignores a refusal for a machine whose environment is not known yet", async () => {
    const wipeRevoked = vi.fn(async (_environmentId: string) => {});
    const revocation = createOfflineRevocation({ wipeRevoked, reinstate: async () => {} });
    await revocation.refused(undefined, "key-a");
    await revocation.refused("", "key-a");
    expect(wipeRevoked).not.toHaveBeenCalled();
  });

  it("lifts the refusal only after the wipe that came first has finished", async () => {
    const order: string[] = [];
    const wipeGate = deferred();
    const revocation = createOfflineRevocation({
      wipeRevoked: async (environmentId) => {
        order.push(`wipe:start:${environmentId}`);
        await wipeGate.promise;
        order.push(`wipe:end:${environmentId}`);
      },
      reinstate: async (environmentId) => {
        order.push(`reinstate:${environmentId}`);
      },
    });

    const refused = revocation.refused("env-1", "key-a");
    const admitted = revocation.admitted("env-1", "key-a");
    await settle();
    expect(order).toEqual(["wipe:start:env-1"]);
    wipeGate.resolve();
    await Promise.all([refused, admitted]);
    expect(order).toEqual(["wipe:start:env-1", "wipe:end:env-1", "reinstate:env-1"]);
  });

  it("wipes again when the same machine refuses after it was listed again", async () => {
    const wipeRevoked = vi.fn(async (_environmentId: string) => {});
    const reinstate = vi.fn(async (_environmentId: string) => {});
    const revocation = createOfflineRevocation({ wipeRevoked, reinstate });

    await revocation.refused("env-1", "key-a");
    await revocation.admitted("env-1", "key-a");
    await revocation.refused("env-1", "key-a");

    expect(wipeRevoked).toHaveBeenCalledTimes(2);
    expect(reinstate).toHaveBeenCalledTimes(1);
  });

  it("keeps machines apart", async () => {
    const wipeRevoked = vi.fn(async (_environmentId: string) => {});
    const revocation = createOfflineRevocation({ wipeRevoked, reinstate: async () => {} });
    await revocation.refused("env-1", "key-a");
    await revocation.refused("env-2", "key-a");
    expect(wipeRevoked.mock.calls).toEqual([["env-1"], ["env-2"]]);
  });

  it("reports a failed wipe, never throws it, and tries again on the next refusal", async () => {
    const errors: Array<[string, unknown]> = [];
    let fail = true;
    const wipeRevoked = vi.fn(async (_environmentId: string) => {
      if (fail) throw new Error("disk full");
    });
    const revocation = createOfflineRevocation({
      wipeRevoked,
      reinstate: async () => {},
      onError: (operation, error) => errors.push([operation, error]),
    });

    await expect(revocation.refused("env-1", "key-a")).resolves.toBeUndefined();
    expect(errors.map(([operation]) => operation)).toEqual(["wipe"]);
    fail = false;
    await revocation.refused("env-1", "key-a");
    expect(wipeRevoked).toHaveBeenCalledTimes(2);
  });
  it("ignores a late refusal from a key the machine no longer uses", async () => {
    const wipeRevoked = vi.fn(async (_environmentId: string) => {});
    const reinstate = vi.fn(async (_environmentId: string) => {});
    const revocation = createOfflineRevocation({ wipeRevoked, reinstate });

    // Re-paired with key B while a socket dialled with the old key A was still out.
    await revocation.admitted("env-1", "key-b");
    await revocation.refused("env-1", "key-a");
    expect(wipeRevoked).not.toHaveBeenCalled();

    // The machine refusing the key it holds now still fails closed.
    await revocation.refused("env-1", "key-b");
    expect(wipeRevoked.mock.calls).toEqual([["env-1"]]);
  });
});
