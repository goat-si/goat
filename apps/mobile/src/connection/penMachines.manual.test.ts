import { describe, expect, it } from "vite-plus/test";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { createPenMachines, penMachineDirect, type PenMachine } from "./penMachines";

const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const paired: PenMachine = {
  nodeId,
  noisePub: "pub",
  relays: ["wss://relay.example"],
  direct: ["100.101.1.2:47021", "192.168.1.5:47021"],
  phoneKeyRef: "goat.pen.key.a",
  pairedAt: 1,
  environmentId: "env-1",
  label: "Studio",
};

function memory() {
  const values = new Map<string, string>();
  return {
    getItem: async (key: string) => values.get(key) ?? null,
    setItem: async (key: string, value: string) => void values.set(key, value),
    removeItem: async (key: string) => void values.delete(key),
  };
}

function setup() {
  const targets: Goat2PenConnectionTarget[] = [];
  const machines = createPenMachines(memory(), async (target) => void targets.push(target), async (relays) => [...relays]);
  return { machines, targets };
}

describe("manual direct routes (Part 8 TS-4)", () => {
  it("keeps the routes added on the phone apart from the pairing's and dials both, the phone's first", async () => {
    const { machines, targets } = setup();
    await machines.put(paired);
    const saved = await machines.setManualDirect(nodeId, ["studio.tail1234.ts.net:47021", "100.101.1.2:47021"]);
    expect(saved.manualDirect).toEqual(["studio.tail1234.ts.net:47021", "100.101.1.2:47021"]);
    expect(saved.direct).toEqual(paired.direct);
    expect(penMachineDirect(saved)).toEqual(["studio.tail1234.ts.net:47021", "100.101.1.2:47021", "192.168.1.5:47021"]);
    expect(targets.at(-1)).toMatchObject({ nodeId, environmentId: "env-1", direct: penMachineDirect(saved) });
    const cleared = await machines.setManualDirect(nodeId, []);
    expect(cleared.manualDirect).toBeUndefined();
    expect(targets.at(-1)?.direct).toEqual(paired.direct);
  });

  it("refuses a route the dialer would drop, more than four routes or more than two names", async () => {
    const { machines } = setup();
    await machines.put(paired);
    await expect(machines.setManualDirect(nodeId, ["8.8.8.8:47021"])).rejects.toThrow("public");
    await expect(machines.setManualDirect(nodeId, ["100.101.1.2"])).rejects.toThrow("port");
    await expect(machines.setManualDirect(nodeId, ["[FD7A:115C:A1E0::9]:47021"])).rejects.toThrow("canonical");
    await expect(
      machines.setManualDirect(nodeId, ["10.0.0.1:1", "10.0.0.2:1", "10.0.0.3:1", "10.0.0.4:1", "10.0.0.5:1"]),
    ).rejects.toThrow("four");
    await expect(
      machines.setManualDirect(nodeId, ["a.tail1.ts.net:1", "b.tail1.ts.net:1", "c.tail1.ts.net:1"]),
    ).rejects.toThrow("two");
    expect((await machines.load(nodeId))?.manualDirect).toBeUndefined();
  });

  it("saves routes for a machine still waiting for its identity without registering it", async () => {
    const { machines, targets } = setup();
    const { environmentId: _e, label: _l, ...pending } = paired;
    await machines.put(pending);
    await machines.setManualDirect(nodeId, ["100.64.0.7:47021"]);
    expect(targets).toEqual([]);
    const completed = await machines.completeMachineIdentity(nodeId, { environmentId: "env-1", label: "Studio" });
    expect(completed.manualDirect).toEqual(["100.64.0.7:47021"]);
    expect(targets.at(-1)?.direct).toEqual(["100.64.0.7:47021", ...paired.direct!]);
  });
});
