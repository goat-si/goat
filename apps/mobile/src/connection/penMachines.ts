import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { MAX_MANUAL_DIRECT_ROUTES, classifyDirectCandidate, mergeDirectRoutes, parseManualDirectRoute } from "@goat2/client";
import { EnvironmentId } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { offlineRevocation as appOfflineRevocation, type OfflineRevocation } from "./offlineRevocation";
import { nodeItems, serialized, type SecureItems } from "./penSecureItems";

export interface PenMachine {
  nodeId: string;
  noisePub: string;
  relays: readonly string[];
  /** The machine's direct addresses from its pairing QR v2 (CONTRACT v1.7); absent for a v1 QR. Dialled on every open. */
  direct?: readonly string[];
  /** Routes the person added on this phone (Part 8 TS-4): canonical, dialled before the QR's; absent when none. */
  manualDirect?: readonly string[];
  phoneKeyRef: string;
  pairedAt: number;
  deviceId?: string;
  environmentId?: string;
  label?: string;
  /** When the host refused this phone (4401) on an identity read: no longer listed; pair again or forget it. */
  refusedAt?: number;
  /**
   * The key this machine was stored with before an account approval replaced it (the phone had paired the machine
   * itself first). Signing the account out puts it back instead of forgetting the machine.
   */
  previousPhoneKeyRef?: string;
}

export type PenMachineStorage = SecureItems;

/** Most MagicDNS names one machine keeps (the Go phone client's maxNodeNames). */
export const MAX_MANUAL_DIRECT_NAMES = 2;

/** The direct candidates a dial to this machine passes on: the phone's routes, then the pairing QR's. */
export function penMachineDirect(machine: Pick<PenMachine, "direct" | "manualDirect">): string[] {
  return mergeDirectRoutes(machine.manualDirect ?? [], machine.direct ?? []);
}

/** Throws unless routes are canonical candidates the phone dials, at most four, at most two of them names. */
function checkManualDirect(routes: readonly string[]): void {
  if (routes.length > MAX_MANUAL_DIRECT_ROUTES) throw new Error("a machine keeps at most four added routes");
  let names = 0;
  for (const route of routes) {
    const parsed = parseManualDirectRoute(route, 0);
    if (!parsed.ok) throw new Error(`not a route this phone dials (${parsed.reason})`);
    if (parsed.route !== route) throw new Error("a route must be canonical");
    if (classifyDirectCandidate(route) === "magicdns") names++;
  }
  if (names > MAX_MANUAL_DIRECT_NAMES) throw new Error("a machine keeps at most two MagicDNS names");
  if (new Set(routes).size !== routes.length) throw new Error("a route is named twice");
}

/** One SecureStore item per machine (goat.pen.machine.<nodeId>), listed by goat.pen.machines. */
export const MACHINE_INDEX_KEY = "goat.pen.machines";
export const MACHINE_KEY_PREFIX = "goat.pen.machine.";

/**
 * The longest removeByPhoneKeyRef holds the machines' write queue for the forget of their direct addresses (a native
 * call that may write the cache file): a slow store must not stall every later pairing write.
 */
export const FORGET_DIRECT_ADDRS_WAIT_MS = 2000;

/** Whether work settled successfully within ms (false on a rejection or the bound). */
async function settledWithin(work: Promise<void>, ms: number): Promise<boolean> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const bound = new Promise<boolean>((resolve) => {
    timer = setTimeout(() => resolve(false), ms);
  });
  try {
    return await Promise.race([work.then(() => true, () => false), bound]);
  } finally {
    clearTimeout(timer);
  }
}

type PairingListener = (nodeId: string, machine: PenMachine | null) => void;
const pairingListeners = new WeakMap<PenMachineStorage, Set<PairingListener>>();

