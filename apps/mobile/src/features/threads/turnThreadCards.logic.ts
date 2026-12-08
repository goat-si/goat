import type { OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import type { MobileFleetSnapshot } from "@goat/client-runtime/goat2/fleet-interest";
import {
  collectTurnThreadTargets,
  type TurnThreadEntry,
  type TurnThreadPlace,
  type TurnThreadTarget,
} from "@goat/shared/turnThreadTargets";
import { createContext } from "react";

import { encodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import type { ThreadLinkPlacement } from "../../lib/mobileThreadLinks";
import type { ThreadFeedEntry } from "../../lib/threadActivity";

/** A machine as the fleet names it (contracts-rs MachineRef). */
export interface MachineRef {
  readonly nodeId: string;
  readonly name: string;
}

/** A thread a turn started or messaged; `result` is the call row whose kept output names its machine. */
export type MobileTurnThreadTarget = TurnThreadTarget<OrchestrationV2ProjectedTurnItem>;

const NO_TARGETS: ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>> = new Map();

/** The threads each run of the feed started or messaged, for the cards after the run's answer. */
export const TurnThreadTargetsContext =
  createContext<ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>>>(NO_TARGETS);

/** Reads every item of the feed (folded work included), so a folded launch still gets its card. */
export function collectFeedTurnThreadTargets(
  feed: ReadonlyArray<ThreadFeedEntry>,
): ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>> {
  const entries: TurnThreadEntry<OrchestrationV2ProjectedTurnItem>[] = [];
  for (const entry of feed) {
    if (entry.type !== "activity-group") continue;
    for (const activity of entry.activities) {
      const projected = activity.projectedItem;
      entries.push({ runId: projected.item.runId ?? activity.runId, item: projected.item, ref: projected });
    }
  }
  return entries.length === 0 ? NO_TARGETS : collectTurnThreadTargets(entries);
}

function sameTurnThreadTarget(a: MobileTurnThreadTarget, b: MobileTurnThreadTarget): boolean {
  return (
    a.threadId === b.threadId &&
    a.title === b.title &&
    a.via === b.via &&
    a.host === b.host &&
    a.nodeId === b.nodeId &&
    a.result === b.result
  );
}

export function sameTurnThreadTargetsMap(
  previous: ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>>,
  next: ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>>,
): boolean {
  if (previous === next) return true;
  if (previous.size !== next.size) return false;
  for (const [runId, prevTargets] of previous) {
    const nextTargets = next.get(runId);
    if (nextTargets === undefined || nextTargets.length !== prevTargets.length) return false;
    for (let i = 0; i < prevTargets.length; i += 1) {
      if (!sameTurnThreadTarget(prevTargets[i]!, nextTargets[i]!)) return false;
    }
  }
  return true;
}

/**
 * Retains the previous `Map` reference when the feed grows without changing any turn's
 * launched/messaged thread targets, keeping `TurnThreadTargetsContext` stable during streaming.
 */
export function createTurnThreadTargetsCache(): (
  feed: ReadonlyArray<ThreadFeedEntry>,
) => ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>> {
  let lastFeed: ReadonlyArray<ThreadFeedEntry> | null = null;
  let lastMap: ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>> = NO_TARGETS;
  return (feed) => {
    if (feed === lastFeed) return lastMap;
    lastFeed = feed;
    const next = collectFeedTurnThreadTargets(feed);
    if (!sameTurnThreadTargetsMap(lastMap, next)) {
      lastMap = next;
    }
    return lastMap;
  };
}

/** The machines the phone knows through one environment (its fleet), to resolve a host label as the host does. */
export interface KnownMachines {
  readonly localNodeId: string | null;
  readonly machines: ReadonlyArray<MachineRef>;
}

const NO_MACHINES: KnownMachines = { localNodeId: null, machines: [] };

/** The machines the phone knows through one environment, from the fleet snapshots. */
export function knownMachinesOf(
  snapshots: ReadonlyArray<MobileFleetSnapshot>,
  environmentId: string,
): KnownMachines {
  const snapshot = snapshots.find((candidate) => candidate.environmentId === environmentId);
  return snapshot === undefined
    ? NO_MACHINES
    : {
        localNodeId: snapshot.localNodeId,
        machines: snapshot.machines.map((machine) => machine.status.machine),
      };
}

const sameKnownMachines = (a: KnownMachines, b: KnownMachines): boolean =>
  a.localNodeId === b.localNodeId &&
  a.machines.length === b.machines.length &&
  a.machines.every((machine, i) => machine.nodeId === b.machines[i]?.nodeId && machine.name === b.machines[i]?.name);

/**
 * knownMachinesOf that keeps returning the same object while the environment's machine ids and names stay the same. The
 * fleet publishes new snapshot objects on every frame it keeps (counter, busy and online changes too); a card only
 * reads ids and names, so useSyncExternalStore over this selector skips those frames instead of re-rendering every
 * mounted turn card.
 */
export function createKnownMachinesSelector(): (
  snapshots: ReadonlyArray<MobileFleetSnapshot>,
  environmentId: string,
) => KnownMachines {
  let lastSnapshots: ReadonlyArray<MobileFleetSnapshot> | null = null;
  let lastEnvironmentId: string | null = null;
  let last: KnownMachines = NO_MACHINES;
  return (snapshots, environmentId) => {
    if (snapshots === lastSnapshots && environmentId === lastEnvironmentId) return last;
    const next = knownMachinesOf(snapshots, environmentId);
    if (environmentId !== lastEnvironmentId || !sameKnownMachines(last, next)) last = next;
    lastSnapshots = snapshots;
    lastEnvironmentId = environmentId;
    return last;
  };
}

/** Which shell a turn's card reads: a thread of the environment, or one it relays from another machine. */
export interface MobileTurnThreadLookup {
  /** The thread id the environment's shells hold it under (a relayed one is machine-scoped). */
  readonly threadId: string;
  /** The other machine it runs on; null for the environment's own. */
  readonly machine: MachineRef | null;
  /** The label names more than one machine, so the card names none (fail closed, as the host does). */
  readonly ambiguous: boolean;
  /** The label names no machine this phone knows. */
  readonly unknownHost: string | null;
}

/**
 * Where a place resolves, as the host resolves a host argument (extra_dispatch.rs select_ssh_host_match): an exact node
 * id, else one machine by name in any case. No host: the timeline's own machine, which is another machine when the
 * timeline is a thread relayed from it (`contextNodeId`).
 */
export function lookupMobileTurnThread(
  place: TurnThreadPlace,
  known: KnownMachines,
  contextNodeId: string | null,
): MobileTurnThreadLookup {
  const byNode = (nodeId: string): MachineRef =>
    known.machines.find((machine) => machine.nodeId === nodeId) ?? { nodeId, name: place.host?.trim() || nodeId };
  const on = (machine: MachineRef | null): MobileTurnThreadLookup =>
    machine === null || machine.nodeId === known.localNodeId
      ? { threadId: place.threadId, machine: null, ambiguous: false, unknownHost: null }
      : {
          threadId: encodeRemoteMachineThreadId(machine.nodeId, place.threadId),
          machine,
          ambiguous: false,
          unknownHost: null,
        };
  const wanted = place.host?.trim().toLowerCase() || null;
  const named =
    wanted === null ? [] : known.machines.filter((machine) => machine.name.trim().toLowerCase() === wanted);
  const ambiguous: MobileTurnThreadLookup = {
    threadId: place.threadId,
    machine: null,
    ambiguous: true,
    unknownHost: null,
  };
  if (place.nodeId !== null) {
    const exactNode = known.machines.find((machine) => machine.nodeId === place.nodeId);
    if (exactNode !== undefined || place.nodeId === known.localNodeId) return on(byNode(place.nodeId));
    // The launch names its peer by Pen 2 node id, the fleet by the id the host relays it under (often a device id):
    // the host label then names the machine, if exactly one has that name (field P0, 2026-12-06).
    if (named.length === 1) return on(named[0] ?? null);
    if (named.length > 1) return ambiguous;
    return on(byNode(place.nodeId));
  }
  if (place.host === null) return on(contextNodeId === null ? null : byNode(contextNodeId));
  const exact = known.machines.find((machine) => machine.nodeId === place.host);
  if (exact !== undefined) return on(exact);
  if (named.length === 1) return on(named[0] ?? null);
  if (named.length > 1) return ambiguous;
  return { threadId: place.threadId, machine: null, ambiguous: false, unknownHost: place.host };
}

/**
 * Where the turns of the feed that started or messaged a thread place it (their host argument). Unresolved when one
 * names a machine this app does not know or a name two machines share, or two name different machines; null when no
 * turn names the thread.
 */
export function placeFeedTurnThread(
  byRun: ReadonlyMap<string, ReadonlyArray<MobileTurnThreadTarget>>,
  threadId: string,
  known: KnownMachines,
  contextNodeId: string | null,
): ThreadLinkPlacement {
  let placed: string | null = null;
  for (const targets of byRun.values()) {
    for (const target of targets) {
      if (target.threadId !== threadId) continue;
      const lookup = lookupMobileTurnThread(target, known, contextNodeId);
      if (lookup.ambiguous || lookup.unknownHost !== null) return { kind: "unresolved" };
      if (placed !== null && placed !== lookup.threadId) return { kind: "unresolved" };
      placed = lookup.threadId;
    }
  }
  return placed === null ? null : { kind: "placed", threadId: placed };
}
