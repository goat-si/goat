import { describe, expect, it, vi } from "vite-plus/test";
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

  it("tells the offline data when a machine lists this phone again and when it refuses it", async () => {
    const s = gatedStorage();
    const offline = {
      refused: vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {}),
      admitted: vi.fn(async (_environmentId: string | undefined, _phoneKeyRef: string) => {}),
    };
    const machines = createPenMachines(s.storage, async () => {}, async (relays) => [...relays], offline);
    await machines.put(machine);
    // No environment yet: nothing was ever saved for it.
    await machines.markRefused(nodeId, 5);
    expect(offline.refused).not.toHaveBeenCalled();

    await machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Mac" });
    expect(offline.admitted.mock.calls).toEqual([["env-1", "goat.pen.key.old"]]);

    await machines.markRefused(nodeId, 6);
    expect(offline.refused.mock.calls).toEqual([["env-1", "goat.pen.key.old"]]);
    // The refusal names the key it was about; the offline module decides whether it is stale.
    await machines.markRefused(nodeId, 7, "goat.pen.key.replaced");
    expect(offline.refused.mock.calls.at(-1)).toEqual(["env-1", "goat.pen.key.replaced"]);

    // Editing routes registers the machine again but is no answer from it.
    await machines.setManualDirect(nodeId, []);
    expect(offline.admitted).toHaveBeenCalledTimes(1);

    const other = "bbbbbbbbbbbbbbbbbbbbbbbbba";
    await machines.putCompletedMachine(
      { ...machine, nodeId: other, phoneKeyRef: "goat.pen.key.studio" },
      { environmentId: "env-2", label: "Studio" },
    );
    expect(offline.admitted.mock.calls).toEqual([
      ["env-1", "goat.pen.key.old"],
      ["env-2", "goat.pen.key.studio"],
    ]);
  });
});
