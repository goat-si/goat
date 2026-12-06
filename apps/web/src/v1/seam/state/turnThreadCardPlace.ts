// Which store card a turn's thread card names (TurnThreadCards): a thread on this machine, or a thread on another
// machine whose card the host relays under its machine-scoped key (L1 S2). A host label resolves the way the host
// resolves a host argument (extra_dispatch.rs select_ssh_host_match): an exact node id, else one machine by name in any
// case; a name two machines share resolves to none.
import { useSyncExternalStore } from "react";
import type { FleetSnapshot, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { EnvironmentId, type ScopedThreadRef, ThreadId } from "@goat/contracts";
import { findLocalFleetMachine } from "../../../fleet/localMachine.ts";
import { findThreadCard, machineForNode, resolveThreadOpenKey, threadKey } from "../../../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
import { useMachineInterest, useOptionalHostClient } from "../../../host/HostProvider.tsx";

/** Where a turn's tool call said a thread runs: no host for this machine, else the host label and the peer's node id. */
export interface TurnThreadPlace {
  readonly threadId: string;
  readonly host: string | null;
  readonly nodeId: string | null;
}

/** The card a place names: its store key (null when this app holds none) and the other machine it runs on. */
export interface TurnThreadCardLookup {
  readonly key: string | null;
  readonly machine: MachineRef | null;
  /** The host label names more than one machine here, so the card names none of them. */
  readonly ambiguous: boolean;
}

type Cards = Readonly<Record<string, ThreadCard>>;

/** Known machines from the fleet, including this host's local node id (matching mobile turnThreadCards.logic.ts). */
export interface KnownMachines {
  readonly localNodeId: string | null;
  readonly machines: ReadonlyArray<MachineRef>;
}

const NONE: TurnThreadCardLookup = { key: null, machine: null, ambiguous: false };

/** The machine a place names, as the fleet and cards this app holds know it (`"local"` when it names this host). */
function placeMachine(
  cards: Cards,
  place: TurnThreadPlace,
  known?: KnownMachines,
): MachineRef | "local" | "ambiguous" | null {
  const byNode = new Map<string, MachineRef>();
  if (known !== undefined) {
    for (const machine of known.machines) {
      if (!byNode.has(machine.nodeId)) byNode.set(machine.nodeId, machine);
    }
  }
  for (const key in cards) {
    const machine = cards[key]?.machine;
    if (machine && !byNode.has(machine.nodeId)) byNode.set(machine.nodeId, machine);
  }
  const classify = (machine: MachineRef): MachineRef | "local" =>
    known?.localNodeId != null && machine.nodeId === known.localNodeId ? "local" : machine;
  const wanted = place.host?.trim().toLowerCase() || null;
  const named = wanted === null ? [] : [...byNode.values()].filter((machine) => machine.name.trim().toLowerCase() === wanted);
  if (place.nodeId !== null) {
    if (known?.localNodeId != null && place.nodeId === known.localNodeId) return "local";
    const exactNode = byNode.get(place.nodeId);
    if (exactNode) return classify(exactNode);
    // A launch names its peer by Pen 2 node id; cards may hold that machine under another id. The host label then
    // names it, if exactly one machine has that name (field P0, 2026-12-06).
    if (named.length === 1) return classify(named[0]!);
    if (named.length > 1) return "ambiguous";
    return { nodeId: place.nodeId, name: place.host?.trim() || place.nodeId };
  }
  if (place.host === null) return null;
  if (known?.localNodeId != null && place.host === known.localNodeId) return "local";
  const exact = byNode.get(place.host);
  if (exact) return classify(exact);
  return named.length === 1 ? classify(named[0]!) : named.length > 1 ? "ambiguous" : null;
}

export function lookupTurnThreadCard(
  cards: Cards,
  place: TurnThreadPlace,
  contextNodeId: string | null = null,
  known?: KnownMachines,
): TurnThreadCardLookup {
  if (place.host === null && place.nodeId === null) {
    if (contextNodeId === null) {
      const card = findThreadCard(cards, place.threadId);
      return card ? { key: threadKey(card.id, card.machine), machine: card.machine ?? null, ambiguous: false } : NONE;
    }
    // A turn of a thread on another machine started or messaged this thread there (task.create, thread.send without a
    // host): its own machine first, else the one other machine holding the id, else that machine, so the card links it
    // and the card can arrive (owner bug 2026-12-04, depth 2+).
    const resolved = resolveThreadOpenKey(cards, place.threadId, contextNodeId);
    if (resolved.ambiguous) return { key: null, machine: null, ambiguous: true };
    const card = cards[resolved.key];
    const machine = card ? card.machine ?? null : machineForNode(cards, contextNodeId);
    return { key: resolved.held ? resolved.key : null, machine, ambiguous: false };
  }
  // A place on another machine resolves on that machine only: never to a same-id card here,
  // unless the place itself resolves to this local host.
  const machine = placeMachine(cards, place, known);
  if (machine === "ambiguous") return { key: null, machine: null, ambiguous: true };
  if (machine === "local") {
    const key = place.threadId;
    return { key: cards[key] ? key : null, machine: null, ambiguous: false };
  }
  if (machine === null) return NONE;
  const key = threadKey(place.threadId, machine);
  return { key: cards[key] ? key : null, machine, ambiguous: false };
}

const NO_SUBSCRIBE = () => () => {};

type FleetWatchable = {
  readonly watchFleet?: (cb: (feed: { readonly snapshot: FleetSnapshot | null }) => void) => () => void;
};
const fleetSnapshots = new WeakMap<object, FleetSnapshot | null>();
const fleetSubscriptions = new WeakMap<object, (notify: () => void) => () => void>();

function watchFleetSnapshot(client: FleetWatchable): (notify: () => void) => () => void {
  let sub = fleetSubscriptions.get(client);
  if (!sub) {
    const listeners = new Set<() => void>();
    let stop: (() => void) | null = null;
    sub = (notify) => {
      listeners.add(notify);
      if (stop === null && typeof client.watchFleet === "function") {
        stop = client.watchFleet((feed) => {
          const next = feed.snapshot ?? null;
          if (fleetSnapshots.get(client) === next) return;
          fleetSnapshots.set(client, next);
          for (const listener of listeners) listener();
        });
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size === 0 && stop !== null) {
          stop();
          stop = null;
          fleetSnapshots.delete(client);
        }
      };
    };
    fleetSubscriptions.set(client, sub);
  }
  return sub;
}

