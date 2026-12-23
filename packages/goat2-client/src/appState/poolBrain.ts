// The Pool's brain for every client (host_status.poolBrain, W2-Pool Step 3): which desktop answers for the Pool's main
// bot, the primary computer the owner names with pool_primary_set (or Auto), and the failover notice while the primary
// computer is asleep or offline. One reading for the web, the desktop tray and the phone. Pure: no React, Effect or DOM.
//
// Availability has two axes the clients word separately: the brain (does any desktop answer for the main bot now?) and
// the primary computer (is it awake?). "Brain online, primary asleep" is a stand-in; "brain offline, primary asleep" means
// messages wait until a desktop that may answer is back.
import type { CommandValue, FleetSnapshot, PoolBrainStatus, PoolFailoverNotice } from "@goat2/contracts-rs";
import { createOwnedFlags } from "../capability.ts";
import { fleetMachineState } from "../fleetMachineState.ts";

export type { PoolBrainStatus, PoolFailoverNotice } from "@goat2/contracts-rs";

/** A desktop of the fleet as the Pool views read it. */
export interface PoolMachine {
  readonly nodeId: string;
  readonly name: string;
  /** Reachable now (online and not switched off here). */
  readonly online: boolean;
}

/** The fleet snapshot's machines as Pool machines (the web and desktop fleet feed). */
export function poolMachinesFromFleet(snapshot: FleetSnapshot | null | undefined): PoolMachine[] {
  return (snapshot?.machines ?? []).map((m) => ({
    nodeId: m.status.machine.nodeId,
    name: m.status.machine.name,
    online: fleetMachineState(m.status) === "online",
  }));
}

/** A machine's name; a machine the list does not hold shows its id. */
export function poolMachineName(machines: readonly PoolMachine[] | null | undefined, nodeId: string): string {
  return machines?.find((m) => m.nodeId === nodeId)?.name ?? nodeId;
}

export interface PoolPrimaryChoice {
  readonly nodeId: string;
  readonly name: string;
  readonly online: boolean;
  readonly local: boolean;
}

/** The desktops the primary computer can be set to: this machine and the online machines of the fleet, plus the
 * current primary even while it sleeps (so it stays visible as the selection). This machine first, then online, by
 * name. A worker machine is refused by the Pool's record when picked. */
export function poolPrimaryChoices(brain: PoolBrainStatus, machines: readonly PoolMachine[] | null | undefined): PoolPrimaryChoice[] {
  const byId = new Map<string, PoolPrimaryChoice>();
  for (const machine of machines ?? []) {
    const local = machine.nodeId === brain.machine;
    if (machine.online || local) byId.set(machine.nodeId, { nodeId: machine.nodeId, name: machine.name, online: machine.online, local });
  }
  for (const nodeId of [brain.machine, brain.primarySet, brain.primary]) {
    if (nodeId && !byId.has(nodeId)) {
      const local = nodeId === brain.machine;
      byId.set(nodeId, { nodeId, name: poolMachineName(machines, nodeId), online: local, local });
    }
  }
  return [...byId.values()].sort(
    (a, b) => Number(b.local) - Number(a.local) || Number(b.online) - Number(a.online) || a.name.localeCompare(b.name),
  );
}

/** The pool_primary_set command body: names the primary computer, or Auto with null. */
export function poolPrimarySetFrame(machine: string | null): { readonly type: "pool_primary_set"; readonly primary?: string } {
  return machine === null ? { type: "pool_primary_set" } : { type: "pool_primary_set", primary: machine };
}

export type PoolPrimaryOutcome =
  | { readonly ok: true; readonly primarySet: string | null }
  | { readonly ok: false; readonly message: string | null };

/** The outcome of an answered pool_primary_set: the primary computer the record now names (null for Auto). */
export function poolPrimaryOutcomeFromValue(value: CommandValue | null | undefined): PoolPrimaryOutcome {
  return { ok: true, primarySet: value?.poolPrimary?.primarySet ?? null };
}

