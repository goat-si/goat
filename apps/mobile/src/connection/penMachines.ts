import { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import { EnvironmentId } from "@goat/contracts";
import * as Schema from "effect/Schema";

export interface PenMachine {
  nodeId: string;
  noisePub: string;
  relays: readonly string[];
  phoneKeyRef: string;
  pairedAt: number;
  deviceId?: string;
  environmentId?: string;
  label?: string;
}

export interface PenMachineStorage {
  getItem(key: string): Promise<string | null>;
  setItem(key: string, value: string): Promise<void>;
}

const MACHINE_LIST_KEY = "goat.pen.machines.v1";
let writeQueue: Promise<void> = Promise.resolve();

export function createPenMachines(storage: PenMachineStorage, register: (target: Goat2PenConnectionTarget) => Promise<void>, filter: (relays: readonly string[]) => Promise<string[]>) {
  const list = async (): Promise<PenMachine[]> => {
    const raw = await storage.getItem(MACHINE_LIST_KEY);
    return raw === null ? [] : JSON.parse(raw) as PenMachine[];
  };
  const load = async (nodeId: string) => (await list()).find((machine) => machine.nodeId === nodeId);
  const put = async (machine: PenMachine) => {
    const safe = { ...machine, relays: await filter(machine.relays) };
    const write = writeQueue.catch(() => undefined).then(async () => {
      const current = await list();
      await storage.setItem(MACHINE_LIST_KEY, JSON.stringify([...current.filter((item) => item.nodeId !== safe.nodeId), safe]));
    });
    writeQueue = write;
    await write;
  };
  const completeMachineIdentity = async (nodeId: string, identity: { environmentId: string; label: string }) => {
    const machine = await load(nodeId);
    if (!machine) throw new Error("Pen machine is unavailable");
    const environmentId = Schema.decodeUnknownSync(EnvironmentId)(identity.environmentId);
    if (!identity.label.trim()) throw new Error("Pen machine label is empty");
    const relays = await filter(machine.relays);
    const completed = { ...machine, relays, environmentId, label: identity.label };
    await put(completed);
    await register(new Goat2PenConnectionTarget({
      environmentId, label: identity.label, connectionId: `pen:${nodeId}`, nodeId,
      noisePub: machine.noisePub, relays, phoneKeyRef: machine.phoneKeyRef,
    }));
    return completed;
  };
  return { list, load, put, completeMachineIdentity };
}