function knownMachinesOfFleet(snapshot: FleetSnapshot | null): KnownMachines | undefined {
  if (snapshot === null) return undefined;
  const local = findLocalFleetMachine(snapshot);
  return {
    localNodeId: local?.status.machine.nodeId ?? null,
    machines: snapshot.machines.map((machine) => machine.status.machine),
  };
}

export interface TurnThreadCardPlace extends TurnThreadCardLookup {
  /** The ref useQuietThreadShell reads, or null when this app holds no card for the thread. */
  readonly ref: ScopedThreadRef | null;
}

/** `place` null: no place to look up (a card whose machine is still being read), so no card and no interest. */
export function useTurnThreadCardPlace(place: TurnThreadPlace | null, localEnvironmentId: EnvironmentId): TurnThreadCardPlace {
  const client = useOptionalHostClient();
  const threadId = place?.threadId ?? "";
  const host = place?.host ?? null;
  const nodeId = place?.nodeId ?? null;
  const present = place !== null;
  // The timeline's own environment: a thread on another machine when it is not this one.
  const contextNodeId = localEnvironmentId === GOAT2_ENVIRONMENT_ID ? null : String(localEnvironmentId);
  const needsFleet = present && (host !== null || nodeId !== null) && client !== null && typeof client.watchFleet === "function";
  const fleetSnapshot = useSyncExternalStore(
    needsFleet ? watchFleetSnapshot(client) : NO_SUBSCRIBE,
    () => (needsFleet ? (fleetSnapshots.get(client) ?? null) : null),
    () => null,
  );
  const known = knownMachinesOfFleet(fleetSnapshot);
  // A primitive snapshot: the card re-renders when its key or machine changes, not on every card frame.
  const token = useSyncExternalStore(
    client?.subscribe ?? NO_SUBSCRIBE,
    () => (client && present ? JSON.stringify(lookupTurnThreadCard(client.getSnapshot().state.cards, { threadId, host, nodeId }, contextNodeId, known)) : null),
    () => null,
  );
  // Fresh objects each render are fine: useQuietThreadShell and useMachineInterest compare by value.
  const lookup: TurnThreadCardLookup = token === null ? NONE : (JSON.parse(token) as TurnThreadCardLookup);
  // Another machine's card stays live only while this connection holds interest in it: at summary the host drops the
  // link (pen_links.rs), so hold it while the card is shown, and while it has not arrived so the host links it.
  useMachineInterest(lookup.machine, "visible", { open: true });
  const ref =
    lookup.key === null
      ? null
      : scopeThreadRef(lookup.machine !== null ? EnvironmentId.make(lookup.machine.nodeId) : GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
  return { ...lookup, ref };
}