/** The outcome of a refused or failed pool_primary_set; message null: the host gave no reason. */
export function poolPrimaryFailure(error: unknown): PoolPrimaryOutcome {
  if (error instanceof Error) return { ok: false, message: error.message || null };
  if (typeof error === "object" && error !== null && typeof (error as { message?: unknown }).message === "string") {
    return { ok: false, message: (error as { message: string }).message || null };
  }
  return { ok: false, message: null };
}

/** The phone session's method that sends pool_primary_set (@goat2/client-runtime goat2/poolBrainMethods.ts). Input
 * `{ primary: string | null }`, answer a PoolPrimaryOutcome. */
export const GOAT2_POOL_PRIMARY_SET_METHOD = "goat2.poolPrimarySet" as const;

// Dismissed failover notices: a notice id changes with every new brain lease, so a dismissal hides that failover only.
export const MAX_DISMISSED_FAILOVERS = 16;

/** The dismissed ids a store kept (JSON list); anything else reads as none. */
export function parseDismissedFailovers(raw: string | null | undefined): string[] {
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string").slice(-MAX_DISMISSED_FAILOVERS) : [];
  } catch {
    return [];
  }
}

/** The list with one more dismissed id, newest last, at most MAX_DISMISSED_FAILOVERS; the same list when it is in. */
export function addDismissedFailover(ids: readonly string[], id: string): readonly string[] {
  return ids.includes(id) ? ids : [...ids, id].slice(-MAX_DISMISSED_FAILOVERS);
}

/** The failover notice to show: the status's notice unless it was dismissed. */
export function visibleFailover(brain: PoolBrainStatus | null | undefined, dismissed: readonly string[]): PoolFailoverNotice | null {
  const notice = brain?.failover ?? null;
  return notice && !dismissed.includes(notice.id) ? notice : null;
}

/** A stable key for one status's content, so a client can skip a status that changed nothing. */
export function poolBrainKey(brain: PoolBrainStatus | null | undefined): string {
  return brain ? JSON.stringify([brain.machine, brain.primarySet ?? null, brain.primary ?? null, brain.answering ?? null, brain.failover?.id ?? null, brain.failover?.sleepingMachine ?? null, brain.failover?.answeredBy ?? null]) : "null";
}

// host_status.poolBrain of each paired GOAT 2 session (the phone): set by the session from host_status
// (@goat2/client-runtime goat2/session.ts), read by the phone's Bot screens. A new session takes a machine's value over;
// once it has, the older session's late statuses are ignored (so its finalizer cannot remove the newer value either).
// A status with the same content keeps the object the readers hold.
const brains = createOwnedFlags<PoolBrainStatus | null>({ notifyClaim: "changed" });
const brainKeys = new Map<string, string>();
const brainOwners = new Map<string, object>();
const supersededOwners = new Map<string, WeakSet<object>>();

export function setPoolBrainStatus(environmentId: string, owner: object, brain: PoolBrainStatus | null | undefined): void {
  if (supersededOwners.get(environmentId)?.has(owner)) return;
  const previous = brainOwners.get(environmentId);
  if (previous !== undefined && previous !== owner) {
    let superseded = supersededOwners.get(environmentId);
    if (!superseded) supersededOwners.set(environmentId, (superseded = new WeakSet()));
    superseded.add(previous);
  }
  brainOwners.set(environmentId, owner);
  const next = brain ?? null;
  const key = poolBrainKey(next);
  const held = brains.read(environmentId);
  if (held !== undefined && brainKeys.get(environmentId) === key) {
    // Same content: only take the ownership over, keeping the held object.
    brains.claim(environmentId, owner, held);
    return;
  }
  brainKeys.set(environmentId, key);
  brains.claim(environmentId, owner, next);
}

export function clearPoolBrainStatus(environmentId: string, owner: object): void {
  if (brainOwners.get(environmentId) !== owner) return;
  brainOwners.delete(environmentId);
  brains.release(environmentId, owner);
  if (brains.read(environmentId) === undefined) brainKeys.delete(environmentId);
}