export function subscribePenMachineRecords(storage: PenMachineStorage, listener: PairingListener) {
  const listeners = pairingListeners.get(storage) ?? new Set<PairingListener>();
  pairingListeners.set(storage, listeners);
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function penMachineRecords(storage: PenMachineStorage) {
  const items = nodeItems(storage, MACHINE_INDEX_KEY, MACHINE_KEY_PREFIX, "Pen machine record");
  const read = async (nodeId: string): Promise<PenMachine | undefined> => {
    const raw = await items.get(nodeId);
    if (raw === null) return undefined;
    const machine = JSON.parse(raw) as PenMachine;
    if (machine.nodeId !== nodeId) throw new Error("Pen machine record is damaged");
    return machine;
  };
  return {
    ...items,
    async set(nodeId: string, value: string) {
      await items.set(nodeId, value);
      const listeners = pairingListeners.get(storage);
      if (!listeners?.size) return;
      const machine = JSON.parse(value) as PenMachine;
      for (const listener of listeners) listener(nodeId, machine);
    },
    async remove(nodeId: string) {
      await items.remove(nodeId);
      for (const listener of pairingListeners.get(storage) ?? []) listener(nodeId, null);
    },
    read,
    async list(): Promise<PenMachine[]> {
      const machines: PenMachine[] = [];
      for (const nodeId of await items.ids()) {
        const machine = await read(nodeId);
        if (!machine) throw new Error("Pen machine record is missing");
        machines.push(machine);
      }
      return machines;
    },
  };
}

export function penMachineTarget(machine: PenMachine, environmentId: string, label: string) {
  const direct = penMachineDirect(machine);
  return new Goat2PenConnectionTarget({
    environmentId: Schema.decodeUnknownSync(EnvironmentId)(environmentId), label, connectionId: `pen:${machine.nodeId}`, nodeId: machine.nodeId,
    noisePub: machine.noisePub, relays: machine.relays, phoneKeyRef: machine.phoneKeyRef,
    ...(direct.length > 0 ? { direct } : {}),
  });
}

/** A machine's answer about a phone key the record no longer holds (a re-pairing replaced it): discarded. */
export class StalePenMachineAnswerError extends Error {
  constructor() {
    super("the machine answered about a key this phone no longer uses for it");
    this.name = "StalePenMachineAnswerError";
  }
}

/**
 * `offline` hears the machine's answers about this phone (P9-2): `admitted` when it names this phone (phone_hello),
 * `refused` when it no longer lists it. The machine's offline approval data fails closed on the second.
 */
export function createPenMachines(
  storage: PenMachineStorage,
  register: (target: Goat2PenConnectionTarget) => Promise<void>,
  filter: (relays: readonly string[], direct?: readonly string[]) => Promise<string[]>,
  offline: Pick<OfflineRevocation, "refused" | "admitted"> = appOfflineRevocation,
) {
  const items = penMachineRecords(storage);
  const write = <T>(operation: () => Promise<T>) => serialized(storage, "pen-machines", operation);
  const { read, list } = items;
  const put = async (machine: PenMachine) => {
    const safe = { ...machine, relays: await filter(machine.relays, penMachineDirect(machine)) };
    await write(() => items.set(safe.nodeId, JSON.stringify(safe)));
  };
  /**
   * `phoneKeyRef` is the key the answer came through; when given and the record holds another key (a re-pairing
   * replaced it while the read was out), the answer is discarded with StalePenMachineAnswerError.
   */
  const completeMachineIdentity = async (
    nodeId: string,
    identity: { environmentId: string; label: string },
    phoneKeyRef?: string,
  ) => {
    const environmentId = Schema.decodeUnknownSync(EnvironmentId)(identity.environmentId);
    if (!identity.label.trim()) throw new Error("Pen machine label is empty");
    // Read, merge and write in one queued step, so a put queued before this one is merged, never overwritten.
    const completed = await write(async () => {
      const machine = await read(nodeId);
      if (!machine) throw new Error("Pen machine is unavailable");
      if (phoneKeyRef !== undefined && machine.phoneKeyRef !== phoneKeyRef) throw new StalePenMachineAnswerError();
      const { refusedAt: _refused, ...rest } = machine;
      const next = { ...rest, relays: await filter(machine.relays, penMachineDirect(machine)), environmentId, label: identity.label };
      await items.set(nodeId, JSON.stringify(next));
      return next;
    });
    await offline.admitted(environmentId, completed.phoneKeyRef);
    await register(penMachineTarget(completed, environmentId, identity.label));
    return completed;
  };
  /**
   * Atomically persists a completed machine record in one serialized write and registers it ONLY if
   * `isSessionCurrent()` still holds; if sign-out races the write, removes the record before registering.
   */
  const putCompletedMachine = async (
    machine: PenMachine,
    identity: { environmentId: string; label: string },
    isSessionCurrent?: () => boolean,
  ) => {
    const environmentId = Schema.decodeUnknownSync(EnvironmentId)(identity.environmentId);
    if (!identity.label.trim()) throw new Error("Pen machine label is empty");
    if (isSessionCurrent && !isSessionCurrent()) return undefined;
    let priorRecord: PenMachine | undefined;
    const completed = await write(async () => {
      if (isSessionCurrent && !isSessionCurrent()) return undefined;
      const existing = await read(machine.nodeId);
      priorRecord = existing;
      const merged = { ...(existing ?? {}), ...machine };
      const { refusedAt: _refused, ...rest } = merged;
      const next: PenMachine = {
        ...rest,
        // Keep the key the phone paired this machine with itself, so removing the account restores it.
        ...(existing && existing.phoneKeyRef !== machine.phoneKeyRef
          ? { previousPhoneKeyRef: existing.previousPhoneKeyRef ?? existing.phoneKeyRef }
          : {}),
        relays: await filter(merged.relays, penMachineDirect(merged)),
        environmentId,
        label: identity.label,
      };
      if (isSessionCurrent && !isSessionCurrent()) return undefined;
      await items.set(machine.nodeId, JSON.stringify(next));
      if (isSessionCurrent && !isSessionCurrent()) {
        if (!existing) {
          await items.remove(machine.nodeId);
        } else {
          await items.set(machine.nodeId, JSON.stringify(existing));
        }
        return undefined;
      }
      return next;
    });
    if (!completed) return undefined;
    if (isSessionCurrent && !isSessionCurrent()) {
      await write(async () => {
        if (!priorRecord) {
          await items.remove(machine.nodeId);
        } else {
          await items.set(machine.nodeId, JSON.stringify(priorRecord));
        }
      });
      return undefined;
    }
    await offline.admitted(environmentId, completed.phoneKeyRef);
    await register(penMachineTarget(completed, environmentId, identity.label));
    return completed;
  };
  /**
   * Replaces the routes the person added for this machine (Part 8 TS-4) and registers the machine again when it is
   * known, so its next dial races them. An empty list removes them.
   */
  const setManualDirect = async (nodeId: string, routes: readonly string[]) => {
    checkManualDirect(routes);
    const saved = await write(async () => {
      const machine = await read(nodeId);
      if (!machine) throw new Error("Pen machine is unavailable");
      const { manualDirect: _old, ...rest } = machine;
      const next: PenMachine = routes.length > 0 ? { ...rest, manualDirect: [...routes] } : rest;
      const safe = { ...next, relays: await filter(next.relays, penMachineDirect(next)) };
      await items.set(nodeId, JSON.stringify(safe));
      return safe;
    });
    if (saved.environmentId && saved.label) await register(penMachineTarget(saved, saved.environmentId, saved.label));
    return saved;
  };
  /**
   * `phoneKeyRef` is the key the machine refused. When the record holds another key (a re-pairing replaced it
   * meanwhile), nothing is marked or wiped and this returns false; otherwise true.
   */
  const markRefused = async (nodeId: string, at: number, phoneKeyRef?: string): Promise<boolean> => {
    const refused = await write(async () => {
      const machine = await read(nodeId);
      if (!machine) throw new Error("Pen machine is unavailable");
      if (phoneKeyRef !== undefined && machine.phoneKeyRef !== phoneKeyRef) return null;
      await items.set(nodeId, JSON.stringify({ ...machine, refusedAt: at }));
      return machine;
    });
    if (refused === null) return false;
    // A machine refused before its identity was read never had offline data saved under an environment.
    if (refused.environmentId !== undefined) {
      await offline.refused(refused.environmentId, refused.phoneKeyRef);
    }
    return true;
  };
  /**
   * Drops this phone key from every machine stored with it (an account's machines on sign-out) in one queued step:
   * a machine the phone had paired itself before goes back to its own key and is registered again; the rest are removed.
   * With forgetDirectAddrs, the direct addresses of every one of those machines (removed and restored) are forgotten
   * first, inside the same queued step and bounded by FORGET_DIRECT_ADDRS_WAIT_MS: a pairing queued after this step can
   * only learn addresses after the forget, and the forget raises each node's generation so a late refusal to a dial made
   * with the retired key cannot touch what a restored or new pairing learns. hintsForgotten reports whether it finished.
   */
  const removeByPhoneKeyRef = async (
    phoneKeyRef: string,
    forgetDirectAddrs?: (nodeIds: readonly string[], storedBeforeMs: number) => Promise<void>,
  ) => {
    const outcome = await write(async () => {
      const removed: PenMachine[] = [];
      const restored: PenMachine[] = [];
      const matched: PenMachine[] = [];
      for (const nodeId of await items.ids()) {
        const stored = await read(nodeId);
        if (stored?.phoneKeyRef === phoneKeyRef) matched.push(stored);
      }
      // The cutoff is taken right before the forget: what the machines' nodes told this phone up to now, or later to a
      // dial begun by now, goes; a forget that completes after this step (the bound below) still leaves what the dials
      // of a pairing queued after it learn.
      const storedBeforeMs = Date.now();
      const hintsForgotten =
        forgetDirectAddrs === undefined || matched.length === 0
          ? true
          : await settledWithin(
              Promise.resolve().then(() => forgetDirectAddrs(matched.map((machine) => machine.nodeId), storedBeforeMs)),
              FORGET_DIRECT_ADDRS_WAIT_MS,
            );
      for (const stored of matched) {
        const { previousPhoneKeyRef, refusedAt: _accountRefusal, ...rest } = stored;
        if (previousPhoneKeyRef && previousPhoneKeyRef !== phoneKeyRef) {
          const back: PenMachine = { ...rest, phoneKeyRef: previousPhoneKeyRef };
          await items.set(stored.nodeId, JSON.stringify(back));
          restored.push(back);
        } else {
          await items.remove(stored.nodeId);
          removed.push(stored);
        }
      }
      return { removed, restored, hintsForgotten };
    });
    for (const machine of outcome.restored) {
      if (machine.environmentId && machine.label) await register(penMachineTarget(machine, machine.environmentId, machine.label));
    }
    const { hintsForgotten, ...records } = outcome;
    return forgetDirectAddrs === undefined ? records : { ...records, hintsForgotten };
  };
  return { list, load: read, put, completeMachineIdentity, putCompletedMachine, markRefused, setManualDirect, removeByPhoneKeyRef };
}
