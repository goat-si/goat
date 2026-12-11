import { describe, expect, it } from "vite-plus/test";
import { createPenMachines, type PenMachine } from "./penMachines";

const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const machine: PenMachine = { nodeId, noisePub: "pub", relays: ["wss://relay.example"], phoneKeyRef: "goat.pen.key.old", pairedAt: 1 };

function gatedStorage() {
  const values = new Map<string, string>();
  let gate: Promise<void> | undefined;
  let blocked: () => void = () => {};
  return {
    values,
    /** The next write waits until release; waiting resolves once a write is held. */
    hold() {
      let open!: () => void;
      gate = new Promise((resolve) => { open = resolve; });
      const waiting = new Promise<void>((resolve) => { blocked = resolve; });
      return { waiting, release: () => { gate = undefined; open(); } };
    },
    storage: {
      getItem: async (key: string) => values.get(key) ?? null,
      setItem: async (key: string, value: string) => { const wait = gate; if (wait) { blocked(); await wait; } values.set(key, value); },
      removeItem: async (key: string) => { values.delete(key); },
    },
  };
}

describe("Pen machines", () => {
  it("merges the identity into a machine written by an earlier queued put", async () => {
    const s = gatedStorage();
    const targets: Array<{ phoneKeyRef: string }> = [];
    const machines = createPenMachines(s.storage, async (target) => { targets.push(target); }, async (relays) => [...relays]);
    await machines.put(machine);
    const held = s.hold();
    const replaced = machines.put({ ...machine, phoneKeyRef: "goat.pen.key.new" });
    await held.waiting;
    const completed = machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    // Let the identity call run as far as it can while the replacing write is held (in-memory storage: microtasks only).
    await new Promise((resolve) => setTimeout(resolve, 0));
    held.release();
    await replaced;
    expect(await completed).toMatchObject({ phoneKeyRef: "goat.pen.key.new", environmentId: "env-1" });
    expect(await machines.load(nodeId)).toMatchObject({ phoneKeyRef: "goat.pen.key.new", environmentId: "env-1", label: "Mac" });
    expect(targets[0]).toMatchObject({ phoneKeyRef: "goat.pen.key.new" });
  });

  it("removes only the machines stored with a given phone key and keeps the rest listed", async () => {
    const s = gatedStorage();
    const machines = createPenMachines(s.storage, async () => undefined, async (relays) => [...relays]);
    const accountKey = "goat.mobile.cloud.noiseKey.v1";
    await machines.put({ ...machine, nodeId: "bbbbbbbbbbbbbbbbbbbbbbbbbe", phoneKeyRef: accountKey });
    await machines.put(machine);
    await machines.put({ ...machine, nodeId: "cccccccccccccccccccccccccq", phoneKeyRef: accountKey });

    const { removed, restored } = await machines.removeByPhoneKeyRef(accountKey);

    expect(removed.map((m) => m.nodeId).sort()).toEqual(["bbbbbbbbbbbbbbbbbbbbbbbbbe", "cccccccccccccccccccccccccq"]);
    expect(restored).toEqual([]);
    expect((await machines.list()).map((m) => m.nodeId)).toEqual([nodeId]);
    expect(await machines.load("bbbbbbbbbbbbbbbbbbbbbbbbbe")).toBeUndefined();
    expect(await machines.removeByPhoneKeyRef(accountKey)).toEqual({ removed: [], restored: [] });
  });

  it("gives a machine the phone paired itself its own key back when the account that approved it signs out", async () => {
    const s = gatedStorage();
    const targets: Array<{ phoneKeyRef: string }> = [];
    const machines = createPenMachines(s.storage, async (target) => { targets.push(target); }, async (relays) => [...relays]);
    const accountKey = "goat.mobile.cloud.noiseKey.v1";
    // Paired from a QR code with its own key, then approved again through the account.
    await machines.put({ ...machine, environmentId: "env-1", label: "Mac" });
    await machines.putCompletedMachine({ ...machine, phoneKeyRef: accountKey, pairedAt: 2 }, { environmentId: "env-1", label: "Mac" });
    expect(await machines.load(nodeId)).toMatchObject({ phoneKeyRef: accountKey, previousPhoneKeyRef: "goat.pen.key.old" });

    const { removed, restored } = await machines.removeByPhoneKeyRef(accountKey);

    expect(removed).toEqual([]);
    expect(restored.map((m) => m.nodeId)).toEqual([nodeId]);
    const back = await machines.load(nodeId);
    expect(back).toMatchObject({ phoneKeyRef: "goat.pen.key.old", environmentId: "env-1", label: "Mac" });
    expect(back).not.toHaveProperty("previousPhoneKeyRef");
    expect(targets.at(-1)).toMatchObject({ phoneKeyRef: "goat.pen.key.old" });
  });
});
