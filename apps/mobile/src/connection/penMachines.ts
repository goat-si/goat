import { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import { EnvironmentId } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { nodeItems, serialized, type SecureItems } from "./penSecureItems";

export interface PenMachine {
  nodeId: string;
  noisePub: string;
  relays: readonly string[];
  /** The machine's direct addresses from its pairing QR v2 (CONTRACT v1.7); absent for a v1 QR. Dialled on every open. */
  direct?: readonly string[];
  phoneKeyRef: string;
  pairedAt: number;
  deviceId?: string;
  environmentId?: string;
  label?: string;
  /** When the host refused this phone (4401) on an identity read: no longer listed; pair again or forget it. */
  refusedAt?: number;
}

export type PenMachineStorage = SecureItems;

/** One SecureStore item per machine (goat.pen.machine.<nodeId>), listed by goat.pen.machines. */
export const MACHINE_INDEX_KEY = "goat.pen.machines";
export const MACHINE_KEY_PREFIX = "goat.pen.machine.";

export function createPenMachines(storage: PenMachineStorage, register: (target: Goat2PenConnectionTarget) => Promise<void>, filter: (relays: readonly string[], direct?: readonly string[]) => Promise<string[]>) {
  const items = nodeItems(storage, MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, "Pen machine record");
  const write = <T>(operation: () => Promise<T>) => serialized(storage, "pen-machines", operation);
  const read = async (nodeId: string): Promise<PenMachine | undefined> => {
    const raw = await items.get(nodeId);
    if (raw === null) return undefined;
    const machine = JSON.parse(raw) as PenMachine;
    if (machine.nodeId !== nodeId) throw new Error("Pen machine record is damaged");
    return machine;
  };
  const list = async (): Promise<PenMachine[]> => {
    const machines: PenMachine[] = [];
    for (const nodeId of await items.ids()) {
      const machine = await read(nodeId);
      if (!machine) throw new Error("Pen machine record is missing");
      machines.push(machine);
    }
    return machines;
  };
  const put = async (machine: PenMachine) => {
    const safe = { ...machine, relays: await filter(machine.relays, machine.direct) };
    await write(() => items.set(safe.nodeId, JSON.stringify(safe)));
  };
  const completeMachineIdentity = async (nodeId: string, identity: { environmentId: string; label: string }) => {
    const environmentId = Schema.decodeUnknownSync(EnvironmentId)(identity.environmentId);
    if (!identity.label.trim()) throw new Error("Pen machine label is empty");
    // Read, merge and write in one queued step, so a put queued before this one is merged, never overwritten.
    const completed = await write(async () => {
      const machine = await read(nodeId);
      if (!machine) throw new Error("Pen machine is unavailable");
      const { refusedAt: _refused, ...rest } = machine;
      const next = { ...rest, relays: await filter(machine.relays, machine.direct), environmentId, label: identity.label };
      await items.set(nodeId, JSON.stringify(next));
      return next;
    });
    await register(new Goat2PenConnectionTarget({
      environmentId, label: identity.label, connectionId: `pen:${nodeId}`, nodeId,
      noisePub: completed.noisePub, relays: completed.relays, phoneKeyRef: completed.phoneKeyRef,
      ...(completed.direct !== undefined && completed.direct.length > 0 ? { direct: [...completed.direct] } : {}),
    }));
    return completed;
  };
  const markRefused = (nodeId: string, at: number) => write(async () => {
    const machine = await read(nodeId);
    if (!machine) throw new Error("Pen machine is unavailable");
    await items.set(nodeId, JSON.stringify({ ...machine, refusedAt: at }));
  });
  return { list, load: read, put, completeMachineIdentity, markRefused };
}
